//! `pyperfguard family`: which tools of the Data Pipeline Reliability &
//! Quality family are installed, what they cover, and what they last reported.
//!
//! The tool list is the family registry, compiled in from
//! `python/pyperfguard/_family.json` (a copy kept in step by PyTaskWireCheck's
//! `family/sync.py`). The output is the family's `family-report/1` JSON, the
//! same document the Python tools' `family` commands print, and the compact
//! form goes into every PAIF report as `provenance.family`.
//!
//! A Rust binary cannot read Python package metadata, so a tool counts as
//! installed when its command is on `PATH` or next to this binary (where
//! `pip` puts every console script of an environment). With probing on, each
//! one found is run with `--version`; a command that cannot run (a stale
//! install whose interpreter is gone, say) is reported as broken and does not
//! count as covering anything.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::error::{Error, Result};

/// The family tool list, compiled in.
pub const REGISTRY_JSON: &str = include_str!("../python/pyperfguard/_family.json");
/// Format of the report `family --json` prints.
pub const FORMAT: &str = "family-report/1";
/// This tool's name in the registry.
pub const SELF_NAME: &str = "PyPerfGuard";

const SEVERITIES: [&str; 5] = ["critical", "high", "medium", "low", "info"];
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Parse and check the compiled-in tool list.
pub fn registry() -> Result<Value> {
    parse_registry(REGISTRY_JSON)
}

/// Parse and check a tool list; the error names every problem.
pub fn parse_registry(text: &str) -> Result<Value> {
    let data: Value = serde_json::from_str(text)
        .map_err(|e| Error::Internal(format!("the family tool list is not JSON: {e}")))?;
    let mut problems = Vec::new();
    for key in ["family", "registry_version", "phases", "tools"] {
        if data.get(key).is_none() {
            problems.push(format!("'{key}' is missing"));
        }
    }
    let phase_ids: Vec<&str> = data["phases"]
        .as_array()
        .map(|a| a.iter().filter_map(|p| p["id"].as_str()).collect())
        .unwrap_or_default();
    let mut seen = Vec::new();
    for (i, tool) in data["tools"].as_array().into_iter().flatten().enumerate() {
        for key in ["name", "distribution", "commands", "phases", "owns"] {
            if tool.get(key).is_none() {
                problems.push(format!("tools[{i}] has no '{key}'"));
            }
        }
        let name = tool["name"].as_str().unwrap_or_default().to_lowercase();
        if seen.contains(&name) {
            problems.push(format!("tool {name} is listed twice"));
        }
        seen.push(name.clone());
        for phase in tool["phases"].as_array().into_iter().flatten() {
            let phase = phase.as_str().unwrap_or_default();
            if !phase_ids.contains(&phase) {
                problems.push(format!("tool {name} names unknown phase {phase}"));
            }
        }
    }
    if problems.is_empty() {
        Ok(data)
    } else {
        Err(Error::Internal(format!(
            "the family tool list is invalid: {}",
            problems.join("; ")
        )))
    }
}

/// Where a command would run from: `PATH`, then this binary's directory.
pub fn find_command(name: &str, path_var: Option<&str>, own_dir: Option<&Path>) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = path_var
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    if let Some(dir) = own_dir {
        dirs.push(dir.to_path_buf());
    }
    let suffixes: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
            .split(';')
            .map(|s| s.to_lowercase())
            .chain(std::iter::once(String::new()))
            .collect()
    } else {
        vec![String::new()]
    };
    dirs.iter().find_map(|dir| {
        suffixes
            .iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|candidate| is_executable(candidate))
    })
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

fn shebang(path: &Path) -> Option<String> {
    let mut head = [0u8; 512];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    let line = String::from_utf8_lossy(&head[..n]);
    let first = line.lines().next()?;
    first
        .strip_prefix("#!")
        .and_then(|rest| rest.split_whitespace().next())
        .map(str::to_string)
}

/// Run `<command> --version`: `Ok(version)` or `Err(why it could not run)`.
pub fn probe_version(path: &Path) -> std::result::Result<Option<String>, String> {
    let shown = path.display();
    let mut child = match Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(interpreter) = shebang(path).filter(|i| !Path::new(i).exists()) {
                return Err(format!(
                    "{shown} cannot run: its interpreter {interpreter} no longer exists"
                ));
            }
            return Err(format!("'{shown} --version' could not start: {e}"));
        }
        Err(e) => return Err(format!("'{shown} --version' could not start: {e}")),
    };
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > PROBE_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "'{shown} --version' did not finish within {}s",
                    PROBE_TIMEOUT.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("'{shown} --version' failed: {e}")),
        }
    };
    let mut out = String::new();
    let mut err = String::new();
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_string(&mut out);
    }
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_string(&mut err);
    }
    if !status.success() {
        let last = if err.trim().is_empty() { &out } else { &err };
        let tail = last
            .trim()
            .lines()
            .last()
            .map(|l| format!(": {}", l.chars().take(200).collect::<String>()))
            .unwrap_or_default();
        let code = status
            .code()
            .map_or_else(|| "on a signal".to_string(), |c| c.to_string());
        return Err(format!("'{shown} --version' exited {code}{tail}"));
    }
    Ok(first_version(&format!("{out} {err}")))
}

/// The first `N.N[.N][suffix]` in `text`.
fn first_version(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for start in 0..bytes.len() {
        let word = |i: usize| bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.';
        let starts_cleanly = start == 0
            || !word(start - 1)
            || (matches!(bytes[start - 1], b'v' | b'V') && (start == 1 || !word(start - 2)));
        if !bytes[start].is_ascii_digit() || !starts_cleanly {
            continue;
        }
        let rest = &text[start..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')))
            .unwrap_or(rest.len());
        let candidate = rest[..end].trim_end_matches(['.', '-', '+']);
        let mut parts = candidate.split('.');
        let numeric = |p: Option<&str>| {
            p.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        };
        if numeric(parts.next())
            && parts
                .next()
                .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        {
            return Some(candidate.to_string());
        }
    }
    None
}

fn summarise(doc: &Value, file: &Path, now: time::OffsetDateTime) -> Value {
    let findings: Vec<&Value> = doc["findings"]
        .as_array()
        .map(|a| a.iter().filter(|f| f.is_object()).collect())
        .unwrap_or_default();
    let mut by_severity = Map::new();
    for sev in SEVERITIES {
        let n = findings.iter().filter(|f| f["severity"] == sev).count();
        if n > 0 {
            by_severity.insert(sev.into(), json!(n));
        }
    }
    let worst = SEVERITIES.iter().find(|s| by_severity.contains_key(**s));
    let command = doc["provenance"]["command"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .skip(1)
                .filter_map(Value::as_str)
                .find(|s| !s.starts_with('-'))
        })
        .map(str::to_string);
    let age = doc["generated_at"]
        .as_str()
        .and_then(crate::time_util::parse_rfc3339)
        .map(|t| (now - t).whole_seconds());
    json!({
        "file": file.file_name().map(|n| n.to_string_lossy().into_owned()),
        "tool_version": doc["tool"]["version"],
        "generated_at": doc["generated_at"],
        "age_seconds": age,
        "command": command,
        "scope": doc["scope"]["key"],
        "findings": findings.len(),
        "by_severity": by_severity,
        "worst": worst,
    })
}

/// Each family tool's newest readable PAIF report in `inbox`.
pub fn read_inbox(inbox: &Path, registry: &Value, now: time::OffsetDateTime) -> Result<Value> {
    if !inbox.is_dir() {
        return Err(Error::Usage(format!(
            "the findings inbox {} does not exist or is not a directory. Point --inbox (or \
             PAIF_OUTPUT_DIR) at the directory the tools write their PAIF copies to",
            inbox.display()
        )));
    }
    let entries = std::fs::read_dir(inbox).map_err(|source| Error::Io {
        context: format!("listing the findings inbox {}", inbox.display()),
        source,
    })?;
    let mut by_prefix: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".paif.json") && name.contains('-') && entry.path().is_file() {
            let prefix = name.split('-').next().unwrap_or_default().to_lowercase();
            by_prefix.entry(prefix).or_default().push(entry.path());
        }
    }
    let known: BTreeMap<String, String> = registry["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["name"].as_str())
        .map(|n| (n.to_lowercase(), n.to_string()))
        .collect();
    let mut reports = Map::new();
    let mut unreadable = Vec::new();
    let mut other = Map::new();
    for (prefix, mut files) in by_prefix {
        let Some(name) = known.get(&prefix) else {
            other.insert(prefix, json!(files.len()));
            continue;
        };
        files.sort();
        let mut latest = Value::Null;
        for file in files.iter().rev() {
            let parsed = std::fs::read_to_string(file)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()))
                .and_then(|doc| {
                    if doc.get("findings").is_some() {
                        Ok(doc)
                    } else {
                        Err("not a PAIF document (no 'findings')".to_string())
                    }
                });
            match parsed {
                Ok(doc) => {
                    latest = summarise(&doc, file, now);
                    break;
                }
                Err(reason) => unreadable.push(json!({
                    "file": file.file_name().map(|n| n.to_string_lossy().into_owned()),
                    "reason": reason,
                })),
            }
        }
        reports.insert(
            name.clone(),
            json!({ "reports": files.len(), "latest": latest }),
        );
    }
    Ok(json!({
        "path": inbox.display().to_string(),
        "reports": reports,
        "other_tools": other,
        "unreadable": unreadable,
    }))
}

/// Inputs to a family report; `None` fields come from the process.
#[derive(Debug, Default, Clone)]
pub struct Options {
    /// `--inbox DIR`.
    pub inbox: Option<PathBuf>,
    /// Run `--version` on tools found.
    pub probe: bool,
    /// `PATH` to search (default: the process's).
    pub path_var: Option<String>,
    /// `PAIF_OUTPUT_DIR` (default: the process's).
    pub paif_output_dir: Option<String>,
    /// Directory of this binary (default: `current_exe`'s).
    pub own_dir: Option<PathBuf>,
}

/// The `family-report/1` document.
pub fn build_report(registry: &Value, options: &Options) -> Result<Value> {
    let path_var = options
        .path_var
        .clone()
        .or_else(|| std::env::var("PATH").ok());
    let own_dir = options.own_dir.clone().or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
    });
    let mut tools = Vec::new();
    for entry in registry["tools"].as_array().into_iter().flatten() {
        let name = entry["name"].as_str().unwrap_or_default();
        let mut row = entry.clone();
        let found = entry["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find_map(|c| find_command(c, path_var.as_deref(), own_dir.as_deref()));
        let (status, version, error) = if name == SELF_NAME {
            (
                "this_tool",
                Some(env!("CARGO_PKG_VERSION").to_string()),
                None,
            )
        } else {
            match (&found, options.probe) {
                (None, _) => ("missing", None, None),
                (Some(_), false) => ("on_path", None, None),
                (Some(path), true) => match probe_version(path) {
                    Ok(version) => ("on_path", version, None),
                    Err(error) => ("broken", None, Some(error)),
                },
            }
        };
        row["status"] = json!(status);
        row["version"] = json!(version);
        row["path"] = json!(found.map(|p| p.display().to_string()));
        row["install"] = json!(format!(
            "pip install {}",
            entry["distribution"].as_str().unwrap_or(name)
        ));
        if let Some(error) = error {
            row["error"] = json!(error);
        }
        tools.push(row);
    }
    let present = |t: &&Value| !matches!(t["status"].as_str(), Some("missing" | "broken"));
    let has_phase = |t: &Value, id: &str| {
        t["phases"]
            .as_array()
            .is_some_and(|p| p.iter().any(|x| x == id))
    };
    let mut phases = Vec::new();
    for phase in registry["phases"].as_array().into_iter().flatten() {
        let id = phase["id"].as_str().unwrap_or_default();
        let covered: Vec<&Value> = tools
            .iter()
            .filter(present)
            .filter(|t| has_phase(t, id))
            .map(|t| &t["name"])
            .collect();
        let would: Vec<&Value> = tools
            .iter()
            .filter(|t| !present(t) && has_phase(t, id))
            .map(|t| &t["name"])
            .collect();
        let mut row = phase.clone();
        row["status"] = json!(if covered.is_empty() {
            "uncovered"
        } else {
            "covered"
        });
        row["covered_by"] = json!(covered);
        row["would_cover"] = json!(would);
        phases.push(row);
    }
    let now = time::OffsetDateTime::now_utc();
    let env_inbox = options
        .paif_output_dir
        .clone()
        .or_else(|| std::env::var("PAIF_OUTPUT_DIR").ok())
        .filter(|s| !s.is_empty());
    let inbox = match (&options.inbox, &env_inbox) {
        (Some(dir), _) => {
            let mut view = read_inbox(dir, registry, now)?;
            view["source"] = json!("--inbox");
            view
        }
        (None, Some(dir)) if std::fs::symlink_metadata(dir).is_err() => {
            // Tools create PAIF_OUTPUT_DIR with their first report: nothing yet.
            json!({
                "path": dir,
                "source": "PAIF_OUTPUT_DIR",
                "reports": {},
                "other_tools": {},
                "unreadable": [],
                "note": "does not exist yet; tools create it with their first report",
            })
        }
        (None, Some(dir)) => {
            let mut view = read_inbox(Path::new(dir), registry, now)?;
            view["source"] = json!("PAIF_OUTPUT_DIR");
            view
        }
        (None, None) => json!({
            "path": null,
            "note": "no findings inbox: set PAIF_OUTPUT_DIR (where the tools drop PAIF copies) \
                     or pass --inbox DIR",
        }),
    };
    let uncovered: Vec<&Value> = phases
        .iter()
        .filter(|p| p["status"] == "uncovered")
        .map(|p| &p["id"])
        .collect();
    Ok(json!({
        "format": FORMAT,
        "family": registry["family"],
        "registry_version": registry["registry_version"],
        "ownership": registry["ownership"],
        "generated_at": crate::time_util::now_rfc3339(),
        "self": { "name": SELF_NAME, "version": env!("CARGO_PKG_VERSION") },
        "installed": tools.iter().filter(present).count(),
        "total": tools.len(),
        "uncovered_phases": uncovered,
        "tools": tools,
        "phases": phases,
        "inbox": inbox,
    }))
}

/// The compact `provenance.family` block of PAIF reports: installed tools,
/// uncovered phases and (with `PAIF_OUTPUT_DIR`) each tool's newest inbox
/// report. Runs no command. `None` when `PAIF_FAMILY` is 0/off/false/no; a
/// failure is reported as `{"error": ...}` so the PAIF report is still written.
pub fn provenance_block() -> Option<Value> {
    let off = std::env::var("PAIF_FAMILY")
        .map(|v| {
            matches!(
                v.trim().to_lowercase().as_str(),
                "0" | "off" | "false" | "no"
            )
        })
        .unwrap_or(false);
    if off {
        return None;
    }
    let report = registry().and_then(|r| build_report(&r, &Options::default()));
    let report = match report {
        Ok(report) => report,
        Err(e) => return Some(json!({ "error": format!("family scan failed: {e}") })),
    };
    let installed: Vec<Value> = report["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| !matches!(t["status"].as_str(), Some("missing" | "broken")))
        .map(|t| json!({ "name": t["name"], "version": t["version"], "phases": t["phases"] }))
        .collect();
    let mut block = json!({
        "registry_version": report["registry_version"],
        "installed": installed,
        "uncovered_phases": report["uncovered_phases"],
    });
    if !report["inbox"]["path"].is_null() {
        let mut inbox = Map::new();
        for (name, item) in report["inbox"]["reports"].as_object().into_iter().flatten() {
            let latest = &item["latest"];
            if !latest.is_null() {
                inbox.insert(
                    name.clone(),
                    json!({
                        "generated_at": latest["generated_at"],
                        "command": latest["command"],
                        "findings": latest["findings"],
                        "worst": latest["worst"],
                    }),
                );
            }
        }
        block["inbox"] = Value::Object(inbox);
    }
    Some(block)
}

fn age(seconds: Option<i64>) -> String {
    match seconds {
        None => "unknown age".into(),
        Some(s) if s < 0 => "in the future (clock skew)".into(),
        Some(s) => [("d", 86_400), ("h", 3_600), ("m", 60)]
            .iter()
            .find(|(_, size)| s >= *size)
            .map_or_else(
                || format!("{s}s ago"),
                |(unit, size)| format!("{}{unit} ago", s / size),
            ),
    }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn names(v: &Value) -> Vec<&str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// The report as the terminal shows it.
pub fn render_text(report: &Value) -> String {
    let tools = report["tools"].as_array().cloned().unwrap_or_default();
    let w = tools.iter().map(|t| s(&t["name"]).len()).max().unwrap_or(0);
    let pad = " ".repeat(w);
    let mut out = vec![format!(
        "{} family, seen from {} {}",
        s(&report["family"]),
        SELF_NAME,
        s(&report["self"]["version"])
    )];
    if let Some(url) = report["ownership"].as_str() {
        out.push(format!("Who owns what: {url}"));
    }
    out.push(String::new());
    out.push(format!(
        "Installed: {} of {}",
        report["installed"], report["total"]
    ));
    for t in &tools {
        let note = match s(&t["status"]) {
            "this_tool" => "this tool",
            "installed" => "installed",
            "on_path" => "on PATH",
            _ => continue,
        };
        out.push(format!(
            "  {:<w$}  {:<10} {:<12} {}",
            s(&t["name"]),
            t["version"].as_str().unwrap_or("?"),
            note,
            names(&t["phases"]).join(", ")
        ));
        out.push(format!("  {pad}  {}", s(&t["owns"])));
        if let Some(cmd) = t["paif_command"].as_str() {
            out.push(format!("  {pad}  PAIF: {cmd}"));
        }
    }
    let broken: Vec<&Value> = tools.iter().filter(|t| t["status"] == "broken").collect();
    if !broken.is_empty() {
        out.push(String::new());
        out.push(format!("Found but not working: {}", broken.len()));
        for t in broken {
            out.push(format!("  {:<w$}  {}", s(&t["name"]), s(&t["path"])));
            out.push(format!(
                "  {pad}  {}; reinstall with: {}",
                s(&t["error"]),
                s(&t["install"])
            ));
        }
    }
    let missing: Vec<&Value> = tools.iter().filter(|t| t["status"] == "missing").collect();
    if !missing.is_empty() {
        let iw = missing
            .iter()
            .map(|t| s(&t["install"]).len())
            .max()
            .unwrap_or(0);
        out.push(String::new());
        out.push(format!("Not installed: {}", missing.len()));
        for t in missing {
            out.push(format!(
                "  {:<w$}  {:<iw$}  {}",
                s(&t["name"]),
                s(&t["install"]),
                s(&t["owns"])
            ));
        }
    }
    let phases = report["phases"].as_array().cloned().unwrap_or_default();
    let pw = phases
        .iter()
        .map(|p| s(&p["name"]).len())
        .max()
        .unwrap_or(0);
    out.push(String::new());
    out.push("Pipeline phases".into());
    for p in &phases {
        let covered = names(&p["covered_by"]);
        if covered.is_empty() {
            let would = names(&p["would_cover"]);
            let hint = if would.is_empty() {
                String::new()
            } else {
                format!(" (install {})", would.join(" or "))
            };
            out.push(format!("  {:<pw$}  NOT COVERED{hint}", s(&p["name"])));
        } else {
            out.push(format!(
                "  {:<pw$}  covered by {}",
                s(&p["name"]),
                covered.join(", ")
            ));
        }
    }
    out.push(String::new());
    let inbox = &report["inbox"];
    if inbox["path"].is_null() {
        out.push(format!("Findings inbox: {}", s(&inbox["note"])));
        return out.join("\n") + "\n";
    }
    out.push(format!(
        "Findings inbox: {} ({})",
        s(&inbox["path"]),
        s(&inbox["source"])
    ));
    let reports = inbox["reports"].as_object().cloned().unwrap_or_default();
    if let Some(note) = inbox["note"].as_str() {
        out.push(format!("  {note}"));
    } else if reports.is_empty() {
        out.push("  no reports from family tools yet".into());
    }
    for (name, item) in &reports {
        let latest = &item["latest"];
        if latest.is_null() {
            out.push(format!(
                "  {name:<w$}  {} report(s), none readable",
                item["reports"]
            ));
            continue;
        }
        let counts: Vec<String> = latest["by_severity"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(sev, n)| format!("{n} {sev}"))
            .collect();
        let counts = if counts.is_empty() {
            "no findings".to_string()
        } else {
            counts.join(", ")
        };
        out.push(format!(
            "  {name:<w$}  {:<10} {:<14} {counts}  ({} report(s) in the inbox)",
            latest["command"].as_str().unwrap_or("-"),
            age(latest["age_seconds"].as_i64()),
            item["reports"]
        ));
    }
    for u in inbox["unreadable"].as_array().into_iter().flatten() {
        out.push(format!(
            "  unreadable: {} ({})",
            s(&u["file"]),
            s(&u["reason"])
        ));
    }
    for (prefix, n) in inbox["other_tools"].as_object().into_iter().flatten() {
        out.push(format!(
            "  {n} report(s) from {prefix}, which is not in the family list"
        ));
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry_with(extra: &[(&str, &str, &str)]) -> Value {
        let mut tools = vec![json!({
            "name": SELF_NAME, "distribution": "pyperfguard", "commands": ["pyperfguard"],
            "phases": ["operate"], "owns": "performance",
        })];
        for (name, cmd, phase) in extra {
            tools.push(json!({
                "name": name, "distribution": name.to_lowercase(), "commands": [cmd],
                "phases": [phase], "owns": format!("{name} things"),
            }));
        }
        json!({
            "family": "Test", "registry_version": "1",
            "phases": [{"id": "operate", "name": "Operate"}, {"id": "build", "name": "Build"}],
            "tools": tools,
        })
    }

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn compiled_in_registry_is_valid_and_lists_this_tool() {
        let reg = registry().unwrap();
        assert!(reg["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == SELF_NAME));
    }

    #[test]
    fn invalid_registry_names_each_problem() {
        let err = parse_registry(r#"{"phases": [], "tools": [{"name": "X", "phases": ["fly"]}]}"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("'family' is missing"), "{err}");
        assert!(err.contains("tools[0] has no 'owns'"), "{err}");
        assert!(err.contains("unknown phase fly"), "{err}");
    }

    #[test]
    fn versions_are_pulled_out_of_version_output() {
        assert_eq!(first_version("tool 1.2.3"), Some("1.2.3".into()));
        assert_eq!(first_version("v0.5.0-rc1 (abc)"), Some("0.5.0-rc1".into()));
        assert_eq!(first_version("PyStreamXL 6.3.0\n"), Some("6.3.0".into()));
        assert_eq!(first_version("no version here 7"), None);
        assert_eq!(first_version("build abc1.2 then 3.4"), Some("3.4".into()));
    }

    #[cfg(unix)]
    #[test]
    fn report_finds_working_broken_and_missing_tools() {
        let dir = tempfile::tempdir().unwrap();
        script(dir.path(), "runner", "#!/bin/sh\necho 'runner 2.0.1'\n");
        script(dir.path(), "stale", "#!/nowhere/python3.11\n");
        let reg = registry_with(&[
            ("Runner", "runner", "build"),
            ("Stale", "stale", "operate"),
            ("Gone", "gone", "build"),
        ]);
        let options = Options {
            probe: true,
            path_var: Some(dir.path().display().to_string()),
            paif_output_dir: Some(String::new()),
            own_dir: Some(PathBuf::from("/nonexistent")),
            ..Options::default()
        };
        let report = build_report(&reg, &options).unwrap();
        let status: Vec<&str> = report["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["status"].as_str().unwrap())
            .collect();
        assert_eq!(status, ["this_tool", "on_path", "broken", "missing"]);
        assert_eq!(report["tools"][1]["version"], "2.0.1");
        assert!(report["tools"][2]["error"]
            .as_str()
            .unwrap()
            .contains("interpreter /nowhere/python3.11 no longer exists"));
        assert_eq!(report["installed"], 2);
        assert_eq!(report["uncovered_phases"], json!([]));
        let text = render_text(&report);
        assert!(text.contains("Found but not working: 1"), "{text}");
        assert!(text.contains("set PAIF_OUTPUT_DIR"), "{text}");
    }

    #[test]
    fn inbox_newest_report_per_tool() {
        let dir = tempfile::tempdir().unwrap();
        let doc = |at: &str, sevs: &[&str]| {
            json!({
                "tool": {"name": "Runner", "version": "1"},
                "generated_at": at,
                "provenance": {"command": ["runner", "check", "--x"]},
                "findings": sevs.iter().map(|s| json!({"severity": s})).collect::<Vec<_>>(),
            })
            .to_string()
        };
        std::fs::write(
            dir.path().join("runner-20261214T100000Z-a.paif.json"),
            doc("2026-12-14T10:00:00Z", &["low"]),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("runner-20261214T110000Z-b.paif.json"),
            doc("2026-12-14T11:00:00.123456789Z", &["high", "high"]),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("runner-20261214T120000Z-c.paif.json"),
            "{bad",
        )
        .unwrap();
        std::fs::write(dir.path().join("other-1-x.paif.json"), "{}").unwrap();
        let reg = registry_with(&[("Runner", "runner", "build")]);
        let now = time::macros::datetime!(2026-12-14 12:00 UTC);
        let view = read_inbox(dir.path(), &reg, now).unwrap();
        let latest = &view["reports"]["Runner"]["latest"];
        assert_eq!(view["reports"]["Runner"]["reports"], 3);
        assert_eq!(latest["by_severity"], json!({"high": 2}));
        assert_eq!(latest["worst"], "high");
        assert_eq!(latest["command"], "check");
        assert_eq!(latest["age_seconds"], 3599);
        assert_eq!(
            view["unreadable"][0]["file"],
            "runner-20261214T120000Z-c.paif.json"
        );
        assert_eq!(view["other_tools"], json!({"other": 1}));
    }

    #[test]
    fn missing_inbox_is_a_usage_error() {
        let err = read_inbox(
            Path::new("/no/such/inbox"),
            &registry_with(&[]),
            time::OffsetDateTime::now_utc(),
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), crate::error::exit::CONFIG);
        assert!(err.to_string().contains("does not exist"));
    }
}
