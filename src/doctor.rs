//! `orcon doctor`: rig health (endpoints, models, port) plus an audit of
//! the legacy `~/tools` self-improvement stack this app succeeds —
//! level scoring state, the jobs file, knowledge/memory files, and the
//! authorize ledger. Read-only; doctor never repairs or deletes anything.

use crate::config::Config;
use crate::memory::Bank;
use crate::rig::Rig;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Clone)]
pub struct Check {
    pub name: String,
    pub status: Status,
    pub detail: String,
}

impl Check {
    fn new(name: &str, status: Status, detail: impl Into<String>) -> Self {
        Check {
            name: name.to_string(),
            status,
            detail: detail.into(),
        }
    }
    pub fn marker(&self) -> &'static str {
        match self.status {
            Status::Pass => "PASS",
            Status::Warn => "WARN",
            Status::Fail => "FAIL",
        }
    }
}

fn file_age_days(path: &Path) -> Option<f64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let age = SystemTime::now().duration_since(modified).ok()?;
    Some(age.as_secs_f64() / 86400.0)
}

fn count_lines(path: &Path) -> Option<usize> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.lines().count())
}

/// Audit the legacy ~/tools stack. Pure filesystem reads.
pub fn audit_tools_dir(dir: &Path) -> Vec<Check> {
    let mut checks = Vec::new();

    // level.json — last capability score + staleness by mtime.
    let level_path = dir.join("level.json");
    match std::fs::read_to_string(&level_path) {
        Ok(text) => {
            let parsed: Result<serde_json::Value, _> = serde_json::from_str(&text);
            let age = file_age_days(&level_path).unwrap_or(999.0);
            match parsed {
                Ok(v) => {
                    let level = v.get("level").cloned().unwrap_or(serde_json::Value::Null);
                    let at = v
                        .get("measured_at")
                        .and_then(|x| x.as_str())
                        .unwrap_or("unknown time");
                    let status = if age > 2.0 {
                        Status::Warn
                    } else {
                        Status::Pass
                    };
                    checks.push(Check::new(
                        "legacy level score",
                        status,
                        format!("level={level} measured_at={at} ({age:.1}d old)"),
                    ));
                }
                Err(e) => checks.push(Check::new(
                    "legacy level score",
                    Status::Fail,
                    format!("level.json unparseable: {e}"),
                )),
            }
        }
        Err(_) => checks.push(Check::new(
            "legacy level score",
            Status::Warn,
            "no level.json found",
        )),
    }

    // jobs.json — level.py crashes on an empty/non-JSON jobs file.
    let jobs_path = dir.join("jobs.json");
    match std::fs::metadata(&jobs_path) {
        Ok(meta) if meta.len() == 0 => checks.push(Check::new(
            "legacy jobs file",
            Status::Fail,
            "jobs.json is empty (0 bytes) — legacy level.py crashes on this; OrCon does not read it",
        )),
        Ok(_) => match std::fs::read_to_string(&jobs_path) {
            Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(v) => {
                    let n = v
                        .as_object()
                        .map(|o| o.len())
                        .or_else(|| v.as_array().map(|a| a.len()))
                        .unwrap_or(0);
                    checks.push(Check::new(
                        "legacy jobs file",
                        Status::Pass,
                        format!("jobs.json valid ({n} top-level entries)"),
                    ));
                }
                Err(e) => checks.push(Check::new(
                    "legacy jobs file",
                    Status::Fail,
                    format!("jobs.json invalid JSON: {e}"),
                )),
            },
            Err(e) => checks.push(Check::new(
                "legacy jobs file",
                Status::Warn,
                format!("jobs.json unreadable: {e}"),
            )),
        },
        Err(_) => checks.push(Check::new(
            "legacy jobs file",
            Status::Warn,
            "no jobs.json found",
        )),
    }

    // knowledge/MEMORY.md — the cross-session memory corpus.
    let mem_path = dir.join("knowledge").join("MEMORY.md");
    match count_lines(&mem_path) {
        Some(lines) => checks.push(Check::new(
            "legacy knowledge memory",
            Status::Pass,
            format!("knowledge/MEMORY.md present ({lines} lines)"),
        )),
        None => checks.push(Check::new(
            "legacy knowledge memory",
            Status::Warn,
            "knowledge/MEMORY.md missing",
        )),
    }

    // authorize.json — permissions ledger presence (contents stay private).
    let auth_path = dir.join("authorize.json");
    match std::fs::metadata(&auth_path) {
        Ok(meta) => checks.push(Check::new(
            "legacy authorize ledger",
            Status::Pass,
            format!(
                "authorize.json present ({} bytes; OrCon never reads grant contents)",
                meta.len()
            ),
        )),
        Err(_) => checks.push(Check::new(
            "legacy authorize ledger",
            Status::Warn,
            "no authorize.json found",
        )),
    }

    // results.tsv — session outcome log.
    match count_lines(&dir.join("results.tsv")) {
        Some(lines) => checks.push(Check::new(
            "legacy results log",
            Status::Pass,
            format!("results.tsv present ({lines} rows)"),
        )),
        None => checks.push(Check::new(
            "legacy results log",
            Status::Warn,
            "no results.tsv found",
        )),
    }

    checks
}

pub fn default_tools_dir() -> PathBuf {
    if let Ok(p) = std::env::var("ORCON_TOOLS_DIR") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join("tools")
}

pub fn run_doctor(
    cfg: &Config,
    config_path: Option<&Path>,
    tools_dir: &Path,
    serve_port: u16,
) -> Vec<Check> {
    let mut checks = Vec::new();
    let rig = Rig { cfg };

    match config_path {
        Some(p) => checks.push(Check::new(
            "config file",
            Status::Pass,
            format!("loaded from {}", p.display()),
        )),
        None => checks.push(Check::new(
            "config file",
            Status::Warn,
            "no config file found — built-in defaults in use; run `orcon init`",
        )),
    }

    let health = rig.health_all();
    let mut any_up = false;
    for h in &health {
        if h.ok {
            any_up = true;
        }
        checks.push(Check::new(
            &format!("endpoint {}", h.name),
            if h.ok { Status::Pass } else { Status::Fail },
            format!("{} {} — {}", h.kind, h.base_url, h.detail),
        ));
    }
    if !any_up {
        checks.push(Check::new(
            "any endpoint reachable",
            Status::Fail,
            "no endpoint answered — start Ollama (`ollama serve`) or fix the config",
        ));
    }

    let models = rig.all_models();
    if models.is_empty() {
        checks.push(Check::new(
            "models available",
            Status::Warn,
            "no models listed by any reachable endpoint — e.g. `ollama pull qwen3:8b`",
        ));
    } else {
        checks.push(Check::new(
            "models available",
            Status::Pass,
            format!("{} model(s) across reachable endpoints", models.len()),
        ));
    }

    let loaded = rig.loaded_all();
    checks.push(Check::new(
        "models loaded in memory (ollama)",
        Status::Pass,
        if loaded.is_empty() {
            "none loaded (first chat pays cold-start)".to_string()
        } else {
            format!("loaded: {}", loaded.join(", "))
        },
    ));

    // Serve-port bind probe (bind then release; proves `orcon serve` can start).
    match std::net::TcpListener::bind(("127.0.0.1", serve_port)) {
        Ok(_) => checks.push(Check::new(
            "serve port free",
            Status::Pass,
            format!("127.0.0.1:{serve_port} can be bound"),
        )),
        Err(e) => checks.push(Check::new(
            "serve port free",
            Status::Warn,
            format!("127.0.0.1:{serve_port} unavailable: {e} (another orcon serve may be running)"),
        )),
    }

    // Portable memory bank (ORCON_HOME/memory): persistent chat sessions + facts.
    let bank = Bank::new();
    let (exists, facts, sessions) = bank.status();
    if exists && (facts > 0 || sessions > 0) {
        checks.push(Check::new(
            "memory bank",
            Status::Pass,
            format!(
                "{} fact(s), {} session(s) under {} (portable via ORCON_HOME)",
                facts,
                sessions,
                bank.root.display()
            ),
        ));
    } else {
        checks.push(Check::new(
            "memory bank",
            Status::Warn,
            "no memory bank yet — chat history is ephemeral across restarts until \
             `orcon remember …` or `orcon chat --session NAME` persists it (under ~/.orcon/memory)"
                .to_string(),
        ));
    }

    checks.extend(audit_tools_dir(tools_dir));
    checks
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn temp_tools_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orcon-doctor-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("knowledge")).unwrap();
        dir
    }

    #[test]
    fn audit_flags_empty_jobs_and_missing_files() {
        let dir = temp_tools_dir("empty");
        std::fs::write(dir.join("jobs.json"), "").unwrap();
        std::fs::write(
            dir.join("level.json"),
            r#"{"level": 84.7, "measured_at": "2026-12-09T17:36:44+00:00"}"#,
        )
        .unwrap();
        std::fs::write(dir.join("knowledge").join("MEMORY.md"), "# mem\nline2\n").unwrap();
        std::fs::write(dir.join("authorize.json"), "{}").unwrap();
        std::fs::write(dir.join("results.tsv"), "date\ttool\n").unwrap();

        let checks = audit_tools_dir(&dir);
        let jobs = checks
            .iter()
            .find(|c| c.name == "legacy jobs file")
            .unwrap();
        assert_eq!(jobs.status, Status::Fail);
        let mem = checks
            .iter()
            .find(|c| c.name == "legacy knowledge memory")
            .unwrap();
        assert_eq!(mem.status, Status::Pass);
        assert!(mem.detail.contains("2 lines"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audit_passes_valid_jobs() {
        let dir = temp_tools_dir("valid");
        let mut f = std::fs::File::create(dir.join("jobs.json")).unwrap();
        writeln!(f, r#"{{"jobs": []}}"#).unwrap();
        let checks = audit_tools_dir(&dir);
        let jobs = checks
            .iter()
            .find(|c| c.name == "legacy jobs file")
            .unwrap();
        assert_eq!(jobs.status, Status::Pass);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
