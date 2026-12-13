//! Portable memory bank: persistent chat sessions + remembered facts,
//! stored as plain JSON/Markdown under ORCON_HOME (default `~/.orconx`).
//! Move the directory (or point ORCON_HOME at a USB stick) and the bank
//! travels with the rig — no server, no database, no lock-in.
//!
//! Layout:
//!   $ORCON_HOME/memory/facts.md            appended lines from `orconx remember`
//!   $ORCON_HOME/memory/sessions/<n>.json   {name, updated_unix, messages:[...]}

use crate::rig::ChatMsg;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Session used when CLI `chat` is given no `--session` (persistence by default).
pub const DEFAULT_CLI_SESSION: &str = "default";
/// Session used when dashboard/API chat omits `session` (persistence by default).
pub const DEFAULT_API_SESSION: &str = "dashboard";

/// Memory bank root's parent — the same portable home as the config
/// (`ORCONX_HOME`, legacy `ORCON_HOME`, else `~/.orconx` with `~/.orcon`
/// fallback for pre-rename installs). See `config::config_home`.
pub fn home_dir() -> PathBuf {
    crate::config::Config::config_home()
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

fn sanitize_label(label: &str) -> String {
    let cleaned: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    cleaned.trim_matches('-').chars().take(40).collect()
}

fn copy_tree(src: &Path, dest: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
    let mut count = 0usize;
    for entry in std::fs::read_dir(src).map_err(|e| format!("read {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("read entry: {e}"))?;
        let from = entry.path();
        let to = dest.join(entry.file_name());
        if from.is_dir() {
            count += copy_tree(&from, &to)?;
        } else {
            std::fs::copy(&from, &to).map_err(|e| format!("copy {}: {e}", from.display()))?;
            count += 1;
        }
    }
    Ok(count)
}

/// (relative path, size) for every file under `dir`, sorted by path.
fn walk_files(dir: &Path, base: &Path) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            out.extend(walk_files(&p, base));
        } else if let Ok(meta) = entry.metadata() {
            let rel = p
                .strip_prefix(base)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, meta.len()));
        }
    }
    out.sort();
    out
}

#[derive(Debug, Clone)]
pub struct ArchiveInfo {
    pub id: String,
    pub label: Option<String>,
    pub created: String,
    pub path: PathBuf,
    pub files: usize,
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
        for t in self.tasks() {
            let src = format!("task:#{} {}", t.idx, t.title);
            if !t.request.is_empty() {
                out.push((src.clone(), format!("request: {}", t.request)));
            }
            for r in &t.results {
                out.push((src.clone(), format!("result: {r}")));
            }
            for a in &t.actions {
                out.push((src.clone(), format!("action: {a}")));
            }
            for l in &t.links {
                out.push((src.clone(), format!("link: {l}")));
            }
            for b in &t.builds {
                out.push((src.clone(), format!("build: {b}")));
            }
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

    pub fn status(&self) -> (bool, usize, usize, usize, usize) {
        // (bank exists, fact lines, session count, task count, archive count)
        let exists = self.root.exists();
        (
            exists,
            self.facts().len(),
            self.list_sessions().len(),
            self.tasks().len(),
            self.list_archives().len(),
        )
    }

    /// Save a generated report file under `memory/reports/`; returns its path.
    pub fn save_report(&self, content: &str) -> Result<PathBuf, String> {
        let dir = self.root.join("reports");
        std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let name = format!("xray-{}.md", format_ts(now_unix()).replace(':', "-"));
        let path = dir.join(name);
        let mut text = content.to_string();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        std::fs::write(&path, text).map_err(|e| format!("write {}: {e}", path.display()))?;
        Ok(path)
    }

    pub fn archives_dir(&self) -> PathBuf {
        self.root.join("archives")
    }

    /// Snapshot the whole bank (tasks/facts/sessions/reports) into
    /// `archives/<id>/` with a manifest. Portable plain files — copy the
    /// folder anywhere, restore with `restore_archive`.
    pub fn create_archive(&self, label: Option<&str>) -> Result<PathBuf, String> {
        if !self.root.exists() {
            return Err("memory bank does not exist yet — nothing to archive".to_string());
        }
        let clean_label = label.map(sanitize_label).filter(|s| !s.is_empty());
        let mut id = format_ts(now_unix()).replace(':', "-");
        if let Some(l) = &clean_label {
            id = format!("{id}-{l}");
        }
        let dest = self.archives_dir().join(&id);
        if dest.exists() {
            return Err(format!("archive '{id}' already exists"));
        }
        std::fs::create_dir_all(&dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
        for name in ["tasks.md", "facts.md"] {
            let src = self.root.join(name);
            if src.exists() {
                std::fs::copy(&src, dest.join(name)).map_err(|e| format!("copy {name}: {e}"))?;
            }
        }
        for sub in ["sessions", "reports"] {
            let src = self.root.join(sub);
            if src.is_dir() {
                copy_tree(&src, &dest.join(sub))?;
            }
        }
        let (exists, facts, sessions, tasks, _) = self.status();
        let _ = exists;
        let manifest = serde_json::json!({
            "id": id,
            "label": clean_label,
            "created_unix": now_unix(),
            "created": format_ts(now_unix()),
            "source_root": self.root.display().to_string(),
            "counts": {"facts": facts, "sessions": sessions, "tasks": tasks},
            "files": walk_files(&dest, &dest)
                .iter()
                .map(|(rel, size)| serde_json::json!({"path": rel, "size_bytes": size}))
                .collect::<Vec<_>>(),
        });
        std::fs::write(
            dest.join("manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap() + "\n",
        )
        .map_err(|e| format!("write manifest: {e}"))?;
        Ok(dest)
    }

    pub fn list_archives(&self) -> Vec<ArchiveInfo> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(self.archives_dir()) else {
            return out;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().to_string();
            let mut label: Option<String> = None;
            let mut created = id.clone();
            if let Ok(text) = std::fs::read_to_string(path.join("manifest.json")) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    label = v.get("label").and_then(|x| x.as_str()).map(str::to_string);
                    if let Some(c) = v.get("created").and_then(|x| x.as_str()) {
                        created = c.to_string();
                    }
                }
            }
            out.push(ArchiveInfo {
                id,
                label,
                created,
                path: path.clone(),
                files: walk_files(&path, &path).len(),
            });
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Copy one archive's layers into `dest_root` (replacing tasks/facts/
    /// sessions/reports there). Returns the number of files copied.
    pub fn restore_archive_to(&self, id: &str, dest: &Path) -> Result<usize, String> {
        let src = self.archives_dir().join(id);
        if !src.is_dir() {
            let known: Vec<String> = self.list_archives().iter().map(|a| a.id.clone()).collect();
            return Err(format!(
                "no archive '{id}' (known: {})",
                if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                }
            ));
        }
        std::fs::create_dir_all(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
        let mut count = 0usize;
        for name in ["tasks.md", "facts.md"] {
            let s = src.join(name);
            let d = dest.join(name);
            if s.exists() {
                std::fs::copy(&s, &d).map_err(|e| format!("restore {name}: {e}"))?;
                count += 1;
            } else if d.exists() {
                std::fs::remove_file(&d).map_err(|e| format!("remove {name}: {e}"))?;
            }
        }
        for sub in ["sessions", "reports"] {
            let s = src.join(sub);
            let d = dest.join(sub);
            if s.is_dir() {
                if d.exists() {
                    std::fs::remove_dir_all(&d).map_err(|e| format!("clear {sub}: {e}"))?;
                }
                count += copy_tree(&s, &d)?;
            } else if d.exists() {
                std::fs::remove_dir_all(&d).map_err(|e| format!("remove {sub}: {e}"))?;
            }
        }
        Ok(count)
    }

    /// Restore an archive into this bank, first taking a safety archive of
    /// the current bank (when non-empty) labeled `pre-restore`.
    pub fn restore_archive(&self, id: &str) -> Result<usize, String> {
        let (_, facts, sessions, tasks, _) = self.status();
        if facts + sessions + tasks > 0 {
            self.create_archive(Some("pre-restore"))?;
        }
        let root = self.root.clone();
        self.restore_archive_to(id, &root)
    }

    pub fn tasks_path(&self) -> PathBuf {
        self.root.join("tasks.md")
    }

    pub fn tasks(&self) -> Vec<TaskEntry> {
        match std::fs::read_to_string(self.tasks_path()) {
            Ok(text) => parse_tasks(&text),
            Err(_) => Vec::new(),
        }
    }

    /// Append one structured task entry; returns its 1-based index.
    /// This is the rebuild-oriented memory unit: request, bullet results,
    /// concrete actions, links, and build info — small enough to reload.
    pub fn append_task(&self, draft: &TaskDraft) -> Result<usize, String> {
        std::fs::create_dir_all(&self.root)
            .map_err(|e| format!("create {}: {e}", self.root.display()))?;
        let idx = self.tasks().len() + 1;
        let path = self.tasks_path();
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        let mut block = String::new();
        if !existing.is_empty() {
            block.push('\n');
        }
        block.push_str(&format!(
            "## #{idx} {} — {}\n",
            format_ts(now_unix()),
            single_line(&draft.title, 120)
        ));
        let mut line = |key: &str, val: &str| {
            let v = single_line(val, 500);
            if !v.is_empty() {
                block.push_str(&format!("- {key}: {v}\n"));
            }
        };
        line("request", &draft.request);
        for r in &draft.results {
            line("result", r);
        }
        for a in &draft.actions {
            line("action", a);
        }
        for l in &draft.links {
            line("link", l);
        }
        for b in &draft.builds {
            line("build", b);
        }
        line("meta", &draft.meta);
        use std::io::Write as _;
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        let mut f = opts
            .open(&path)
            .map_err(|e| format!("open {}: {e}", path.display()))?;
        f.write_all(block.as_bytes())
            .map_err(|e| format!("append task: {e}"))?;
        Ok(idx)
    }
}

impl Default for Bank {
    fn default() -> Self {
        Self::new()
    }
}

/// A distilled, rebuild-oriented task entry (see tasks.md format).
#[derive(Debug, Clone, Default)]
pub struct TaskDraft {
    pub title: String,
    pub request: String,
    pub results: Vec<String>,
    pub actions: Vec<String>,
    pub links: Vec<String>,
    pub builds: Vec<String>,
    pub meta: String,
}

#[derive(Debug, Clone)]
pub struct TaskEntry {
    pub idx: usize,
    pub ts: String,
    pub title: String,
    pub request: String,
    pub results: Vec<String>,
    pub actions: Vec<String>,
    pub links: Vec<String>,
    pub builds: Vec<String>,
    pub meta: String,
}

fn single_line(s: &str, max_chars: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&flat, max_chars)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Title from a request: first words, punctuation trimmed, ≤60 chars.
pub fn derive_title(request: &str) -> String {
    let flat = request.split_whitespace().collect::<Vec<_>>().join(" ");
    let flat = flat.trim_end_matches(['?', '!', '.']);
    // Accumulate whole words up to the 60-char budget.
    let mut title = String::new();
    for w in flat.split_whitespace() {
        let next_len = if title.is_empty() {
            w.chars().count()
        } else {
            title.chars().count() + 1 + w.chars().count()
        };
        if next_len > 60 && !title.is_empty() {
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(w);
    }
    if title.is_empty() {
        "chat exchange".to_string()
    } else {
        title
    }
}

fn clean_bullet(line: &str) -> String {
    let mut t = line.trim();
    // Strip markdown structure: headings, bullets, numbering, bold.
    while let Some(rest) = t.strip_prefix('#') {
        t = rest.trim_start();
    }
    for p in ["- ", "* ", "• "] {
        if let Some(rest) = t.strip_prefix(p) {
            t = rest;
            break;
        }
    }
    // Leading "1. " / "2) " numbering.
    let digits: usize = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        let rest = &t[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            t = r;
        }
    }
    t.replace("**", "").replace("__", "")
}

fn is_structured(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('#')
        || t.starts_with("- ")
        || t.starts_with("* ")
        || t.starts_with("•")
        || (t.chars().take_while(|c| c.is_ascii_digit()).count() > 0
            && (t.contains(". ") || t.contains(") ")))
}

/// Distill a reply into ≤5 short result bullets, preferring lines the
/// model itself structured (headings/bullets/numbering).
pub fn result_bullets(reply: &str) -> Vec<String> {
    let mut candidates: Vec<(u8, usize, String)> = Vec::new();
    let mut in_code = false;
    for (order, raw) in reply.lines().enumerate() {
        if raw.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        let cleaned = single_line(&clean_bullet(raw), 160);
        if cleaned.chars().count() < 12 {
            continue;
        }
        let priority = if is_structured(raw) { 0 } else { 1 };
        candidates.push((priority, order, cleaned));
    }
    candidates.sort_by_key(|(p, _, _)| *p); // stable: keeps reply order within priority
    candidates.truncate(5);
    candidates.sort_by_key(|(_, o, _)| *o);
    let mut out: Vec<String> = candidates.into_iter().map(|(_, _, t)| t).collect();
    if out.is_empty() {
        let flat = single_line(reply, 200);
        if !flat.is_empty() {
            out.push(flat);
        }
    }
    out
}

pub fn extract_links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for token in text.split_whitespace() {
        // Find the scheme inside the token (Markdown `[text](url)` tokens
        // don't start with it), then cut at the first closing delimiter.
        let Some(proto) = token.find("://") else {
            continue;
        };
        let start = token[..proto]
            .rfind(|c: char| !c.is_ascii_alphabetic())
            .map(|i| i + 1)
            .unwrap_or(0);
        let tok = token[start..]
            .split([')', ']', '>', '"', '\'', '*', ',', ';'])
            .next()
            .unwrap_or("")
            .trim_end_matches(['.', ':']);
        if (tok.starts_with("http://") || tok.starts_with("https://"))
            && !out.iter().any(|x| x == tok)
        {
            out.push(tok.to_string());
            if out.len() >= 5 {
                break;
            }
        }
    }
    out
}

const BUILD_HINTS: [&str; 10] = [
    "cargo ",
    "cargo test",
    "cargo build",
    "cargo clippy",
    "cargo fmt",
    "make ",
    "cmake",
    "npm ",
    "pip install",
    "brew install",
];
const ACTION_CMDS: [&str; 14] = [
    "cargo ", "git ", "orconx ", "python3 ", "python ", "curl ", "ollama ", "brew ", "npm ",
    "node ", "bun ", "chmod ", "mkdir", "cp ",
];

fn classify_line(cleaned: &str) -> Option<bool> {
    // Some(true)=build, Some(false)=action, None=neither.
    // Deliberately strict: the line must START with the command (after an
    // optional `$`), so prose merely mentioning `cargo test` stays in the
    // result bullets instead of duplicating into build entries.
    let t = cleaned
        .trim()
        .strip_prefix('$')
        .unwrap_or(cleaned.trim())
        .trim();
    let lower = t.to_lowercase();
    if BUILD_HINTS.iter().any(|h| lower.starts_with(h)) {
        Some(true)
    } else if ACTION_CMDS.iter().any(|h| t.starts_with(h)) {
        Some(false)
    } else {
        None
    }
}

/// Extract concrete actions + build info from chat text: shell-looking
/// lines and backtick spans that look like commands/paths.
pub fn extract_actions_builds(text: &str) -> (Vec<String>, Vec<String>) {
    let mut actions: Vec<String> = Vec::new();
    let mut builds: Vec<String> = Vec::new();
    let mut push = |is_build: bool, raw: &str| {
        let stripped = raw.trim().strip_prefix('$').unwrap_or(raw.trim()).trim();
        let cleaned = single_line(&stripped.replace("**", ""), 160);
        if cleaned.chars().count() < 4 {
            return;
        }
        let (list, other) = if is_build {
            (&mut builds, &actions)
        } else {
            (&mut actions, &builds)
        };
        if !list.contains(&cleaned) && !other.contains(&cleaned) && list.len() < 5 {
            list.push(cleaned);
        }
    };
    for line in text.lines() {
        if let Some(is_build) = classify_line(&clean_bullet(line)) {
            // Re-clean from the raw line so paths keep their shape.
            let cleaned = single_line(line.trim().trim_start_matches(['-', '*', '•']), 160);
            if classify_line(&cleaned) == Some(is_build) {
                push(is_build, &cleaned);
            }
        }
    }
    // Backtick spans that look like commands or paths.
    let parts: Vec<&str> = text.split('`').collect();
    for (i, span) in parts.iter().enumerate() {
        if i % 2 == 1 {
            let span = span.trim();
            // Exclude bare flag spans like `--test-threads=1` (not actions).
            let first_ok = span
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '~' | '.'));
            let looks_like = first_ok
                && (span.contains(' ')
                    || span.contains('/')
                    || span.ends_with(".rs")
                    || span.ends_with(".toml")
                    || span.ends_with(".md")
                    || span.ends_with(".sh"));
            if looks_like {
                if let Some(is_build) = classify_line(span).or(Some(false)) {
                    push(is_build, span);
                }
            }
        }
    }
    (actions, builds)
}

/// Build a task draft from one chat exchange (deterministic, no extra
/// LLM call): request + ≤5 result bullets + extracted actions/links/builds.
pub fn distill_exchange(user: &str, reply: &str, model: &str, session: &str) -> TaskDraft {
    let request = single_line(
        user.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or(""),
        200,
    );
    let combined = format!("{user}\n{reply}");
    let (actions, builds) = extract_actions_builds(&combined);
    TaskDraft {
        title: derive_title(&request),
        request,
        results: result_bullets(reply),
        actions,
        links: extract_links(&combined),
        builds,
        meta: format!("model {model} · session {session} · source chat"),
    }
}

/// Parse tasks.md into entries.
pub fn parse_tasks(text: &str) -> Vec<TaskEntry> {
    let mut out: Vec<TaskEntry> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("## #") {
            let (idx_s, tail) = rest.split_once(' ').unwrap_or((rest, ""));
            let idx: usize = idx_s.parse().unwrap_or(out.len() + 1);
            let (ts, title) = tail.split_once(" — ").unwrap_or(("", tail));
            out.push(TaskEntry {
                idx,
                ts: ts.to_string(),
                title: title.to_string(),
                request: String::new(),
                results: Vec::new(),
                actions: Vec::new(),
                links: Vec::new(),
                builds: Vec::new(),
                meta: String::new(),
            });
            continue;
        }
        let Some(entry) = out.last_mut() else {
            continue;
        };
        let Some(body) = line.trim().strip_prefix("- ") else {
            continue;
        };
        let Some((key, val)) = body.split_once(": ") else {
            continue;
        };
        match key {
            "request" => entry.request = val.to_string(),
            "result" => entry.results.push(val.to_string()),
            "action" => entry.actions.push(val.to_string()),
            "link" => entry.links.push(val.to_string()),
            "build" => entry.builds.push(val.to_string()),
            "meta" => entry.meta = val.to_string(),
            _ => {}
        }
    }
    out
}

/// Compact terminal rendering of one entry (full=false caps result bullets).
pub fn render_task(e: &TaskEntry, full: bool) -> String {
    let mut out = format!("#{} {} — {}\n", e.idx, e.ts, e.title);
    if !e.request.is_empty() {
        out.push_str(&format!("  request: {}\n", e.request));
    }
    let max_results = if full { e.results.len() } else { 3 };
    for r in e.results.iter().take(max_results) {
        out.push_str(&format!("  - {r}\n"));
    }
    if !full && e.results.len() > max_results {
        out.push_str(&format!("  - …(+{} more)\n", e.results.len() - max_results));
    }
    for a in &e.actions {
        out.push_str(&format!("  action: {a}\n"));
    }
    for l in &e.links {
        out.push_str(&format!("  link: {l}\n"));
    }
    for b in &e.builds {
        out.push_str(&format!("  build: {b}\n"));
    }
    if full && !e.meta.is_empty() {
        out.push_str(&format!("  meta: {}\n", e.meta));
    }
    out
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

        let (exists, facts, sess, task_count, _arch) = bank.status();
        assert!(exists);
        assert_eq!(facts, 3);
        assert_eq!(sess, 1);
        assert_eq!(task_count, 0);
        let _ = std::fs::remove_dir_all(bank.root.parent().unwrap());
    }

    #[test]
    fn distill_exchange_bullets_links_builds() {
        let user = "how long to reach the sun current tech satelite";
        let reply = "Spacecraft take years. Key points:\n\
                     ### Missions\n\
                     1. **Parker Solar Probe:** first close approach after 7 years.\n\
                     2. **Solar Orbiter:** imaging studies over several years.\n\
                     - Realistic missions take **7-10 years** to reach the Sun vicinity.\n\
                     Details at https://example.com/solar-missions for more.\n\
                     To verify locally run `cargo test --manifest-path ~/orcon/Cargo.toml` and check docs/guide.md.";
        let d = distill_exchange(user, reply, "qwen3:8b", "dashboard");
        assert_eq!(d.title, "how long to reach the sun current tech satelite");
        assert!(
            d.results.len() >= 2 && d.results.len() <= 5,
            "{:?}",
            d.results
        );
        assert!(
            d.results.iter().any(|r| r.contains("Parker Solar Probe")),
            "{:?}",
            d.results
        );
        assert!(d.results.iter().all(|r| r.len() <= 161), "{:?}", d.results);
        assert_eq!(
            d.links,
            vec!["https://example.com/solar-missions".to_string()]
        );
        assert!(
            d.builds.iter().any(|b| b.contains("cargo test")),
            "builds: {:?}",
            d.builds
        );
        assert!(d.meta.contains("qwen3:8b") && d.meta.contains("dashboard"));
    }

    #[test]
    fn links_markdown_and_punctuation() {
        let text = "see [docs](https://example.com/a) and https://example.com/b. Plus **https://example.com/c** done";
        assert_eq!(
            extract_links(text),
            vec![
                "https://example.com/a".to_string(),
                "https://example.com/b".to_string(),
                "https://example.com/c".to_string(),
            ]
        );
    }

    #[test]
    fn task_append_parse_recall_round_trip() {
        let bank = temp_bank("tasks");
        let draft = TaskDraft {
            title: "Reach the sun travel times".to_string(),
            request: "how long to reach the sun".to_string(),
            results: vec![
                "Parker Solar Probe first close approach after 7 years".to_string(),
                "Realistic missions take 7-10 years".to_string(),
            ],
            actions: vec!["orconx chat --session dashboard".to_string()],
            links: vec!["https://example.com/sun".to_string()],
            builds: vec!["cargo test --release".to_string()],
            meta: "model qwen3:8b · session dashboard · source chat".to_string(),
        };
        let idx = bank.append_task(&draft).unwrap();
        assert_eq!(idx, 1);
        let idx2 = bank
            .append_task(&TaskDraft {
                title: "Second thing".to_string(),
                request: "another request".to_string(),
                results: vec!["done".to_string()],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(idx2, 2);

        let tasks = bank.tasks();
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].title, "Reach the sun travel times");
        assert_eq!(tasks[0].results.len(), 2);
        assert_eq!(tasks[0].links, vec!["https://example.com/sun".to_string()]);
        assert!(render_task(&tasks[0], true).contains("build: cargo test"));

        // Recall searches task bullets, tagged by task.
        let hits = bank.recall(Some("parker solar"));
        assert!(
            hits.iter().any(|h| h.source.starts_with("task:#1")),
            "{hits:?}"
        );
        let hits2 = bank.recall(Some("example.com/sun"));
        assert!(hits2.iter().any(|h| h.source.starts_with("task:#1")));

        let (_e, _f, _s, task_count, _a) = bank.status();
        assert_eq!(task_count, 2);
        let _ = std::fs::remove_dir_all(bank.root.parent().unwrap());
    }

    #[test]
    fn archive_create_list_restore_round_trip() {
        let bank = temp_bank("archive");
        assert!(bank.create_archive(None).is_err());

        bank.remember("fact one ORCA").unwrap();
        bank.append_task(&TaskDraft {
            title: "Archived task".to_string(),
            request: "please archive me".to_string(),
            results: vec!["done".to_string()],
            ..Default::default()
        })
        .unwrap();
        bank.save_session("s1", &[ChatMsg::user("hello ORCA")])
            .unwrap();

        let dest = bank.create_archive(Some("v1 snapshot!")).unwrap();
        let id = dest.file_name().unwrap().to_string_lossy().to_string();
        assert!(id.ends_with("-v1-snapshot"), "{id}");
        assert!(dest.join("manifest.json").exists());
        assert!(dest.join("tasks.md").exists());
        assert!(dest.join("sessions/s1.json").exists());

        let archives = bank.list_archives();
        assert_eq!(archives.len(), 1);
        assert_eq!(archives[0].label.as_deref(), Some("v1-snapshot"));

        bank.remember("fact two SHOULD-VANISH").unwrap();
        bank.append_task(&TaskDraft {
            title: "Later task".to_string(),
            ..Default::default()
        })
        .unwrap();
        let restored = bank.restore_archive(&id).unwrap();
        assert!(restored >= 2);
        assert_eq!(bank.facts().len(), 1);
        assert!(bank.facts()[0].contains("fact one ORCA"));
        assert_eq!(bank.tasks().len(), 1);
        assert!(bank.list_archives().len() >= 2, "safety archive expected");

        let alt = bank.root.parent().unwrap().join("alt-bank");
        bank.restore_archive_to(&id, &alt).unwrap();
        assert!(alt.join("tasks.md").exists());
        assert!(alt.join("sessions/s1.json").exists());
        assert!(bank.restore_archive_to("nope-123", &alt).is_err());

        let _ = std::fs::remove_dir_all(bank.root.parent().unwrap());
    }
}
