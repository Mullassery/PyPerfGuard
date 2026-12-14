//! PAIF 1.0 output: PyPerfGuard's findings in the Data Pipeline Reliability &
//! Quality family's shared format.
//!
//! PyPerfGuard owns *measured* runtime performance (wall time, CPU, peak
//! memory, regressions against a baseline). `pyperfguard check --paif PATH`
//! writes every rule outcome that is not a plain pass, so the family's team
//! report sees slow-downs next to data-quality and orchestration findings.
//!
//! The document matches the family's Python emitter (`paif.py`): the same
//! fields, fingerprint (`sha256` of tool, rule, resource and discriminator
//! joined by U+001F), W3C `TRACEPARENT` handling, `PAIF_CORRELATION_ID`, and a
//! copy in `PAIF_OUTPUT_DIR` (the family inbox) named
//! `<tool>-<generated_at digits>-<span_id>.paif.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::policy::{Outcome, PolicyReport};
use crate::results::{BenchmarkResult, BenchmarkStatus};
use crate::store::atomic_write;

/// Tool name used in PAIF documents and fingerprints.
pub const TOOL: &str = "PyPerfGuard";

/// Fingerprint identical to the Python emitter's.
pub fn fingerprint(rule_id: &str, resource_id: &str, discriminator: &str) -> String {
    let joined = [TOOL, rule_id, resource_id, discriminator].join("\u{1f}");
    format!("sha256:{}", hex(&Sha256::digest(joined.as_bytes())))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn random_hex(n_bytes: usize) -> String {
    let mut buf = vec![0u8; n_bytes];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut buf))
        .is_ok();
    if !filled {
        // No /dev/urandom (Windows): hash the clock, pid and a counter.
        let seed = format!(
            "{:?}{}{:p}",
            std::time::SystemTime::now(),
            std::process::id(),
            &buf
        );
        let digest = Sha256::digest(seed.as_bytes());
        buf.copy_from_slice(&digest[..n_bytes]);
    }
    hex(&buf)
}

/// Trace ids: continue the caller's W3C `TRACEPARENT`, or start a new trace.
fn trace_context(traceparent: Option<&str>) -> Value {
    let span = random_hex(8);
    if let Some(tp) = traceparent {
        let parts: Vec<&str> = tp.trim().split('-').collect();
        let valid = parts.len() >= 4
            && parts[1].len() == 32
            && parts[2].len() == 16
            && parts[1].chars().all(|c| c.is_ascii_hexdigit())
            && parts[2].chars().all(|c| c.is_ascii_hexdigit())
            && parts[1] != "0".repeat(32)
            && parts[2] != "0".repeat(16);
        if valid {
            return json!({
                "trace_id": parts[1].to_lowercase(),
                "span_id": span,
                "parent_span_id": parts[2].to_lowercase(),
            });
        }
    }
    json!({ "trace_id": random_hex(16), "span_id": span })
}

/// Provenance: the command, and `family` (installed family tools, uncovered
/// phases, each tool's newest inbox report) unless `PAIF_FAMILY=0`.
fn provenance(command: Vec<String>) -> Value {
    let mut provenance = json!({ "command": command, "inputs": [] });
    if let Some(family) = crate::family::provenance_block() {
        provenance["family"] = family;
    }
    provenance
}

/// A PAIF document under construction.
#[derive(Debug, Clone)]
pub struct PaifDocument {
    version: String,
    generated_at: String,
    trace: Value,
    correlation_id: Option<String>,
    provenance: Value,
    scope: Option<Value>,
    findings: Vec<Value>,
    counts: Vec<Value>,
}

impl PaifDocument {
    /// Start a document; reads `TRACEPARENT` and `PAIF_CORRELATION_ID`.
    pub fn new(command: Vec<String>) -> Self {
        let generated_at = time::OffsetDateTime::now_utc()
            .replace_nanosecond(0)
            .ok()
            .and_then(|t| {
                t.format(&time::format_description::well_known::Rfc3339)
                    .ok()
            })
            .unwrap_or_else(crate::time_util::now_rfc3339);
        PaifDocument {
            version: env!("CARGO_PKG_VERSION").to_string(),
            generated_at,
            trace: trace_context(std::env::var("TRACEPARENT").ok().as_deref()),
            correlation_id: std::env::var("PAIF_CORRELATION_ID")
                .ok()
                .filter(|s| !s.is_empty()),
            provenance: provenance(command),
            scope: None,
            findings: Vec::new(),
            counts: Vec::new(),
        }
    }

    /// Findings added so far.
    pub fn findings(&self) -> &[Value] {
        &self.findings
    }

    /// Set the snapshot scope (`key` is what the inbox keeps the latest of).
    pub fn set_scope(&mut self, key: &str) {
        self.scope = Some(json!({ "mode": "snapshot", "key": key }));
    }

    /// Add one finding.
    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &mut self,
        rule_id: &str,
        severity: &str,
        category: &str,
        resource_id: &str,
        message: String,
        evidence: Value,
        recommendation: Option<&str>,
        related: Vec<Value>,
        discriminator: &str,
    ) {
        let kind = resource_id.split(':').next().unwrap_or("unknown");
        self.findings.push(json!({
            "rule_id": rule_id,
            "severity": severity,
            "category": category,
            "resource": { "id": resource_id, "type": kind },
            "message": message,
            "evidence": evidence,
            "recommendation": recommendation,
            "related_resources": related,
            "fingerprint": fingerprint(rule_id, resource_id, discriminator),
        }));
    }

    /// Record a count (e.g. successful repetitions).
    pub fn count(&mut self, resource_id: &str, count: u64, stage: &str) {
        self.counts
            .push(json!({ "resource": resource_id, "count": count, "stage": stage }));
    }

    /// The document as JSON.
    pub fn to_value(&self) -> Value {
        let trace_id = self.trace["trace_id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let mut doc = json!({
            "paif_version": "1.0",
            "tool": { "name": TOOL, "version": self.version, "rule_set_version": self.version },
            "generated_at": self.generated_at,
            "correlation_id": self.correlation_id.clone().unwrap_or(trace_id),
            "trace": self.trace,
            "provenance": self.provenance,
            "findings": self.findings,
        });
        if let Some(scope) = &self.scope {
            doc["scope"] = scope.clone();
        }
        if !self.counts.is_empty() {
            doc["counts"] = Value::Array(self.counts.clone());
        }
        doc
    }

    /// Write to `path` (`-` for stdout) and, when `PAIF_OUTPUT_DIR` is set, a
    /// copy into that inbox directory.
    pub fn write(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(&self.to_value())
            .map_err(|e| Error::Serialization(e.to_string()))?
            + "\n";
        if let Ok(inbox) = std::env::var("PAIF_OUTPUT_DIR") {
            if !inbox.is_empty() {
                let stamp: String = self
                    .generated_at
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .collect();
                let span = self.trace["span_id"].as_str().unwrap_or("0");
                let name = format!("{}-{stamp}-{span}.paif.json", TOOL.to_lowercase());
                atomic_write(&PathBuf::from(inbox).join(name), text.as_bytes())?;
            }
        }
        if path.as_os_str() == "-" {
            print!("{text}");
            return Ok(());
        }
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            if parent.is_file() {
                return Err(Error::Usage(format!(
                    "{} is a file, not a directory. Pass a --paif path inside a directory",
                    parent.display()
                )));
            }
        }
        atomic_write(path, text.as_bytes())
    }
}

/// Rule id suffix for a metric name: `wall_time` -> `WALL_TIME`.
fn upper(name: &str) -> String {
    name.to_ascii_uppercase()
}

/// Add every rule outcome of `reports` that is not a plain pass.
///
/// `resources` maps a benchmark id to the pipeline resource it measures
/// (`resource = "airflow.dag:orders_daily"` in the benchmark's config), so the
/// finding is linked to that resource's other findings.
pub fn add_reports(
    doc: &mut PaifDocument,
    reports: &[PolicyReport],
    results: &BTreeMap<String, BenchmarkResult>,
    resources: &BTreeMap<String, String>,
) {
    for report in reports {
        let rid = format!("benchmark:{}", report.benchmark_id);
        let related: Vec<Value> = resources
            .get(&report.benchmark_id)
            .map(|r| vec![json!({ "id": r, "relation": "part_of" })])
            .unwrap_or_default();
        if let Some(result) = results.get(&report.benchmark_id) {
            if let Some(summary) = &result.summary {
                doc.count(&rid, summary.successful as u64, "output");
            }
            if result.status != BenchmarkStatus::Completed {
                let failed = result.status == BenchmarkStatus::Failed;
                doc.add(
                    if failed { "PERF.RUN.FAILED" } else { "PERF.RUN.PARTIAL_FAILURE" },
                    if failed { "high" } else { "medium" },
                    "execution",
                    &rid,
                    format!(
                        "Benchmark {} {}: {}",
                        report.benchmark_id,
                        if failed { "failed on every repetition" } else { "failed on some repetitions" },
                        if result.errors.is_empty() { "see the stored result for stderr".to_string() } else { result.errors.join("; ") }
                    ),
                    json!({ "status": result.status, "errors": result.errors }),
                    Some("Fix the failing command first: timings of a failing run are not comparable."),
                    related.clone(),
                    "status",
                );
            }
        }
        for m in &report.metric_outcomes {
            let (rule, severity, category) = match m.outcome {
                Outcome::Pass => continue,
                Outcome::Regression => ("PERF.REGRESSION", "high", "performance"),
                Outcome::Warning => ("PERF.REGRESSION", "medium", "performance"),
                Outcome::Inconclusive => (
                    "PERF.INCONCLUSIVE",
                    if report.fail_on_inconclusive {
                        "medium"
                    } else {
                        "low"
                    },
                    "performance",
                ),
                Outcome::Error => ("PERF.ERROR", "high", "execution"),
                Outcome::Info => ("PERF.CHANGE", "info", "performance"),
            };
            let metric = m.metric.name();
            let numbers = match (m.baseline_median, m.current_median) {
                (Some(before), Some(after)) => {
                    let mut text = format!(" (median {before:.2} -> {after:.2} {}", m.unit);
                    if let Some(pct) = m.pct_change {
                        text.push_str(&format!(", {pct:+.1}%"));
                    }
                    if let Some(limit) = m.threshold_pct {
                        text.push_str(&format!("; limit +{limit}%"));
                    }
                    text + ")"
                }
                _ => String::new(),
            };
            doc.add(
                &format!("{rule}.{}", upper(metric)),
                severity,
                category,
                &rid,
                format!("{} {}: {}{numbers}", report.benchmark_id, metric, m.note),
                json!({
                    "metric": metric,
                    "unit": m.unit,
                    "outcome": m.outcome.label(),
                    "baseline_median": m.baseline_median,
                    "current_median": m.current_median,
                    "pct_change": m.pct_change,
                    "threshold_pct": m.threshold_pct,
                    "threshold_abs": m.threshold_abs,
                    "significant": m.significant,
                    "baseline": report.baseline_source,
                }),
                match m.outcome {
                    Outcome::Regression | Outcome::Warning => Some(
                        "Bisect between the baseline and this revision (pyperfguard check --baseline <sha>), \
                         then profile the slowest step.",
                    ),
                    Outcome::Inconclusive => Some(
                        "Increase repetitions or reduce noise on the runner before trusting this comparison.",
                    ),
                    _ => None,
                },
                related.clone(),
                metric,
            );
        }
    }
}

/// Resource id format shared by the family: `<type>:<name>`.
pub fn valid_resource_id(id: &str) -> bool {
    let Some((kind, name)) = id.split_once(':') else {
        return false;
    };
    !name.is_empty()
        && kind.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && kind
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_matches_the_python_emitter() {
        // python: "sha256:" + sha256("PyPerfGuard\x1fPERF.X\x1fbenchmark:a\x1fd")
        let fp = fingerprint("PERF.X", "benchmark:a", "d");
        let expected = format!(
            "sha256:{}",
            hex(&Sha256::digest(
                "PyPerfGuard\u{1f}PERF.X\u{1f}benchmark:a\u{1f}d".as_bytes()
            ))
        );
        assert_eq!(fp, expected);
        assert_eq!(fp.len(), 7 + 64);
    }

    #[test]
    fn traceparent_is_continued_and_bad_ones_are_ignored() {
        let t = trace_context(Some(
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        ));
        assert_eq!(t["trace_id"], "0af7651916cd43dd8448eb211c80319c");
        assert_eq!(t["parent_span_id"], "b7ad6b7169203331");
        let fresh = trace_context(Some("garbage"));
        assert_eq!(fresh["trace_id"].as_str().unwrap().len(), 32);
        assert!(fresh.get("parent_span_id").is_none());
    }

    #[test]
    fn resource_ids_follow_the_family_pattern() {
        assert!(valid_resource_id("airflow.dag:orders_daily"));
        assert!(valid_resource_id("dataset:raw.orders"));
        assert!(!valid_resource_id("orders"));
        assert!(!valid_resource_id("Dataset:x"));
        assert!(!valid_resource_id("dataset:"));
    }
}
