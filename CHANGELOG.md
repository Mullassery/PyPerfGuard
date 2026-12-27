# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.1] - 2026-12-27

### Changed

- Package metadata names Georgi Mammen Mullassery as author.


## [0.4.0] - 2026-12-14

### Added
- `pyperfguard family [--json] [--inbox DIR] [--no-probe]`: which tools of the Data Pipeline
  Reliability & Quality family are installed (versions, what each covers, and any found on
  `PATH` that cannot run), which pipeline phases none of them covers, and each tool's newest
  report in the findings inbox. Every PAIF report carries the same view under
  `provenance.family` (`PAIF_FAMILY=0` leaves it out).

## [0.3.0] - 2026-12-14

### Added
- A `pyperfguard` Python package in the wheel, next to the native command:
  `pyperfguard.run(...)` and `pyperfguard.check(...)` return the result and
  report JSON, `pyperfguard.cli(args)` runs any command, `python -m pyperfguard`
  works, and errors raise `PerfGuardError` / `BinaryNotFoundError` with the
  reason. Installs with `pip install pyperfguard` or `uv pip install pyperfguard`
  (also from the sdist, which builds the binary). Before, the wheel held only
  the binary and `import pyperfguard` failed.
- `check --paif PATH` writes regressions as PAIF findings.
- Result JSON carries the benchmark's configured `resource`.

### Fixed
- Writing results to `/dev/null` or a pipe crashed with exit 5.
- The release workflow passed when no PyPI publishing method was configured,
  so v0.2.0 never reached PyPI; it now fails and says what is missing.

## [0.2.0] - 2026-10-19

### Added
- `baseline export --output baselines.json` and `baseline import PATH` for
  sharing baseline registries via CI artifacts. Import merges by benchmark id;
  the underlying result files must exist in the receiving store.
- Round-trip test.

## [0.1.1] - 2026-10-14

### Added
- Initial native Rust CLI with commands: `init`, `run`, `compare`, `baseline`,
  `check`, `report`, `history`, `validate`, `doctor`, `version`.
- Benchmark execution engine with warm-ups, measured repetitions, per-run
  timeouts, graceful then forceful (process-group) termination, and output
  capture with a size bound.
- Measurement engine using `wait4(2)`: wall-clock time, CPU time (user +
  system), peak RSS (bytes on macOS, KiB on Linux), and derived CPU utilization.
  Missing metrics are represented as `null`.
- Versioned JSON result schema (schema version 1) with atomic persistence, a
  rebuildable history index, and retention pruning.
- Statistical analysis: median, mean, min/max, sample standard deviation,
  type-7 quantiles, IQR, coefficient of variation, and a non-parametric
  Mann-Whitney U test.
- Baseline manager supporting `latest`, an explicit artifact path, and commit
  SHA selectors, with a persistent registry.
- Regression policy engine with absolute/relative thresholds, per-metric
  severities, noise tolerance, minimum-sample requirements, and pass / info /
  inconclusive / warning / regression / error classification.
- Reporting: terminal summaries, JSON, Markdown (including GitHub job
  summaries), CSV exports, sparklines, and SVG trend charts.
- Git-aware revision metadata and `doctor` capability reporting.
- Documented exit codes and a colour-free machine-readable output path.
- Test suite: unit tests, CLI integration tests, and property-based tests for
  statistical invariants.

[Unreleased]: ../PyPerfGuard/commits/HEAD
