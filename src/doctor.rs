//! `orconx doctor`: rig health (endpoints, models, port) plus an audit of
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
            "jobs.json is empty (0 bytes) — legacy level.py crashes on this; OrConX does not read it",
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
                "authorize.json present ({} bytes; OrConX never reads grant contents)",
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

/// RAM snapshot for "will this model fit?" questions. `available_gb` is
/// what a new model could actually take: free + reclaimable pages
/// (macOS: free+inactive+speculative+purgeable; Linux: MemAvailable).
/// `free_gb` keeps the legacy tool's definition (total − resident).
#[derive(Debug, Clone)]
pub struct RamInfo {
    pub total_gb: f64,
    pub resident_gb: f64,
    pub free_gb: f64,
    pub available_gb: f64,
    pub swap_used_gb: f64,
}

const GB: f64 = 1_073_741_824.0;
/// Safety margin kept aside in fit verdicts (system + apps need breathing room).
pub use crate::config::FIT_SAFETY_GB;

pub fn parse_vm_stat(text: &str) -> Option<(f64, std::collections::BTreeMap<String, u64>)> {
    let mut page_size: f64 = 4096.0;
    let mut stats = std::collections::BTreeMap::new();
    for line in text.lines() {
        let lower = line.to_lowercase();
        if lower.contains("page size of") {
            if let Some(rest) = lower.split("page size of").nth(1) {
                if let Some(n) = rest.split_whitespace().next() {
                    page_size = n
                        .trim_end_matches(|c: char| !c.is_ascii_digit())
                        .parse()
                        .ok()?;
                }
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k
                .trim()
                .to_lowercase()
                .replace("pages ", "")
                .replace(" down", "");
            let val = v.trim().trim_end_matches('.').replace(' ', "");
            if let Ok(n) = val.parse::<u64>() {
                stats.insert(key, (n as f64 * page_size) as u64);
            }
        }
    }
    if stats.is_empty() {
        None
    } else {
        Some((page_size, stats))
    }
}

pub fn ram_from_vm_stat(
    total_bytes: u64,
    stats: &std::collections::BTreeMap<String, u64>,
    swap_used_bytes: u64,
) -> RamInfo {
    let get = |k: &str| *stats.get(k).unwrap_or(&0) as f64 / GB;
    let resident = get("active") + get("wired");
    let total = total_bytes as f64 / GB;
    let available = get("free") + get("inactive") + get("speculative") + get("purgeable");
    RamInfo {
        total_gb: total,
        resident_gb: resident,
        free_gb: (total - resident).max(0.0),
        available_gb: available,
        swap_used_gb: swap_used_bytes as f64 / GB,
    }
}

/// Linux `/proc/meminfo` parser (dead code on macOS builds; used on Linux).
#[allow(dead_code)]
pub fn parse_meminfo(text: &str) -> Option<RamInfo> {
    let get = |key: &str| -> Option<f64> {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix(key) {
                let kb: f64 = rest.split_whitespace().next()?.parse().ok()?;
                return Some(kb * 1024.0 / GB);
            }
        }
        None
    };
    let total = get("MemTotal:")?;
    let free = get("MemFree:")?;
    let available = get("MemAvailable:")?;
    let swap_used = get("SwapTotal:").unwrap_or(0.0) - get("SwapFree:").unwrap_or(0.0);
    Some(RamInfo {
        total_gb: total,
        resident_gb: (total - available).max(0.0),
        free_gb: free,
        available_gb: available,
        swap_used_gb: swap_used.max(0.0),
    })
}

fn run_capture(cmd: &[&str]) -> Option<String> {
    let out = std::process::Command::new(cmd[0])
        .args(&cmd[1..])
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        None
    }
}

fn parse_swapusage(text: &str) -> f64 {
    // macOS: "total = 2048.00M  used = 834.50M  free = ..."
    let tokens: Vec<&str> = text.split_whitespace().collect();
    for (i, t) in tokens.iter().enumerate() {
        if *t == "used" {
            if let Some(v) = tokens.get(i + 2) {
                let num: f64 = v.trim_end_matches(['M', 'G']).parse().unwrap_or(0.0);
                return if v.ends_with('G') { num } else { num / 1024.0 };
            }
        }
    }
    0.0
}

pub fn probe_ram() -> Option<RamInfo> {
    #[cfg(target_os = "macos")]
    {
        let total: u64 = run_capture(&["sysctl", "-n", "hw.memsize"])?
            .trim()
            .parse()
            .ok()?;
        let vm = run_capture(&["vm_stat"])?;
        let (_page, stats) = parse_vm_stat(&vm)?;
        let swap_gb = run_capture(&["sysctl", "-n", "vm.swapusage"])
            .map(|s| parse_swapusage(&s))
            .unwrap_or(0.0);
        return Some(ram_from_vm_stat(total, &stats, (swap_gb * GB) as u64));
    }
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        return parse_meminfo(&text);
    }
    #[allow(unreachable_code)]
    None
}

/// "Will a model of `target_gb` fit?" — Pass only with the safety margin
/// to spare; Warn if it fits only by leaning on reclaimable pages/swap.
pub fn fit_status(available_gb: f64, target_gb: f64) -> Status {
    if available_gb - FIT_SAFETY_GB >= target_gb {
        Status::Pass
    } else if available_gb >= target_gb {
        Status::Warn
    } else {
        Status::Fail
    }
}

pub fn parse_ps_hogs(text: &str, limit: usize) -> Vec<(String, f64)> {
    let mut procs: Vec<(String, f64)> = Vec::new();
    for line in text.lines().skip(1) {
        let mut tokens = line.split_whitespace();
        let _pid = tokens.next();
        let Some(rss_token) = tokens.next() else {
            continue;
        };
        let Ok(rss_kb) = rss_token.parse::<f64>() else {
            continue;
        };
        let comm_owned = tokens.collect::<Vec<_>>().join(" ");
        let comm = comm_owned.as_str();
        let name = comm.rsplit('/').next().unwrap_or(comm).to_string();
        procs.push((name, rss_kb * 1024.0 / GB));
    }
    procs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    procs.truncate(limit);
    procs
}

pub fn probe_hogs(limit: usize) -> Vec<(String, f64)> {
    match run_capture(&["ps", "-axo", "pid,rss,comm"]) {
        Some(text) => parse_ps_hogs(&text, limit),
        None => Vec::new(),
    }
}

pub fn run_doctor(
    cfg: &Config,
    config_path: Option<&Path>,
    tools_dir: &Path,
    serve_port: u16,
    fit_gb: Option<f64>,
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
            "no config file found — built-in defaults in use; run `orconx init`",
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

    // RAM headroom (warn-only reporting — doctor never kills anything).
    // Thresholds inherited from the retired Magnitude memory guard:
    // available < 4GB or swap > 2GB is tight; < 2GB or swap > 4GB is full.
    match probe_ram() {
        Some(ram) => {
            let loaded_gb: f64 = rig
                .loaded_detailed_all()
                .iter()
                .filter_map(|(_, _, size)| *size)
                .sum::<u64>() as f64
                / GB;
            let status = if ram.available_gb < 2.0 || ram.swap_used_gb > 4.0 {
                Status::Fail
            } else if ram.available_gb < 4.0 || ram.swap_used_gb > 2.0 {
                Status::Warn
            } else {
                Status::Pass
            };
            let loaded_note = if loaded_gb > 0.0 {
                format!(", ollama loaded {loaded_gb:.1}GB")
            } else {
                String::new()
            };
            checks.push(Check::new(
                "rig RAM headroom",
                status,
                format!(
                    "{:.1}GB total, {:.1}GB resident, {:.1}GB free → ≈{:.1}GB available for new models, swap {:.2}GB{loaded_note}",
                    ram.total_gb, ram.resident_gb, ram.free_gb, ram.available_gb, ram.swap_used_gb
                ),
            ));
            if let Some(target) = fit_gb {
                let st = fit_status(ram.available_gb, target);
                let verdict = match st {
                    Status::Pass => "fits with the safety margin to spare",
                    Status::Warn => "fits only by leaning on reclaimable pages — expect swap/slowdowns",
                    Status::Fail => "does NOT fit alongside current residents — unload something first (e.g. `ollama stop <model>`) or raise available RAM",
                };
                checks.push(Check::new(
                    &format!("model fit ({target}GB)"),
                    st,
                    format!(
                        "needs {target:.1}GB; available ≈{:.1}GB (after {:.0}GB safety margin: {:.1}GB loanable) — {verdict}",
                        ram.available_gb,
                        FIT_SAFETY_GB,
                        (ram.available_gb - FIT_SAFETY_GB).max(0.0)
                    ),
                ));
            }
            let hogs = probe_hogs(4);
            if !hogs.is_empty() {
                let detail = hogs
                    .iter()
                    .map(|(name, gb)| format!("{name} {gb:.1}GB"))
                    .collect::<Vec<_>>()
                    .join(", ");
                checks.push(Check::new(
                    "largest resident processes",
                    Status::Pass,
                    format!("top: {detail}"),
                ));
            }
        }
        None => checks.push(Check::new(
            "rig RAM headroom",
            Status::Warn,
            "RAM probe unsupported on this platform (macOS/Linux supported)".to_string(),
        )),
    }

    // Serve-port bind probe (bind then release; proves `orconx serve` can start).
    match std::net::TcpListener::bind(("127.0.0.1", serve_port)) {
        Ok(_) => checks.push(Check::new(
            "serve port free",
            Status::Pass,
            format!("127.0.0.1:{serve_port} can be bound"),
        )),
        Err(e) => checks.push(Check::new(
            "serve port free",
            Status::Warn,
            format!(
                "127.0.0.1:{serve_port} unavailable: {e} (another orconx serve may be running)"
            ),
        )),
    }

    // Portable memory bank (ORCON_HOME/memory): persistent chat sessions + facts.
    let bank = Bank::new();
    let (exists, facts, sessions, tasks, archives) = bank.status();
    if exists && (facts > 0 || sessions > 0 || tasks > 0) {
        checks.push(Check::new(
            "memory bank",
            Status::Pass,
            format!(
                "{} fact(s), {} session(s), {} task(s), {} archive(s) under {} (portable via ORCONX_HOME)",
                facts,
                sessions,
                tasks,
                archives,
                bank.root.display()
            ),
        ));
    } else {
        checks.push(Check::new(
            "memory bank",
            Status::Warn,
            "no memory bank yet — chats persist to the default session automatically \
             (CLI `default`, dashboard/API `dashboard`) from the first exchange; \
             `--ephemeral`/empty session opts out (bank under ~/.orconx/memory)"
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

    #[test]
    fn vm_stat_parse_and_ram_math() {
        // 16KiB pages: free 0.25GB, active 16GB, wired 16GB (resident 32),
        // inactive 8GB, speculative 1GB, purgeable 1GB on a 64GB rig.
        let text = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\n\
                    Pages free: 16384.\nPages active: 1048576.\nPages inactive: 524288.\n\
                    Pages speculative: 65536.\nPages wired down: 1048576.\nPages purgeable: 65536.\n";
        let (page, stats) = parse_vm_stat(text).unwrap();
        assert_eq!(page, 16384.0);
        let total = (64.0 * GB) as u64;
        let ram = ram_from_vm_stat(total, &stats, 0);
        assert!((ram.total_gb - 64.0).abs() < 0.01);
        assert!((ram.resident_gb - 32.0).abs() < 0.01);
        assert!((ram.free_gb - 32.0).abs() < 0.01);
        // available = free + inactive + speculative + purgeable = 0.25+8+1+1
        assert!((ram.available_gb - 10.25).abs() < 0.01);
    }

    #[test]
    fn meminfo_parse() {
        let text = "MemTotal:       16384000 kB\nMemFree:         1024000 kB\n\
                    MemAvailable:    8192000 kB\nSwapTotal:       2097152 kB\nSwapFree:        1048576 kB\n";
        let ram = parse_meminfo(text).unwrap();
        assert!((ram.total_gb - 15.625).abs() < 0.01);
        assert!((ram.available_gb - 7.8125).abs() < 0.01);
        assert!((ram.swap_used_gb - 1.0).abs() < 0.01);
        assert!(parse_meminfo("nothing here").is_none());
    }

    #[test]
    fn fit_verdict_boundaries() {
        // 24GB model: needs available-2 >= 24 to pass cleanly.
        assert_eq!(fit_status(27.0, 24.0), Status::Pass);
        assert_eq!(fit_status(26.0, 24.0), Status::Pass);
        assert_eq!(fit_status(25.0, 24.0), Status::Warn);
        assert_eq!(fit_status(24.0, 24.0), Status::Warn);
        assert_eq!(fit_status(23.9, 24.0), Status::Fail);
    }

    #[test]
    fn ps_hogs_parse() {
        let text = "  PID RSS COMM\n  111 1048576 /Applications/Ollama.app/llama-server\n  222 524288 python3\n  333 2048 zsh\n";
        let hogs = parse_ps_hogs(text, 2);
        assert_eq!(hogs.len(), 2);
        assert_eq!(hogs[0].0, "llama-server");
        assert!((hogs[0].1 - 1.0).abs() < 0.01);
        assert_eq!(hogs[1].0, "python3");
    }

    #[test]
    fn swapusage_parse() {
        assert!(
            (parse_swapusage("total = 2048.00M  used = 834.50M  free = 1213.50M (encrypted)")
                - 834.50 / 1024.0)
                .abs()
                < 0.01
        );
        assert!((parse_swapusage("total = 4.00G  used = 1.50G  free = 2.50G") - 1.5).abs() < 0.01);
    }
}
