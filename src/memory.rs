//! Portable memory bank: persistent chat sessions + remembered facts,
//! stored as plain JSON/Markdown under ORCON_HOME (default `~/.orcon`).
//! Move the directory (or point ORCON_HOME at a USB stick) and the bank
//! travels with the rig — no server, no database, no lock-in.
//!
//! Layout:
//!   $ORCON_HOME/memory/facts.md            appended lines from `orcon remember`
//!   $ORCON_HOME/memory/sessions/<n>.json   {name, updated_unix, messages:[...]}

use crate::rig::ChatMsg;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Session used when CLI `chat` is given no `--session` (persistence by default).
pub const DEFAULT_CLI_SESSION: &str = "default";
/// Session used when dashboard/API chat omits `session` (persistence by default).
pub const DEFAULT_API_SESSION: &str = "dashboard";

pub fn home_dir() -> PathBuf {
    if let Ok(p) = std::env::var("ORCON_HOME") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".orcon")
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Format a unix timestamp as `YYYY-MM-DDTHH:MM:SSZ` (UTC, no chrono dep).
pub fn format_ts(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let tod = secs % 86400;
    let (h, m, s) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    // Civil-from-days (Howard Hinnant's algorithm), proleptic Gregorian.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

/// Session/fact names: safe single path components only.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name != "."
        && name != ".."
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionFile {
    pub name: String,
    pub updated_unix: u64,
    pub messages: Vec<ChatMsg>,
}

#[derive(Debug, Clone)]
pub struct SessionInfo {
    pub name: String,
    pub messages: usize,
    pub updated_unix: u64,
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub source: String,
    pub line: String,
    pub score: usize,
}

#[derive(Debug)]
pub struct Bank {
    pub root: PathBuf,
}

impl Bank {
    pub fn new() -> Self {
        Self::with_root(home_dir().join("memory"))
    }

    pub fn with_root(root: PathBuf) -> Self {
        Bank { root }
    }

    pub fn facts_path(&self) -> PathBuf {
        self.root.join("facts.md")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.root.join("sessions")
    }

    pub fn session_path(&self, name: &str) -> Result<PathBuf, String> {
        if !valid_name(name) {
            return Err(format!(
                "invalid session name '{name}' (use letters/digits/._-, max 64 chars, start alphanumeric)"
            ));
        }
        Ok(self.sessions_dir().join(format!("{name}.json")))
    }

    /// Append one timestamped fact line. Never executes anything.
    pub fn remember(&self, text: &str) -> Result<PathBuf, String> {
        let clean: String = text
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .collect::<String>()
            .trim()
            .to_string();
        if clean.is_empty() {
            return Err("nothing to remember (empty text)".to_string());
        }
        std::fs::create_dir_all(&self.root)
            .map_err(|e| format!("create {}: {e}", self.root.display()))?;
        let path = self.facts_path();
        let line = format!("- {} {}\n", format_ts(now_unix()), clean);
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        use std::io::Write as _;
        let mut f = opts
            .open(&path)
            .map_err(|e| format!("open {}: {e}", path.display()))?;
        f.write_all(line.as_bytes())
            .map_err(|e| format!("append fact: {e}"))?;
        Ok(path)
    }

    pub fn facts(&self) -> Vec<String> {
        match std::fs::read_to_string(self.facts_path()) {
            Ok(text) => text.lines().map(str::to_string).collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn save_session(&self, name: &str, messages: &[ChatMsg]) -> Result<PathBuf, String> {
        let path = self.session_path(name)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        let file = SessionFile {
            name: name.to_string(),
            updated_unix: now_unix(),
            messages: messages.to_vec(),
        };
        let text =
            serde_json::to_string_pretty(&file).map_err(|e| format!("serialize session: {e}"))?;
        std::fs::write(&path, text + "\n").map_err(|e| format!("write {}: {e}", path.display()))?;
        Ok(path)
    }

    /// Load a session if present; Ok(None) when it does not exist yet.
    pub fn load_session(&self, name: &str) -> Result<Option<Vec<ChatMsg>>, String> {
        let path = self.session_path(name)?;
        if !path.exists() {
            return Ok(None);
        }
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let file: SessionFile =
            serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))?;
        Ok(Some(file.messages))
    }

    pub fn list_sessions(&self) -> Vec<SessionInfo> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(self.sessions_dir()) else {
            return out;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|x| x == "json") {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    if let Ok(file) = serde_json::from_str::<SessionFile>(&text) {
                        out.push(SessionInfo {
                            name: file.name,
                            messages: file.messages.len(),
                            updated_unix: file.updated_unix,
                        });
                    }
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Every recallable line: facts verbatim, session messages as
    /// `session:<name> role: content` per physical line.
    fn corpus(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for line in self.facts() {
            out.push(("facts".to_string(), line));
        }
        for info in self.list_sessions() {
            if let Ok(Some(messages)) = self.load_session(&info.name) {
                for m in messages {
                    let flat = format!("{}: {}", m.role, m.content).replace('\n', " ");
                    out.push((format!("session:{}", info.name), flat));
                }
            }
        }
        out
    }

    /// Search the bank. No query → most recent facts. With a query →
    /// substring term scoring, best hits first (cap 20).
    pub fn recall(&self, query: Option<&str>) -> Vec<Hit> {
        let corpus = self.corpus();
        let terms: Vec<String> = query
            .map(|q| {
                q.to_lowercase()
                    .split_whitespace()
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if terms.is_empty() {
            let mut hits: Vec<Hit> = corpus
                .into_iter()
                .filter(|(src, _)| src == "facts")
                .rev()
                .take(20)
                .map(|(source, line)| Hit {
                    source,
                    line,
                    score: 0,
                })
                .collect();
            hits.reverse();
            return hits;
        }
        let mut hits: Vec<Hit> = Vec::new();
        for (source, line) in corpus {
            let lower = line.to_lowercase();
            let score: usize = terms
                .iter()
                .map(|t| lower.matches(t.as_str()).count())
                .sum();
            if score > 0 {
                hits.push(Hit {
                    source,
                    line,
                    score,
                });
            }
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.score));
        hits.truncate(20);
        hits
    }

    pub fn status(&self) -> (bool, usize, usize) {
        // (bank exists at all, fact lines, session count)
        let exists = self.root.exists();
        (exists, self.facts().len(), self.list_sessions().len())
    }
}

impl Default for Bank {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_bank(tag: &str) -> Bank {
        let dir = std::env::temp_dir().join(format!("orcon-bank-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Bank::with_root(dir.join("memory"))
    }

    #[test]
    fn timestamp_vectors() {
        assert_eq!(format_ts(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_ts(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(format_ts(951_782_400), "2000-02-29T00:00:00Z"); // leap day
        assert_eq!(format_ts(1_665_052_800), "2022-10-06T10:40:00Z");
    }

    #[test]
    fn name_validation() {
        assert!(valid_name("default"));
        assert!(valid_name("rig-1_test.v2"));
        assert!(!valid_name(""));
        assert!(!valid_name("../escape"));
        assert!(!valid_name("a/b"));
        assert!(!valid_name(".hidden"));
        assert!(!valid_name(".."));
        assert!(!valid_name(&"x".repeat(65)));
    }

    #[test]
    fn remember_recall_and_sessions_round_trip() {
        let bank = temp_bank("roundtrip");
        bank.remember("The rig Ollama lives on port 11434").unwrap();
        bank.remember("Blue project codename is ORCA").unwrap();
        bank.remember("Ignore this line about cooking").unwrap();

        let hits = bank.recall(Some("orca rig"));
        assert!(!hits.is_empty());
        assert!(hits[0].line.contains("ORCA") || hits[0].line.contains("rig"));
        assert_eq!(bank.recall(Some("zzzznomatch")).len(), 0);

        let recent = bank.recall(None);
        assert_eq!(recent.len(), 3);

        let msgs = vec![
            ChatMsg::user("my codename word is ORCA"),
            ChatMsg::assistant("Noted: ORCA."),
        ];
        bank.save_session("smoke", &msgs).unwrap();
        let loaded = bank.load_session("smoke").unwrap().expect("saved");
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].content, "my codename word is ORCA");
        assert!(bank.load_session("absent").unwrap().is_none());
        assert!(bank.load_session("../escape").is_err());

        let sessions = bank.list_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].name, "smoke");

        let hits2 = bank.recall(Some("orca"));
        assert!(hits2.iter().any(|h| h.source == "session:smoke"));

        let (exists, facts, sess) = bank.status();
        assert!(exists);
        assert_eq!(facts, 3);
        assert_eq!(sess, 1);
        let _ = std::fs::remove_dir_all(bank.root.parent().unwrap());
    }
}
