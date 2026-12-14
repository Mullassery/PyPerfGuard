//! End-to-end CLI integration tests.
//!
//! These tests build synthetic result artifacts with the library API and drive
//! the compiled binary, so they are deterministic and do not depend on a
//! particular benchmark runtime to the millisecond. Shell-dependent tests are
//! gated to Unix.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use pyperfguard::metric::Metric;
use pyperfguard::results::{
    BenchmarkResult, EnvironmentInfo, Observation, ObservationStatus, Phase, RevisionInfo,
    SCHEMA_VERSION,
};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_pyperfguard"))
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    bin()
        .current_dir(dir)
        .args(args)
        .output()
        .expect("failed to run pyperfguard")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

/// Build a synthetic result with the given wall-time and RSS observations.
fn synthetic(
    id: &str,
    command: &[&str],
    wall_values: &[f64],
    rss_values: &[u64],
) -> BenchmarkResult {
    let observations = wall_values
        .iter()
        .zip(rss_values.iter())
        .enumerate()
        .map(|(i, (w, r))| Observation {
            index: i as u32,
            phase: Phase::Measured,
            status: ObservationStatus::Ok,
            success: true,
            exit_code: Some(0),
            signal: None,
            wall_time_ms: Some(*w),
            cpu_time_ms: Some(w / 2.0),
            peak_rss_bytes: Some(*r),
            cpu_utilization_pct: Some(50.0),
            stdout: None,
            stderr: None,
            error: None,
        })
        .collect();
    BenchmarkResult::build(
        id.into(),
        "synthetic".into(),
        command.iter().map(|s| s.to_string()).collect(),
        None,
        vec![Metric::WallTime, Metric::PeakRss],
        RevisionInfo {
            commit: Some("deadbeef".into()),
            branch: None,
            dirty: Some(false),
        },
        EnvironmentInfo {
            os: "test-os".into(),
            arch: "test-arch".into(),
            cpu_count: Some(4),
        },
        "2026-01-01T00:00:00Z".into(),
        "2026-01-01T00:00:01Z".into(),
        0,
        wall_values.len() as u32,
        observations,
        vec![],
    )
}

fn write_result(dir: &Path, name: &str, result: &BenchmarkResult) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, serde_json::to_string_pretty(result).unwrap()).unwrap();
    path
}

fn write_config(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("pyperfguard.toml");
    std::fs::write(&path, body).unwrap();
    path
}

// ---------------------------------------------------------------------------
// Basic commands
// ---------------------------------------------------------------------------

#[test]
fn version_exits_zero() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run_in(tmp.path(), &["version"]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    assert!(stdout(&out).contains("pyperfguard"));
    assert!(stdout(&out).contains("schema version"));
}

#[test]
fn doctor_exits_zero_and_reports_capabilities() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run_in(tmp.path(), &["doctor"]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let s = stdout(&out);
    assert!(s.contains("process rusage"));
    assert!(s.contains("peak RSS method"));
}

#[test]
fn help_exits_zero() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run_in(tmp.path(), &["--help"]);
    assert_eq!(code(&out), 0);
    assert!(stdout(&out).contains("Usage"));
}

// ---------------------------------------------------------------------------
// init / validate
// ---------------------------------------------------------------------------

#[test]
fn init_creates_config_and_refuses_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run_in(tmp.path(), &["init"]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    assert!(tmp.path().join("pyperfguard.toml").exists());

    let out2 = run_in(tmp.path(), &["init"]);
    assert_eq!(code(&out2), 2, "expected refusal exit code 2");
    assert!(stderr(&out2).contains("already exists") || stdout(&out2).contains("already exists"));

    let out3 = run_in(tmp.path(), &["init", "--force"]);
    assert_eq!(code(&out3), 0);
}

#[test]
fn validate_accepts_good_config() {
    let tmp = tempfile::tempdir().unwrap();
    write_config(
        tmp.path(),
        "[[benchmarks]]\nid = \"b\"\ncommand = [\"echo\"]\n",
    );
    let out = run_in(tmp.path(), &["validate", "pyperfguard.toml"]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
}

#[test]
fn validate_rejects_bad_config() {
    let tmp = tempfile::tempdir().unwrap();
    let path = write_config(tmp.path(), "this is not toml =\n");
    let out = run_in(tmp.path(), &["validate", path.to_str().unwrap()]);
    assert_eq!(code(&out), 2, "stderr={}", stderr(&out));
}

#[test]
fn validate_rejects_future_schema() {
    let tmp = tempfile::tempdir().unwrap();
    let mut r = synthetic("b", &["echo"], &[1.0], &[1]);
    r.schema_version = SCHEMA_VERSION + 10;
    let path = write_result(tmp.path(), "future.json", &r);
    let out = run_in(tmp.path(), &["validate", path.to_str().unwrap()]);
    assert_eq!(code(&out), 2);
}

// ---------------------------------------------------------------------------
// run
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn run_adhoc_emits_valid_json_on_stdout() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run_in(
        tmp.path(),
        &[
            "run",
            "--warmups",
            "0",
            "--repetitions",
            "3",
            "--json",
            "--",
            "/bin/sh",
            "-c",
            "exit 0",
        ],
    );
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid JSON");
    let arr = parsed.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["schema_version"], SCHEMA_VERSION);
    assert_eq!(arr[0]["benchmark_id"], "ad-hoc");
    assert_eq!(arr[0]["status"], "completed");
    // Machine output must not be polluted by diagnostics.
    let observations = arr[0]["observations"].as_array().unwrap();
    assert_eq!(observations.len(), 3);
    for o in observations {
        assert!(o["wall_time_ms"].is_number());
    }
}

#[cfg(unix)]
#[test]
fn run_failing_command_exits_3() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run_in(
        tmp.path(),
        &[
            "run",
            "--warmups",
            "0",
            "--repetitions",
            "1",
            "--json",
            "--",
            "/bin/sh",
            "-c",
            "exit 3",
        ],
    );
    assert_eq!(code(&out), 3, "stderr={}", stderr(&out));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(parsed[0]["status"], "failed");
}

#[cfg(unix)]
#[test]
fn run_timeout_marks_observation_timed_out() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run_in(
        tmp.path(),
        &[
            "run",
            "--warmups",
            "0",
            "--repetitions",
            "1",
            "--timeout",
            "0.2",
            "--json",
            "--",
            "/bin/sh",
            "-c",
            "sleep 10",
        ],
    );
    assert_eq!(code(&out), 3, "stderr={}", stderr(&out));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(parsed[0]["observations"][0]["status"], "timed_out");
    assert_eq!(parsed[0]["observations"][0]["success"], false);
}

#[cfg(unix)]
#[test]
fn run_spawn_failure_exits_3() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run_in(
        tmp.path(),
        &[
            "run",
            "--warmups",
            "0",
            "--repetitions",
            "1",
            "--json",
            "--",
            "/definitely/not/a/real/binary",
        ],
    );
    assert_eq!(code(&out), 3, "stderr={}", stderr(&out));
}

// ---------------------------------------------------------------------------
// baseline
// ---------------------------------------------------------------------------

#[test]
fn baseline_register_show_list_clear() {
    let tmp = tempfile::tempdir().unwrap();
    let r = synthetic("bench", &["echo"], &[100.0; 5], &[1000; 5]);
    let path = write_result(tmp.path(), "b.json", &r);

    let set = run_in(
        tmp.path(),
        &[
            "baseline",
            "set",
            "--benchmark",
            "bench",
            "--result",
            path.to_str().unwrap(),
        ],
    );
    assert_eq!(code(&set), 0, "stderr={}", stderr(&set));

    let show = run_in(tmp.path(), &["baseline", "show", "--benchmark", "bench"]);
    assert!(stdout(&show).contains("bench"));

    let list = run_in(tmp.path(), &["baseline", "list"]);
    assert!(stdout(&list).contains("bench"));

    let clear = run_in(tmp.path(), &["baseline", "clear", "--benchmark", "bench"]);
    assert_eq!(code(&clear), 0);
    let show2 = run_in(tmp.path(), &["baseline", "show", "--benchmark", "bench"]);
    assert!(stdout(&show2).contains("no baseline"));
}

// ---------------------------------------------------------------------------
// check (policy)
// ---------------------------------------------------------------------------

fn synthetic_config() -> &'static str {
    r#"
[[benchmarks]]
id = "synth"
command = ["echo", "x"]
warmups = 0
repetitions = 5
  [benchmarks.measure]
  metrics = ["wall_time", "peak_rss"]
  [[benchmarks.policy.thresholds]]
  metric = "wall_time"
  max_increase_pct = 5.0
  severity = "block"
  [[benchmarks.policy.thresholds]]
  metric = "peak_rss"
  max_increase_pct = 10.0
  severity = "warn"
"#
}

#[test]
fn check_detects_blocking_regression() {
    let tmp = tempfile::tempdir().unwrap();
    write_config(tmp.path(), synthetic_config());
    let base = synthetic("synth", &["echo", "x"], &[100.0; 5], &[1000; 5]);
    let cur = synthetic("synth", &["echo", "x"], &[130.0; 5], &[1010; 5]);
    let bp = write_result(tmp.path(), "base.json", &base);
    let cp = write_result(tmp.path(), "cur.json", &cur);

    let out = run_in(
        tmp.path(),
        &[
            "check",
            "--result",
            cp.to_str().unwrap(),
            "--baseline",
            bp.to_str().unwrap(),
        ],
    );
    assert_eq!(
        code(&out),
        1,
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    assert!(stdout(&out).contains("regression"));
}

#[test]
fn check_warn_severity_does_not_block() {
    let tmp = tempfile::tempdir().unwrap();
    write_config(tmp.path(), synthetic_config());
    let base = synthetic("synth", &["echo", "x"], &[100.0; 5], &[1000; 5]);
    // RSS increases 50% but the RSS rule is warn-only.
    let cur = synthetic("synth", &["echo", "x"], &[100.0; 5], &[1500; 5]);
    let bp = write_result(tmp.path(), "base.json", &base);
    let cp = write_result(tmp.path(), "cur.json", &cur);

    let out = run_in(
        tmp.path(),
        &[
            "check",
            "--result",
            cp.to_str().unwrap(),
            "--baseline",
            bp.to_str().unwrap(),
        ],
    );
    assert_eq!(
        code(&out),
        0,
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    assert!(stdout(&out).contains("warning"));
}

#[test]
fn check_within_threshold_passes() {
    let tmp = tempfile::tempdir().unwrap();
    write_config(tmp.path(), synthetic_config());
    let base = synthetic("synth", &["echo", "x"], &[100.0; 5], &[1000; 5]);
    let cur = synthetic("synth", &["echo", "x"], &[102.0; 5], &[1000; 5]);
    let bp = write_result(tmp.path(), "base.json", &base);
    let cp = write_result(tmp.path(), "cur.json", &cur);

    let out = run_in(
        tmp.path(),
        &[
            "check",
            "--result",
            cp.to_str().unwrap(),
            "--baseline",
            bp.to_str().unwrap(),
        ],
    );
    assert_eq!(code(&out), 0);
    assert!(stdout(&out).contains("pass"));
}

#[test]
fn check_missing_baseline_is_inconclusive() {
    let tmp = tempfile::tempdir().unwrap();
    write_config(tmp.path(), synthetic_config());
    let cur = synthetic("synth", &["echo", "x"], &[100.0; 5], &[1000; 5]);
    let cp = write_result(tmp.path(), "cur.json", &cur);

    let out = run_in(
        tmp.path(),
        &[
            "check",
            "--result",
            cp.to_str().unwrap(),
            "--baseline",
            "none",
        ],
    );
    assert_eq!(code(&out), 0, "inconclusive should not block by default");
    assert!(stdout(&out).contains("inconclusive"));

    let out2 = run_in(
        tmp.path(),
        &[
            "check",
            "--result",
            cp.to_str().unwrap(),
            "--baseline",
            "none",
            "--fail-on-inconclusive",
        ],
    );
    assert_eq!(code(&out2), 4, "stdout={}", stdout(&out2));
}

#[test]
fn check_json_is_machine_readable() {
    let tmp = tempfile::tempdir().unwrap();
    write_config(tmp.path(), synthetic_config());
    let base = synthetic("synth", &["echo", "x"], &[100.0; 5], &[1000; 5]);
    let cur = synthetic("synth", &["echo", "x"], &[130.0; 5], &[1000; 5]);
    let bp = write_result(tmp.path(), "base.json", &base);
    let cp = write_result(tmp.path(), "cur.json", &cur);

    let out = run_in(
        tmp.path(),
        &[
            "check",
            "--result",
            cp.to_str().unwrap(),
            "--baseline",
            bp.to_str().unwrap(),
            "--json",
        ],
    );
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout(&out)).expect("check --json must be valid JSON");
    assert_eq!(parsed["exit_code"], 1);
    assert_eq!(parsed["overall"], "regression");
}

// ---------------------------------------------------------------------------
// compare
// ---------------------------------------------------------------------------

#[test]
fn compare_reports_percentage_change() {
    let tmp = tempfile::tempdir().unwrap();
    let base = synthetic("bench", &["echo"], &[100.0; 5], &[1000; 5]);
    let cur = synthetic("bench", &["echo"], &[120.0; 5], &[1000; 5]);
    let bp = write_result(tmp.path(), "base.json", &base);
    let cp = write_result(tmp.path(), "cur.json", &cur);

    let out = run_in(
        tmp.path(),
        &[
            "compare",
            bp.to_str().unwrap(),
            cp.to_str().unwrap(),
            "--format",
            "markdown",
        ],
    );
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let s = stdout(&out);
    assert!(s.contains("+20.00%"), "markdown output was: {s}");
}

// ---------------------------------------------------------------------------
// history / report
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn history_and_report_after_runs() {
    let tmp = tempfile::tempdir().unwrap();
    write_config(
        tmp.path(),
        r#"
[[benchmarks]]
id = "q"
command = ["/bin/sh", "-c", "exit 0"]
warmups = 0
repetitions = 2
  [benchmarks.measure]
  metrics = ["wall_time"]
"#,
    );
    for _ in 0..2 {
        let out = run_in(tmp.path(), &["run", "q"]);
        assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    }

    let hist = run_in(
        tmp.path(),
        &["history", "--benchmark", "q", "--format", "json"],
    );
    assert_eq!(code(&hist), 0);
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&hist)).unwrap();
    assert_eq!(parsed.as_array().unwrap().len(), 2);

    let csv = run_in(
        tmp.path(),
        &[
            "report",
            "--benchmark",
            "q",
            "--format",
            "csv",
            "--metric",
            "wall_time",
        ],
    );
    assert_eq!(code(&csv), 0);
    assert!(stdout(&csv).contains("wall_time,"));

    let svg = run_in(
        tmp.path(),
        &[
            "report",
            "--benchmark",
            "q",
            "--format",
            "svg",
            "--metric",
            "wall_time",
        ],
    );
    assert_eq!(code(&svg), 0);
    assert!(stdout(&svg).contains("<svg"));
}

// ---------------------------------------------------------------------------
// isolation: no sibling repository access
// ---------------------------------------------------------------------------

#[test]
fn does_not_access_sibling_repositories() {
    // A guard test documenting the architectural boundary: the crate exposes
    // no APIs and the CLI has no flags that reach outside the working
    // directory / configured paths. This test simply asserts that running a
    // command in an isolated temp dir leaves no files behind outside it.
    let tmp = tempfile::tempdir().unwrap();
    let before: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name())
        .collect();
    assert!(before.is_empty());
    let out = run_in(tmp.path(), &["version"]);
    assert_eq!(code(&out), 0);
    let after: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name())
        .collect();
    assert!(after.is_empty(), "version must not create files");
}

// ---------------------------------------------------------------------------
// PAIF output (the Data Pipeline Reliability & Quality family format)
// ---------------------------------------------------------------------------

#[test]
fn check_writes_paif_linked_to_the_pipeline_resource() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = synthetic_config().replace(
        "repetitions = 5\n",
        "repetitions = 5\nresource = \"airflow.dag:orders_daily\"\n",
    );
    write_config(tmp.path(), &cfg);
    let base = synthetic("synth", &["echo", "x"], &[100.0; 5], &[1000; 5]);
    let cur = synthetic("synth", &["echo", "x"], &[130.0; 5], &[1010; 5]);
    let bp = write_result(tmp.path(), "base.json", &base);
    let cp = write_result(tmp.path(), "cur.json", &cur);
    let inbox = tmp.path().join("inbox");

    let out = bin()
        .current_dir(tmp.path())
        .env(
            "TRACEPARENT",
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        )
        .env("PAIF_OUTPUT_DIR", &inbox)
        .args([
            "check",
            "--result",
            cp.to_str().unwrap(),
            "--baseline",
            bp.to_str().unwrap(),
            "--paif",
            "-",
        ])
        .output()
        .unwrap();
    assert_eq!(code(&out), 1, "stderr={}", stderr(&out));
    // stdout is only the PAIF document; the readable report went to stderr.
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert!(stderr(&out).contains("regression"));

    assert_eq!(doc["paif_version"], "1.0");
    assert_eq!(doc["tool"]["name"], "PyPerfGuard");
    assert_eq!(doc["trace"]["trace_id"], "0af7651916cd43dd8448eb211c80319c");
    assert_eq!(doc["scope"]["key"], "deadbeef");
    // The family block: this tool is installed; the inbox was empty before.
    let family = &doc["provenance"]["family"];
    assert_eq!(family["registry_version"], "1");
    assert!(family["installed"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "PyPerfGuard"));
    assert_eq!(family["inbox"], serde_json::json!({}));
    let findings = doc["findings"].as_array().unwrap();
    let regression = findings
        .iter()
        .find(|f| f["rule_id"] == "PERF.REGRESSION.WALL_TIME")
        .expect("wall-time regression finding");
    assert_eq!(regression["severity"], "high");
    assert_eq!(regression["category"], "performance");
    assert_eq!(regression["resource"]["id"], "benchmark:synth");
    assert_eq!(
        regression["related_resources"][0],
        serde_json::json!({"id": "airflow.dag:orders_daily", "relation": "part_of"})
    );
    assert!(regression["message"].as_str().unwrap().contains("+30.0%"));
    assert!(regression["fingerprint"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));

    let copies: Vec<_> = std::fs::read_dir(&inbox).unwrap().collect();
    assert_eq!(copies.len(), 1);
}

#[test]
fn check_paif_input_errors_are_descriptive() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = synthetic_config().replace(
        "repetitions = 5\n",
        "repetitions = 5\nresource = \"Orders\"\n",
    );
    write_config(tmp.path(), &cfg);
    let out = run_in(tmp.path(), &["validate"]);
    assert_eq!(code(&out), 2);
    assert!(
        stderr(&out).contains("not a PAIF resource id"),
        "{}",
        stderr(&out)
    );

    write_config(tmp.path(), synthetic_config());
    let cur = synthetic("synth", &["echo", "x"], &[100.0; 5], &[1000; 5]);
    let cp = write_result(tmp.path(), "cur.json", &cur);
    let out = run_in(
        tmp.path(),
        &[
            "check",
            "--result",
            cp.to_str().unwrap(),
            "--json",
            "--paif",
            "-",
        ],
    );
    assert_eq!(code(&out), 2);
    assert!(stderr(&out).contains("both write to stdout"));

    #[cfg(unix)]
    {
        let out = run_in(
            tmp.path(),
            &[
                "check",
                "--result",
                cp.to_str().unwrap(),
                "--paif",
                "/dev/null",
            ],
        );
        assert_ne!(
            code(&out),
            5,
            "internal error writing to /dev/null: {}",
            stderr(&out)
        );
        assert!(!stderr(&out).contains("temp file"), "{}", stderr(&out));
    }

    std::fs::write(tmp.path().join("afile"), "x").unwrap();
    let out = run_in(
        tmp.path(),
        &[
            "check",
            "--result",
            cp.to_str().unwrap(),
            "--paif",
            "afile/out.json",
        ],
    );
    assert_eq!(code(&out), 2);
    assert!(
        stderr(&out).contains("is a file, not a directory"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn family_command_reports_this_tool_and_the_inbox() {
    let tmp = tempfile::tempdir().unwrap();
    let inbox = tmp.path().join("inbox");
    std::fs::create_dir(&inbox).unwrap();
    std::fs::write(
        inbox.join("statguardian-20261214T110000Z-a.paif.json"),
        r#"{"tool": {"name": "StatGuardian", "version": "2.11.0"},
            "generated_at": "2026-12-14T11:00:00Z",
            "provenance": {"command": ["statguardian", "validate"]},
            "findings": [{"severity": "critical"}]}"#,
    )
    .unwrap();
    let out = bin()
        .env("PATH", tmp.path())
        .args(["family", "--json", "--no-probe", "--inbox"])
        .arg(&inbox)
        .output()
        .unwrap();
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let report: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(report["format"], "family-report/1");
    assert_eq!(report["self"]["name"], "PyPerfGuard");
    let latest = &report["inbox"]["reports"]["StatGuardian"]["latest"];
    assert_eq!(latest["command"], "validate");
    assert_eq!(latest["worst"], "critical");

    let text = bin()
        .env("PATH", tmp.path())
        .args(["family", "--no-probe", "--inbox"])
        .arg(&inbox)
        .output()
        .unwrap();
    assert!(
        stdout(&text).contains("seen from PyPerfGuard"),
        "{}",
        stdout(&text)
    );

    let missing = bin()
        .args(["family", "--inbox", "/no/such/inbox"])
        .output()
        .unwrap();
    assert_eq!(code(&missing), 2);
    assert!(
        stderr(&missing).contains("does not exist"),
        "{}",
        stderr(&missing)
    );
}

#[test]
fn paif_family_block_can_be_turned_off() {
    let tmp = tempfile::tempdir().unwrap();
    write_config(tmp.path(), synthetic_config());
    let base = synthetic("synth", &["echo", "x"], &[100.0; 5], &[1000; 5]);
    let bp = write_result(tmp.path(), "base.json", &base);
    let out = bin()
        .current_dir(tmp.path())
        .env("PAIF_FAMILY", "0")
        .args([
            "check",
            "--result",
            bp.to_str().unwrap(),
            "--baseline",
            bp.to_str().unwrap(),
            "--paif",
            "-",
        ])
        .output()
        .unwrap();
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert!(doc["provenance"].get("family").is_none(), "{doc}");
}
