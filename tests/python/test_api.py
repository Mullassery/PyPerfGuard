"""The pyperfguard Python package, against the installed native binary.

Run after installing the wheel (pip or uv): `pytest tests/python`.
"""

import json
import sys

import pytest

import pyperfguard as p

FAST = {"repetitions": 2, "warmups": 0, "store": False}
CMD = [sys.executable, "-c", "pass"]


def test_binary_and_versions_match():
    assert p.binary().is_file()
    assert p.version() == p.__version__


def test_run_returns_result_documents(tmp_path):
    results = p.run(command=CMD, cwd=tmp_path, **FAST)
    assert results[0]["status"] == "completed"
    assert results[0]["tool"]["name"] == "pyperfguard"


def test_run_configured_benchmark_carries_its_resource(tmp_path):
    cmd = json.dumps(CMD)
    (tmp_path / "pyperfguard.toml").write_text(
        '[project]\nname = "t"\n\n[[benchmarks]]\n'
        f'id = "load"\ncommand = {cmd}\nresource = "airflow.dag:orders_daily"\n'
    )
    results = p.run("load", cwd=tmp_path, **FAST)
    assert results[0]["resource"] == "airflow.dag:orders_daily"


def test_check_writes_paif(tmp_path):
    result = p.check(command=CMD, cwd=tmp_path, paif="perf.paif.json", **FAST)
    assert result.passed
    doc = json.loads(result.paif.read_text())
    assert doc["tool"]["name"].lower() == "pyperfguard"


def test_errors_are_descriptive(tmp_path):
    with pytest.raises(p.PerfGuardError) as err:
        p.run("no-such-benchmark", cwd=tmp_path, store=False)
    assert err.value.exit_code == 2
    with pytest.raises(ValueError, match="not both"):
        p.run("x", command=CMD)


def test_missing_binary_override_is_reported(monkeypatch, tmp_path):
    monkeypatch.setenv("PYPERFGUARD_BINARY", str(tmp_path / "nope"))
    with pytest.raises(p.BinaryNotFoundError, match="does not exist"):
        p.binary()
