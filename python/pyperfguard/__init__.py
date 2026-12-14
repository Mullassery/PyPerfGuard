"""Python API for PyPerfGuard, the native benchmark runner and regression guard.

``pip install pyperfguard`` (or ``uv pip install`` / ``uv add``) installs the
Rust binary as the ``pyperfguard`` command and this package next to it. The
functions here run that binary and return its machine-readable output, so a
Python pipeline can benchmark and gate without parsing text:

    import pyperfguard

    results = pyperfguard.run("load-orders", config="pyperfguard.toml")
    print(results[0]["summary"]["metrics"])

    gate = pyperfguard.check("load-orders", paif="perf.paif.json")
    if not gate.passed:
        raise SystemExit(gate.exit_code)

Everything the command line can do is still reachable with :func:`cli`.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import sysconfig
from dataclasses import dataclass
from importlib.metadata import PackageNotFoundError
from importlib.metadata import version as _dist_version
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Union

__all__ = [
    "BinaryNotFoundError",
    "CheckResult",
    "PerfGuardError",
    "__version__",
    "binary",
    "check",
    "cli",
    "run",
    "version",
]

try:
    __version__ = _dist_version("pyperfguard")
except PackageNotFoundError:  # pragma: no cover - not installed (source checkout)
    __version__ = "0.0.0+unknown"

PathLike = Union[str, "os.PathLike[str]"]
_EXE = "pyperfguard.exe" if os.name == "nt" else "pyperfguard"


class PerfGuardError(RuntimeError):
    """The pyperfguard command failed; ``exit_code`` and ``stderr`` say why."""

    def __init__(self, message: str, exit_code: int, stderr: str = "") -> None:
        super().__init__(message)
        self.exit_code = exit_code
        self.stderr = stderr


class BinaryNotFoundError(FileNotFoundError):
    """The native pyperfguard binary is not installed where this package expects it."""


def binary() -> Path:
    """Path of the native ``pyperfguard`` binary.

    ``PYPERFGUARD_BINARY`` overrides it. Otherwise the binary is looked up in
    the scripts directory of the environment this package is installed in
    (where pip and uv put it), then on ``PATH``.
    """
    override = os.environ.get("PYPERFGUARD_BINARY")
    if override:
        path = Path(override)
        if not path.is_file():
            raise BinaryNotFoundError(f"PYPERFGUARD_BINARY={override} does not exist")
        return path
    candidates = [Path(sysconfig.get_path("scripts")) / _EXE, Path(sys.executable).parent / _EXE]
    user_scripts = sysconfig.get_path("scripts", f"{os.name}_user")
    if user_scripts:
        candidates.append(Path(user_scripts) / _EXE)
    for path in candidates:
        if path.is_file():
            return path
    found = shutil.which("pyperfguard")
    if found:
        return Path(found)
    raise BinaryNotFoundError(
        "the pyperfguard binary was not found next to this Python "
        f"({', '.join(str(c) for c in candidates)}) or on PATH; reinstall with "
        "`pip install --force-reinstall pyperfguard` (or `uv pip install --reinstall "
        "pyperfguard`), or set PYPERFGUARD_BINARY"
    )


def cli(
    args: Sequence[str],
    *,
    cwd: Optional[PathLike] = None,
    check: bool = False,
    env: Optional[Dict[str, str]] = None,
) -> subprocess.CompletedProcess:
    """Run ``pyperfguard ARGS`` and capture its output.

    With ``check=True`` a non-zero exit raises :class:`PerfGuardError`.
    """
    proc = subprocess.run(
        [str(binary()), *[str(a) for a in args]],
        cwd=None if cwd is None else str(cwd),
        env=None if env is None else {**os.environ, **env},
        capture_output=True,
        text=True,
        check=False,
    )
    if check and proc.returncode != 0:
        raise PerfGuardError(
            f"pyperfguard {' '.join(map(str, args))} exited {proc.returncode}: "
            f"{proc.stderr.strip() or proc.stdout.strip() or 'no output'}",
            proc.returncode,
            proc.stderr,
        )
    return proc


def version() -> str:
    """Version reported by the native binary."""
    out = cli(["--version"], check=True).stdout.strip()
    return out.split()[-1] if out else out


def _common(
    config: Optional[PathLike],
    repetitions: Optional[int],
    warmups: Optional[int],
    timeout: Optional[float],
    store: bool,
) -> List[str]:
    args: List[str] = []
    if config is not None:
        args += ["--config", str(config)]
    if repetitions is not None:
        args += ["--repetitions", str(repetitions)]
    if warmups is not None:
        args += ["--warmups", str(warmups)]
    if timeout is not None:
        args += ["--timeout", str(timeout)]
    if not store:
        args.append("--no-store")
    return args


def _target(benchmark: Optional[str], command: Optional[Sequence[str]]) -> List[str]:
    if benchmark and command:
        raise ValueError("pass a configured benchmark id or an ad-hoc command, not both")
    if command:
        return ["--", *command]
    return [benchmark] if benchmark else []


def _json(text: str, what: str) -> Any:
    try:
        return json.loads(text)
    except json.JSONDecodeError as exc:
        raise PerfGuardError(f"pyperfguard {what} did not print JSON ({exc}): {text[:200]!r}", 0) from exc


def run(
    benchmark: Optional[str] = None,
    *,
    command: Optional[Sequence[str]] = None,
    config: Optional[PathLike] = None,
    cwd: Optional[PathLike] = None,
    repetitions: Optional[int] = None,
    warmups: Optional[int] = None,
    timeout: Optional[float] = None,
    store: bool = True,
) -> List[Dict[str, Any]]:
    """Run a configured benchmark (or every one, or an ad-hoc ``command``).

    Returns the result documents (``schema_version``, ``benchmark_id``,
    ``status``, ``observations``, ``summary`` and, when configured,
    ``resource``). Raises :class:`PerfGuardError` when the run fails.
    """
    args = ["run", *_common(config, repetitions, warmups, timeout, store), "--json", "--quiet"]
    proc = cli([*args, *_target(benchmark, command)], cwd=cwd, check=True)
    data = _json(proc.stdout, "run")
    return data if isinstance(data, list) else [data]


@dataclass
class CheckResult:
    """Outcome of :func:`check`: ``passed`` is the CI verdict."""

    exit_code: int
    report: Any
    stderr: str = ""
    paif: Optional[Path] = None

    @property
    def passed(self) -> bool:
        return self.exit_code == 0


def check(
    benchmark: Optional[str] = None,
    *,
    command: Optional[Sequence[str]] = None,
    config: Optional[PathLike] = None,
    cwd: Optional[PathLike] = None,
    baseline: Optional[str] = None,
    max_time_increase_pct: Optional[float] = None,
    max_rss_increase_pct: Optional[float] = None,
    fail_on_inconclusive: bool = False,
    paif: Optional[PathLike] = None,
    repetitions: Optional[int] = None,
    warmups: Optional[int] = None,
    timeout: Optional[float] = None,
    store: bool = True,
) -> CheckResult:
    """Run benchmarks and evaluate regression policies (the CI gate).

    A regression is not an exception: it comes back as ``passed == False``
    with the command's exit code and JSON report. A usage or configuration
    error (exit 2 or more with no report) raises :class:`PerfGuardError`.
    """
    args = ["check", *_common(config, repetitions, warmups, timeout, store), "--json", "--quiet"]
    if baseline:
        args += ["--baseline", baseline]
    if max_time_increase_pct is not None:
        args += ["--max-time-increase-pct", str(max_time_increase_pct)]
    if max_rss_increase_pct is not None:
        args += ["--max-rss-increase-pct", str(max_rss_increase_pct)]
    if fail_on_inconclusive:
        args.append("--fail-on-inconclusive")
    if paif is not None:
        args += ["--paif", str(paif)]
    proc = cli([*args, *_target(benchmark, command)], cwd=cwd)
    text = proc.stdout.strip()
    if not text:
        raise PerfGuardError(
            f"pyperfguard check exited {proc.returncode} without a report: "
            f"{proc.stderr.strip() or 'no output'}",
            proc.returncode,
            proc.stderr,
        )
    report = _json(text, "check")
    paif_path = None
    if paif is not None:
        paif_path = Path(paif) if Path(paif).is_absolute() else Path(cwd or ".") / paif
    return CheckResult(proc.returncode, report, proc.stderr, paif_path)
