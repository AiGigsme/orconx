//! X-Ray snapshot: peek behind the curtain at everything running on this
//! rig — LLM runtimes (Ollama/Magnitude/LM Studio…), agent runtimes
//! (Hermes, OpenClaw), this user's own rig apps and daemons, local
//! servers with their ports, launchd agents, and cron jobs.
//! Read-only: xray observes, it never kills or signals anything.

use crate::config::Config;
use crate::doctor::{probe_ram, RamInfo};
use crate::rig::Rig;
use serde::Serialize;
use std::collections::BTreeMap;

pub const CATEGORIES: [&str; 6] = [
    "LLM runtime",
    "Agent runtime",
    "Rig apps",
    "Local servers",
    "This app",
    "This rig",
];

/// Classify a process by its command path. Returns (category, label).
pub fn categorize(comm: &str) -> Option<(&'static str, String)> {
    let c = comm.to_lowercase();
    let has = |s: &str| c.contains(s);
    if has("llama-server") {
        Some(("LLM runtime", "Ollama llama-server".to_string()))
    } else if has("magnitude") {
        Some(("LLM runtime", "Magnitude".to_string()))
    } else if has("lm studio") || has("lmstudio") {
        Some(("LLM runtime", "LM Studio".to_string()))
    } else if has("kobold") || has("text-generation-webui") || has("vllm") || has("oobabooga") {
        Some(("LLM runtime", "Local LLM server".to_string()))
    } else if has("ollama") {
        Some(("LLM runtime", "Ollama".to_string()))
    } else if has("hermes") {
        Some(("Agent runtime", "Hermes".to_string()))
    } else if has("openclaw") {
        Some(("Agent runtime", "OpenClaw".to_string()))
    } else if has("opencode") {
        Some(("This app", "OpenCode".to_string()))
    } else if has("orcon") {
        Some(("This rig", "OrCon".to_string()))
    } else if has("mcprs") || has("grok-connect") {
        Some(("Rig apps", "MCPrs daemon".to_string()))
    } else if has("dotdna") {
        Some(("Rig apps", "DotDNA".to_string()))
    } else if has("c0fi") {
        Some(("Rig apps", "C0fi".to_string()))
    } else if has("voice_assistant") || has("pythia") {
        Some(("Rig apps", "Pythia".to_string()))
    } else if c.contains("/forge") || c.ends_with("/forge") {
        Some(("Rig apps", "Forge editor".to_string()))
    } else if has("filemap") {
        Some(("Rig apps", "FileMap".to_string()))
    } else if has("server.js") {
        Some(("Local servers", "server.js".to_string()))
    } else {
        None
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcInfo {
    pub pid: u32,
    pub label: String,
    pub category: String,
    pub rss_gb: f64,
    pub cpu_pct: f64,
    pub started: String,
    pub ports: Vec<u16>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentInfo {
    pub label: String,
    /// "running" | "loaded" | "not loaded"
    pub state: String,
    pub pid: Option<u32>,
    pub last_exit: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoadedModel {
    pub name: String,
    pub endpoint: String,
    pub size_gb: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RamView {
    pub total_gb: f64,
    pub resident_gb: f64,
    pub free_gb: f64,
    pub available_gb: f64,
    pub swap_used_gb: f64,
}

impl From<&RamInfo> for RamView {
    fn from(r: &RamInfo) -> Self {
        RamView {
            total_gb: r.total_gb,
            resident_gb: r.resident_gb,
            free_gb: r.free_gb,
            available_gb: r.available_gb,
            swap_used_gb: r.swap_used_gb,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct XraySnapshot {
    pub generated_at: String,
    pub ram: Option<RamView>,
    pub processes: Vec<ProcInfo>,
    pub agents: Vec<AgentInfo>,
    pub cron: Vec<String>,
    pub endpoints: Vec<crate::rig::EndpointHealth>,
    pub loaded_models: Vec<LoadedModel>,
}

fn run_capture(cmd: &[&str]) -> Option<String> {
    let out = std::process::Command::new(cmd[0])
        .args(&cmd[1..])
        .output()
        .ok()?;
    // launchctl/crontab may exit non-zero with useful stdout; accept either.
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if text.is_empty() && !out.status.success() {
        None
    } else {
        Some(text)
    }
}

/// Parse `ps -axo pid,rss,pcpu,comm` output (header line optional).
pub fn parse_ps(text: &str) -> Vec<(u32, f64, f64, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        let (Some(pid_s), Some(rss_s), Some(cpu_s)) = (tokens.next(), tokens.next(), tokens.next())
        else {
            continue;
        };
        let Ok(pid) = pid_s.parse::<u32>() else {
            continue; // header or junk
        };
        let Ok(rss_kb) = rss_s.parse::<f64>() else {
            continue;
        };
        let Ok(cpu) = cpu_s.parse::<f64>() else {
            continue;
        };
        let comm = tokens.collect::<Vec<_>>().join(" ");
        if comm.is_empty() {
            continue;
        }
        out.push((pid, rss_kb * 1024.0 / 1_073_741_824.0, cpu, comm));
    }
    out
}

/// Parse `ps -axo pid,lstart` into pid -> started string.
pub fn parse_lstart(text: &str) -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        let Some(pid_s) = tokens.next() else { continue };
        let Ok(pid) = pid_s.parse::<u32>() else {
            continue;
        };
        let rest: Vec<&str> = tokens.collect();
        if !rest.is_empty() {
            out.insert(pid, rest.join(" "));
        }
    }
    out
}

/// Parse `lsof -nP -iTCP -sTCP:LISTEN` into pid -> listening ports.
pub fn parse_lsof_listen(text: &str) -> BTreeMap<u32, Vec<u16>> {
    let mut out: BTreeMap<u32, Vec<u16>> = BTreeMap::new();
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 9 {
            continue;
        }
        let Ok(pid) = tokens[1].parse::<u32>() else {
            continue;
        };
        // Address is the token before "(LISTEN)".
        let addr = tokens[tokens.len() - 2];
        if let Some((_, port_s)) = addr.rsplit_once(':') {
            if let Ok(port) = port_s.parse::<u16>() {
                let v = out.entry(pid).or_default();
                if !v.contains(&port) {
                    v.push(port);
                }
            }
        }
    }
    for v in out.values_mut() {
        v.sort_unstable();
    }
    out
}

/// Parse `launchctl list` output: "PID STATUS LABEL" per line.
pub fn parse_launchctl(text: &str) -> Vec<(Option<u32>, i32, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() != 3 {
            continue;
        }
        let pid = tokens[0].parse::<u32>().ok();
        let Ok(status) = tokens[1].parse::<i32>() else {
            continue;
        };
        out.push((pid, status, tokens[2].to_string()));
    }
    out
}

fn agent_relevant(label: &str) -> bool {
    label.starts_with("ai.")
        || label.starts_with("com.grokconnectbot")
        || label.starts_with("com.trainingplatform")
        || label.contains("orcon")
}

fn cwd_of(pid: u32) -> Option<String> {
    let text = run_capture(&["lsof", "-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"])?;
    for line in text.lines() {
        if let Some(p) = line.strip_prefix('n') {
            let base = p.rsplit('/').next().unwrap_or(p);
            return Some(base.to_string());
        }
    }
    None
}

/// Parse `ps -axo pid,args` into pid -> full command line. Needed because
/// macOS `comm` is only the executable path (e.g. `/path/to/bun`), so
/// script names like `server.js` only appear in args.
pub fn parse_ps_args(text: &str) -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        let Some(pid_s) = tokens.next() else { continue };
        let Ok(pid) = pid_s.parse::<u32>() else {
            continue;
        };
        let rest: Vec<&str> = tokens.collect();
        if !rest.is_empty() {
            out.insert(pid, rest.join(" "));
        }
    }
    out
}

pub fn collect_processes() -> Vec<ProcInfo> {
    let ps_text = run_capture(&["ps", "-axo", "pid,rss,pcpu,comm"]).unwrap_or_default();
    let args_map = run_capture(&["ps", "-axo", "pid,args"])
        .map(|t| parse_ps_args(&t))
        .unwrap_or_default();
    let started_map = run_capture(&["ps", "-axo", "pid,lstart"])
        .map(|t| parse_lstart(&t))
        .unwrap_or_default();
    let ports_map = run_capture(&["lsof", "-nP", "-iTCP", "-sTCP:LISTEN"])
        .map(|t| parse_lsof_listen(&t))
        .unwrap_or_default();

    let mut out: Vec<ProcInfo> = Vec::new();
    for (pid, rss_gb, cpu, comm) in parse_ps(&ps_text) {
        let args = args_map.get(&pid).cloned().unwrap_or_default();
        let match_text = if args.is_empty() {
            comm.clone()
        } else {
            format!("{comm} {args}")
        };
        let Some((category, mut label)) = categorize(&match_text) else {
            continue;
        };
        let mut detail = if args.is_empty() { comm.clone() } else { args };
        if label == "server.js" {
            if let Some(cwd) = cwd_of(pid) {
                label = format!("server.js ({cwd})");
                detail = format!("{comm} [cwd {cwd}]");
            }
        }
        out.push(ProcInfo {
            pid,
            label,
            category: category.to_string(),
            rss_gb,
            cpu_pct: cpu,
            started: started_map.get(&pid).cloned().unwrap_or_default(),
            ports: ports_map.get(&pid).cloned().unwrap_or_default(),
            detail,
        });
    }
    out.sort_by(|a, b| {
        b.rss_gb
            .partial_cmp(&a.rss_gb)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

pub fn collect_agents() -> Vec<AgentInfo> {
    let mut loaded: BTreeMap<String, (Option<u32>, i32)> = BTreeMap::new();
    if let Some(text) = run_capture(&["launchctl", "list"]) {
        for (pid, status, label) in parse_launchctl(&text) {
            if agent_relevant(&label) {
                loaded.insert(label, (pid, status));
            }
        }
    }
    // Include installed-but-not-loaded agents from LaunchAgents plists.
    let mut labels: Vec<String> = loaded.keys().cloned().collect();
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    let dir = std::path::Path::new(&home).join("Library/LaunchAgents");
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(label) = name.strip_suffix(".plist") {
                if agent_relevant(label) && !labels.iter().any(|l| l == label) {
                    labels.push(label.to_string());
                }
            }
        }
    }
    labels.sort();
    labels.dedup();
    labels
        .into_iter()
        .map(|label| match loaded.get(&label) {
            Some((pid, status)) => AgentInfo {
                label,
                state: if pid.is_some() {
                    "running".to_string()
                } else {
                    "loaded".to_string()
                },
                pid: *pid,
                last_exit: Some(*status),
            },
            None => AgentInfo {
                label,
                state: "not loaded".to_string(),
                pid: None,
                last_exit: None,
            },
        })
        .collect()
}

pub fn collect_cron() -> Vec<String> {
    match run_capture(&["crontab", "-l"]) {
        Some(text) => text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    }
}

pub fn collect_snapshot(cfg: &Config) -> XraySnapshot {
    let rig = Rig { cfg };
    XraySnapshot {
        generated_at: crate::memory::format_ts(crate::memory::now_unix()),
        ram: probe_ram().map(|r| RamView::from(&r)),
        processes: collect_processes(),
        agents: collect_agents(),
        cron: collect_cron(),
        endpoints: rig.health_all(),
        loaded_models: rig
            .loaded_detailed_all()
            .into_iter()
            .map(|(name, endpoint, size)| LoadedModel {
                name,
                endpoint,
                size_gb: size.map(|s| s as f64 / 1_073_741_824.0),
            })
            .collect(),
    }
}

fn bar(value: f64, max: f64, width: usize) -> String {
    if max <= 0.0 || value <= 0.0 {
        return String::new();
    }
    let n = ((value / max) * width as f64).round() as usize;
    "█".repeat(n.max(1).min(width))
}

pub fn render_terminal(snap: &XraySnapshot) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "OrCon X-Ray — behind the curtain ({})\n",
        snap.generated_at
    ));
    if let Some(ram) = &snap.ram {
        let pct = if ram.total_gb > 0.0 {
            ram.resident_gb / ram.total_gb * 100.0
        } else {
            0.0
        };
        out.push_str(&format!(
            "RAM {:.1}GB total | {:.1}GB resident ({pct:.0}%) | ≈{:.1}GB available | swap {:.2}GB {}\n",
            ram.total_gb,
            ram.resident_gb,
            ram.available_gb,
            ram.swap_used_gb,
            bar(ram.resident_gb, ram.total_gb, 24)
        ));
    }
    let max_rss = snap
        .processes
        .iter()
        .map(|p| p.rss_gb)
        .fold(0.0f64, f64::max);
    for cat in CATEGORIES {
        let procs: Vec<&ProcInfo> = snap
            .processes
            .iter()
            .filter(|p| p.category == cat)
            .collect();
        if procs.is_empty() {
            continue;
        }
        out.push_str(&format!("\n{cat}:\n"));
        for p in procs {
            let ports = if p.ports.is_empty() {
                String::new()
            } else {
                format!(
                    " · :{}",
                    p.ports
                        .iter()
                        .map(|x| x.to_string())
                        .collect::<Vec<_>>()
                        .join(", :")
                )
            };
            let started = if p.started.is_empty() {
                String::new()
            } else {
                format!(" · since {}", p.started)
            };
            out.push_str(&format!(
                "  ● {:<28} {:>5.2}GB {:>5.1}%cpu pid{} {}{ports}{started}\n",
                p.label,
                p.rss_gb,
                p.cpu_pct,
                p.pid,
                bar(p.rss_gb, max_rss, 14)
            ));
        }
    }
    if !snap.loaded_models.is_empty() {
        out.push_str("\nLoaded LLM models:\n");
        for m in &snap.loaded_models {
            let size = m
                .size_gb
                .map(|s| format!("{s:.1}GB"))
                .unwrap_or_else(|| "?GB".to_string());
            out.push_str(&format!("  ● {} ({}) {}\n", m.name, m.endpoint, size));
        }
    }
    if !snap.endpoints.is_empty() {
        out.push_str("\nEndpoints:\n");
        for e in &snap.endpoints {
            out.push_str(&format!(
                "  {} {:<12} {} — {}\n",
                if e.ok { "●" } else { "○" },
                e.name,
                e.base_url,
                e.detail
            ));
        }
    }
    if !snap.agents.is_empty() {
        out.push_str("\nLaunch agents (user):\n");
        for a in &snap.agents {
            let mark = if a.state == "running" { "●" } else { "○" };
            let extra = match (a.pid, a.last_exit) {
                (Some(pid), _) => format!(" pid {pid}"),
                (None, Some(code)) => format!(" last exit {code}"),
                _ => String::new(),
            };
            out.push_str(&format!("  {mark} {:<36} {}{extra}\n", a.label, a.state));
        }
    }
    if !snap.cron.is_empty() {
        out.push_str("\nCron:\n");
        for line in &snap.cron {
            out.push_str(&format!("  {line}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categorize_table() {
        assert_eq!(
            categorize("/Applications/Ollama.app/llama-server")
                .unwrap()
                .0,
            "LLM runtime"
        );
        assert_eq!(categorize("magnitude-inference").unwrap().0, "LLM runtime");
        assert_eq!(
            categorize("/Users/x/.hermes/hermes-agent/venv/bin/python").unwrap(),
            ("Agent runtime", "Hermes".to_string())
        );
        assert_eq!(categorize("openclaw-gateway").unwrap().0, "Agent runtime");
        assert_eq!(
            categorize("/Applications/OpenCode.app/Helpers/OpenCode Helper")
                .unwrap()
                .0,
            "This app"
        );
        assert_eq!(categorize("/path/to/orcon").unwrap().0, "This rig");
        assert_eq!(
            categorize("/Users/x/grok-connect-bot/dist/MCPrs.app/mcprs")
                .unwrap()
                .0,
            "Rig apps"
        );
        assert_eq!(categorize("bun server.js").unwrap().0, "Local servers");
        // Real macOS shape: comm is the binary, script name only in args —
        // collect_processes matches on "comm + args" combined.
        assert_eq!(
            categorize("/Users/x/.bun/bin/bun server.js").unwrap().0,
            "Local servers"
        );
        assert_eq!(
            categorize("/opt/homebrew/bin/node /Users/x/app/server.js --port 3000")
                .unwrap()
                .0,
            "Local servers"
        );
        assert_eq!(categorize("/usr/bin/zsh"), None);
        assert_eq!(categorize("Finder"), None);
    }

    #[test]
    fn parse_ps_fixture() {
        let text = "  PID RSS %CPU COMM\n  111 1048576 0.5 /Applications/Ollama.app/llama-server\n  222 524288 12.5 python3 -m hermes_cli.main\n";
        let parsed = parse_ps(text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, 111);
        assert!((parsed[0].1 - 1.0).abs() < 0.01);
        assert!(parsed[1].3.contains("hermes_cli"));
        assert_eq!(categorize(&parsed[1].3).unwrap().0, "Agent runtime");
    }

    #[test]
    fn parse_lsof_listen_fixture() {
        let text = "COMMAND PID USER FD TYPE DEVICE SIZE/OFF NODE NAME\n\
                    ollama 23909 u 4u IPv4 0x0 0t0 TCP 127.0.0.1:11434 (LISTEN)\n\
                    bun 10620 u 4u IPv4 0x0 0t0 TCP *:8443 (LISTEN)\n";
        let map = parse_lsof_listen(text);
        assert_eq!(map.get(&23909).unwrap(), &vec![11434]);
        assert_eq!(map.get(&10620).unwrap(), &vec![8443]);
    }

    #[test]
    fn parse_launchctl_fixture() {
        let text = "-\t0\tai.c0fi.cache-prune\n872\t0\tai.hermes.gateway\n- \t1\tai.c0fi.heartbeat\n-\t2\tai.c0fi.memory-guard\n";
        let parsed = parse_launchctl(text);
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[1].0, Some(872));
        assert_eq!(parsed[3].1, 2);
        assert_eq!(parsed[3].2, "ai.c0fi.memory-guard");
    }

    #[test]
    fn render_groups_categories() {
        let snap = XraySnapshot {
            generated_at: "2026-12-13T15:00:00Z".to_string(),
            ram: Some(RamView {
                total_gb: 36.0,
                resident_gb: 21.6,
                free_gb: 14.4,
                available_gb: 10.4,
                swap_used_gb: 0.81,
            }),
            processes: vec![
                ProcInfo {
                    pid: 1,
                    label: "Ollama llama-server".to_string(),
                    category: "LLM runtime".to_string(),
                    rss_gb: 9.5,
                    cpu_pct: 0.3,
                    started: "Sun Dec 13 09:00:00 2026".to_string(),
                    ports: vec![11434],
                    detail: "llama-server".to_string(),
                },
                ProcInfo {
                    pid: 2,
                    label: "Hermes".to_string(),
                    category: "Agent runtime".to_string(),
                    rss_gb: 0.2,
                    cpu_pct: 0.0,
                    started: String::new(),
                    ports: vec![],
                    detail: "hermes".to_string(),
                },
            ],
            agents: vec![AgentInfo {
                label: "ai.hermes.gateway".to_string(),
                state: "running".to_string(),
                pid: Some(872),
                last_exit: Some(0),
            }],
            cron: vec!["0 8 * * * python3 level.py daily".to_string()],
            endpoints: vec![],
            loaded_models: vec![LoadedModel {
                name: "qwen3:8b".to_string(),
                endpoint: "ollama".to_string(),
                size_gb: Some(8.8),
            }],
        };
        let out = render_terminal(&snap);
        assert!(out.contains("LLM runtime:"));
        assert!(out.contains("llama-server 9.50GB") || out.contains("9.50GB"));
        assert!(out.contains(":11434"));
        assert!(out.contains("Agent runtime:"));
        assert!(out.contains("ai.hermes.gateway"));
        assert!(out.contains("qwen3:8b"));
        assert!(out.contains("level.py daily"));
    }
}
