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
        // Matches both `orconx` (current) and legacy `orcon` binary paths.
        Some(("This rig", "OrConX".to_string()))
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

/// Human guidance for one process: what it is, how to end it safely, and
/// the launchd label that controls it (when OrConX can stop/start it directly).
#[derive(Debug, Clone, Serialize)]
pub struct ProcGuide {
    pub what: String,
    pub stop: Vec<String>,
    pub agent_label: Option<String>,
}

pub fn guide_for(category: &str, label: &str, detail: &str) -> ProcGuide {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    match label {
        "Ollama llama-server" => ProcGuide {
            what: "Ollama's model-runner process for a currently loaded model. It exists only while a model is loaded in RAM.".into(),
            stop: s(&[
                "Unload the model — X-Ray Loaded list Unload button, dashboard Unload, or: orconx unload -m <model>",
                "Don't kill -9 it: the parent Ollama server owns and manages it",
            ]),
            agent_label: None,
        },
        "Ollama" => ProcGuide {
            what: "The Ollama server itself (listens on :11434 by default). It loads/unloads models on request and stays up between chats.".into(),
            stop: s(&[
                "Unload its models first (Unload button / orconx unload)",
                "Then quit the Ollama app, or Ctrl-C the terminal running `ollama serve`",
            ]),
            agent_label: None,
        },
        "Hermes" => ProcGuide {
            what: "Hermes agent gateway, kept alive by launchd (ai.hermes.gateway). A separate agent runtime from OrConX/OpenCode.".into(),
            stop: s(&[
                "Stop agent button below / in the Launch agents list (runs launchctl unload)",
                "Terminal: orconx agent stop ai.hermes.gateway",
                "Restart it: orconx agent start ai.hermes.gateway",
            ]),
            agent_label: Some("ai.hermes.gateway".to_string()),
        },
        "OpenClaw" => ProcGuide {
            what: "OpenClaw agent gateway, kept alive by launchd (ai.openclaw.gateway), listening on its gateway ports (18789/18791…).".into(),
            stop: s(&[
                "Stop agent button below / in the Launch agents list",
                "Terminal: orconx agent stop ai.openclaw.gateway",
                "Restart it: orconx agent start ai.openclaw.gateway",
            ]),
            agent_label: Some("ai.openclaw.gateway".to_string()),
        },
        "MCPrs daemon" => ProcGuide {
            what: "MCPrs bot daemon (demo mode), kept alive by launchd (com.grokconnectbot.demo).".into(),
            stop: s(&[
                "Stop agent button below / in the Launch agents list",
                "Terminal: orconx agent stop com.grokconnectbot.demo",
            ]),
            agent_label: Some("com.grokconnectbot.demo".to_string()),
        },
        "OpenCode" => ProcGuide {
            what: "OpenCode desktop app process — the harness running this session. Many rows are its helpers/renderers.".into(),
            stop: s(&[
                "Don't terminate it from X-Ray: that ends your OpenCode session",
                "Quit OpenCode normally (Cmd-Q) when you're done with it",
            ]),
            agent_label: None,
        },
        "OrConX" => ProcGuide {
            what: "This OrConX serve process — the dashboard you're looking at.".into(),
            stop: s(&[
                "Ctrl-C in the terminal running `orconx serve`, or kill its PID",
                "The dashboard goes away; your rig, models, and memory bank are unaffected",
            ]),
            agent_label: None,
        },
        "DotDNA" => ProcGuide {
            what: "DotDNA server process (its own auditable agent-fence daemon, usually :8787).".into(),
            stop: s(&["Ctrl-C the terminal running `dotdna serve`"]),
            agent_label: None,
        },
        "C0fi" => ProcGuide {
            what: "C0fi local engine (c0fi_server.py, usually :8790) paired with the C0fi single-file app.".into(),
            stop: s(&[
                "Ctrl-C the ./start.sh terminal, or: pkill -f c0fi_server.py",
            ]),
            agent_label: None,
        },
        _ if label.starts_with("server.js") => {
            let agent = if label.contains("training-platform") {
                Some("com.trainingplatform.server".to_string())
            } else {
                None
            };
            ProcGuide {
                what: format!("Local Node/bun server process{}. Detail: {detail}", if label.contains("training-platform") { " (training-platform, HTTPS :8443, launchd-managed)" } else { "" }),
                stop: if agent.is_some() {
                    s(&[
                        "Stop agent button below / in the Launch agents list",
                        "Terminal: orconx agent stop com.trainingplatform.server",
                    ])
                } else {
                    s(&["Ctrl-C its terminal, or kill by port: lsof -ti :<port> | xargs kill"])
                },
                agent_label: agent,
            }
        }
        _ if label.starts_with("Magnitude") => ProcGuide {
            what: "Magnitude inference app/service processes. Magnitude manages its own models separately from Ollama; OrConX only observes them.".into(),
            stop: s(&[
                "Quit the Magnitude app, or unload the model inside Magnitude",
                "OrConX has no unload control for Magnitude (different runtime)",
            ]),
            agent_label: None,
        },
        _ if category == "LLM runtime" => ProcGuide {
            what: "A local LLM runtime process. It serves whichever model is currently loaded.".into(),
            stop: s(&[
                "Unload the model (Loaded list above / orconx unload) where supported",
                "Otherwise quit the owning app (its UI/terminal owns the lifecycle)",
            ]),
            agent_label: None,
        },
        _ if category == "Agent runtime" => ProcGuide {
            what: "A background agent runtime/gateway process.".into(),
            stop: s(&["Find its launch agent in the list below and use Stop, or quit the owning app"]),
            agent_label: None,
        },
        _ => ProcGuide {
            what: format!("{label} process (category: {category})."),
            stop: s(&["End it from the owning app normally (quit its window, or Ctrl-C its serve/run terminal)"]),
            agent_label: None,
        },
    }
}

/// What a known launch agent is (for X-Ray agent rows + info panel).
pub fn agent_guide(label: &str) -> String {
    match label {
        "ai.hermes.gateway" => "Hermes agent gateway service",
        "ai.openclaw.gateway" => "OpenClaw agent gateway service",
        "com.grokconnectbot.demo" => "MCPrs bot daemon (demo mode)",
        "com.trainingplatform.server" => "training-platform HTTPS server (:8443)",
        "com.trainingplatform.certrenew" => "training-platform certificate renewal job",
        "ai.c0fi.heartbeat" => "Legacy ~/tools scheduler tick (every 6h)",
        "ai.c0fi.level-probe" => "Legacy level.py capability probe (scheduled)",
        "ai.c0fi.gap-research" => "Legacy level.py daily/gap-research job",
        "ai.c0fi.lint-gate" => "Legacy scheduler watch job",
        "ai.c0fi.cache-prune" => "Legacy weekly webkit-cache prune",
        "ai.c0fi.keepalive-watch" => "Legacy keepalive watcher (every 15m)",
        "ai.c0fi.weekly-review" => "Legacy weekly review delegate job",
        "ai.c0fi.memory-guard" => {
            "RETIRED RAM guard: auto-killed competing Ollama models to protect retired Magnitude; unloaded 2026-12-13 (plist kept)"
        }
        _ if label.starts_with("ai.c0fi.") => "Legacy ~/tools scheduled job",
        _ if label.contains("orconx") => "OrConX service",
        _ => "User launch agent",
    }
    .to_string()
}

/// Start/stop a user launch agent directly (launchctl load/unload of its
/// plist). The label must be one X-Ray actually found — no arbitrary
/// commands ever reach launchctl.
pub fn agent_action(label: &str, action: &str) -> Result<String, String> {
    if !matches!(action, "stop" | "start") {
        return Err(format!("unknown agent action '{action}' (stop|start)"));
    }
    let known = collect_agents();
    if !known.iter().any(|a| a.label == label) {
        let names: Vec<&str> = known.iter().map(|a| a.label.as_str()).collect();
        return Err(format!(
            "unknown agent '{label}' (known: {})",
            names.join(", ")
        ));
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    let plist = std::path::Path::new(&home)
        .join("Library/LaunchAgents")
        .join(format!("{label}.plist"));
    if !plist.exists() {
        return Err(format!("plist not found: {}", plist.display()));
    }
    let verb = if action == "stop" { "unload" } else { "load" };
    let out = std::process::Command::new("launchctl")
        .arg(verb)
        .arg(&plist)
        .output()
        .map_err(|e| format!("run launchctl {verb}: {e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .trim()
    .to_string();
    if !out.status.success() {
        return Err(format!("launchctl {verb} {label} failed: {text}"));
    }
    let done = if action == "stop" {
        "stopped"
    } else {
        "started"
    };
    Ok(if text.is_empty() {
        format!("{done} {label}")
    } else {
        format!("{done} {label}: {text}")
    })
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
    pub guide: ProcGuide,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentInfo {
    pub label: String,
    /// "running" | "loaded" | "not loaded"
    pub state: String,
    pub pid: Option<u32>,
    pub last_exit: Option<i32>,
    pub guide: String,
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
        || label.contains("orconx")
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
        let guide = guide_for(category, &label, &detail);
        out.push(ProcInfo {
            pid,
            label,
            category: category.to_string(),
            rss_gb,
            cpu_pct: cpu,
            started: started_map.get(&pid).cloned().unwrap_or_default(),
            ports: ports_map.get(&pid).cloned().unwrap_or_default(),
            detail,
            guide,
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
        .map(|label| {
            let guide = agent_guide(&label);
            match loaded.get(&label) {
                Some((pid, status)) => AgentInfo {
                    label,
                    state: if pid.is_some() {
                        "running".to_string()
                    } else {
                        "loaded".to_string()
                    },
                    pid: *pid,
                    last_exit: Some(*status),
                    guide,
                },
                None => AgentInfo {
                    label,
                    state: "not loaded".to_string(),
                    pid: None,
                    last_exit: None,
                    guide,
                },
            }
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
        "OrConX X-Ray — behind the curtain ({})\n",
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
                "  \u{1b}[32m●\u{1b}[0m {:<28} {:>5.2}GB {:>5.1}%cpu pid{} {}{ports}{started}\n",
                p.label,
                p.rss_gb,
                p.cpu_pct,
                p.pid,
                bar(p.rss_gb, max_rss, 14)
            ));
        }
    }
    if !snap.processes.is_empty() {
        out.push_str("\nⓘ Dashboard X-Ray: click ⓘ on any item for what it is, safe stop steps, and direct Stop/Unload actions.\n");
    }
    if !snap.loaded_models.is_empty() {
        out.push_str("\nLoaded LLM models:\n");
        for m in &snap.loaded_models {
            let size = m
                .size_gb
                .map(|s| format!("{s:.1}GB"))
                .unwrap_or_else(|| "?GB".to_string());
            out.push_str(&format!(
                "  \u{1b}[32m●\u{1b}[0m {} ({}) {}\n",
                m.name, m.endpoint, size
            ));
        }
    }
    if !snap.endpoints.is_empty() {
        out.push_str("\nEndpoints:\n");
        for e in &snap.endpoints {
            out.push_str(&format!(
                "  {} {:<12} {} — {}\n",
                if e.ok {
                    "\u{1b}[32m●\u{1b}[0m"
                } else {
                    "\u{1b}[90m○\u{1b}[0m"
                },
                e.name,
                e.base_url,
                e.detail
            ));
        }
    }
    if !snap.agents.is_empty() {
        out.push_str("\nLaunch agents (user):\n");
        for a in &snap.agents {
            let mark = if a.state == "running" {
                "\u{1b}[32m●\u{1b}[0m"
            } else {
                "\u{1b}[90m○\u{1b}[0m"
            };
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

/// One-line summary bullets for a snapshot (used by reports + saved tasks).
pub fn report_bullets(snap: &XraySnapshot) -> Vec<String> {
    let mut out = Vec::new();
    let up = snap.endpoints.iter().filter(|e| e.ok).count();
    out.push(format!(
        "endpoints: {up} of {} up ({})",
        snap.endpoints.len(),
        snap.endpoints
            .iter()
            .map(|e| e.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    ));
    if snap.loaded_models.is_empty() {
        out.push("loaded models: none (Ollama loads on demand)".to_string());
    } else {
        out.push(format!(
            "loaded models: {}",
            snap.loaded_models
                .iter()
                .map(|m| m.name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    match &snap.ram {
        Some(r) => {
            let pct = if r.total_gb > 0.0 {
                r.resident_gb / r.total_gb * 100.0
            } else {
                0.0
            };
            out.push(format!(
                "RAM: {:.1}GB resident of {:.1}GB ({pct:.0}%), ≈{:.1}GB available, swap {:.2}GB",
                r.resident_gb, r.total_gb, r.available_gb, r.swap_used_gb
            ));
        }
        None => out.push("RAM: probe unavailable on this platform".to_string()),
    }
    if let Some(top) = snap.processes.first() {
        out.push(format!(
            "largest resident: {} {:.1}GB (pid {})",
            top.label, top.rss_gb, top.pid
        ));
    }
    let running = snap.agents.iter().filter(|a| a.state == "running").count();
    out.push(format!(
        "launch agents: {running} running of {}",
        snap.agents.len()
    ));
    out
}

/// Full deterministic Markdown report from a snapshot (no LLM involved) —
/// "xray" here always means this computer rig, never a medical image.
pub fn render_report(
    snap: &XraySnapshot,
    bank_counts: (usize, usize, usize), // facts, sessions, tasks
) -> String {
    let mut out = format!("# OrConX X-Ray Report — {}\n\n", snap.generated_at);
    out.push_str(
        "Generated deterministically from the live rig snapshot — no LLM involved.\n\n## Summary\n\n",
    );
    for b in report_bullets(snap) {
        out.push_str(&format!("- {b}\n"));
    }
    out.push_str(&format!(
        "- memory bank: {} fact(s), {} session(s), {} task(s)\n",
        bank_counts.0, bank_counts.1, bank_counts.2
    ));
    out.push_str("\n## Endpoints\n\n");
    if snap.endpoints.is_empty() {
        out.push_str("- (none configured)\n");
    }
    for e in &snap.endpoints {
        out.push_str(&format!(
            "- {} {} ({} ) {} — {}\n",
            if e.ok { "●" } else { "○" },
            e.name,
            e.kind,
            e.base_url,
            e.detail
        ));
    }
    out.push_str("\n## Loaded LLM models\n\n");
    if snap.loaded_models.is_empty() {
        out.push_str("- (none loaded — Ollama loads on demand and unloads after ~5 min idle)\n");
    }
    for m in &snap.loaded_models {
        let size = m
            .size_gb
            .map(|s| format!(" — {s:.1}GB"))
            .unwrap_or_default();
        out.push_str(&format!("- ● {} ({}){size}\n", m.name, m.endpoint));
    }
    out.push_str("\n## Processes\n");
    let max_rss = snap
        .processes
        .iter()
        .map(|p| p.rss_gb)
        .fold(0.0f64, f64::max);
    let _ = max_rss;
    for cat in CATEGORIES {
        let procs: Vec<&ProcInfo> = snap
            .processes
            .iter()
            .filter(|p| p.category == cat)
            .collect();
        if procs.is_empty() {
            continue;
        }
        out.push_str(&format!("\n### {cat}\n\n"));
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
                "- ● {} — pid {}, {:.2}GB RSS, {:.1}%cpu{ports}{started}\n",
                p.label, p.pid, p.rss_gb, p.cpu_pct
            ));
            out.push_str(&format!("  - what: {}\n", p.guide.what));
            for s in &p.guide.stop {
                out.push_str(&format!("  - stop: {s}\n"));
            }
        }
    }
    out.push_str("\n## Launch agents\n\n");
    if snap.agents.is_empty() {
        out.push_str("- (none found)\n");
    }
    for a in &snap.agents {
        let mark = if a.state == "running" { "●" } else { "○" };
        let extra = match (a.pid, a.last_exit) {
            (Some(pid), _) => format!(" pid {pid}"),
            (None, Some(code)) => format!(" last exit {code}"),
            _ => String::new(),
        };
        out.push_str(&format!(
            "- {mark} {} — {}{extra} — {}\n",
            a.label, a.state, a.guide
        ));
    }
    out.push_str("\n## Cron\n\n");
    if snap.cron.is_empty() {
        out.push_str("- (no user crontab entries)\n");
    }
    for line in &snap.cron {
        out.push_str(&format!("- `{line}`\n"));
    }
    out
}

/// Compact snapshot context injected into chat so the model answers about
/// THIS rig (its xray) instead of guessing — e.g. medical images.
pub fn chat_context(snap: &XraySnapshot) -> String {
    let eps: Vec<String> = snap
        .endpoints
        .iter()
        .map(|e| {
            format!(
                "{} ({}) {} — {}",
                e.name,
                e.kind,
                e.base_url,
                if e.ok { "up" } else { "DOWN" }
            )
        })
        .collect();
    let loaded: Vec<String> = snap
        .loaded_models
        .iter()
        .map(|m| match m.size_gb {
            Some(s) => format!("{} ({}, {s:.1}GB)", m.name, m.endpoint),
            None => format!("{} ({})", m.name, m.endpoint),
        })
        .collect();
    let ram = match &snap.ram {
        Some(r) => format!(
            "{:.1}GB resident of {:.1}GB, ≈{:.1}GB available, swap {:.2}GB",
            r.resident_gb, r.total_gb, r.available_gb, r.swap_used_gb
        ),
        None => "unavailable on this platform".to_string(),
    };
    let top: Vec<String> = snap
        .processes
        .iter()
        .take(6)
        .map(|p| format!("{} {:.1}GB", p.label, p.rss_gb))
        .collect();
    let running: Vec<String> = snap
        .agents
        .iter()
        .filter(|a| a.state == "running")
        .map(|a| a.label.clone())
        .collect();
    format!(
        "OrConX X-Ray snapshot of THIS computer (generated {}; \"xray\" here means this system snapshot, not a medical X-ray): \
         endpoints: {}; loaded models: {}; RAM: {}; top processes: {}; running agents: {}. \
         Use this context when the user asks about xray, reports, what's running, or stopping things on this machine.",
        snap.generated_at,
        if eps.is_empty() { "none configured".to_string() } else { eps.join("; ") },
        if loaded.is_empty() { "none loaded".to_string() } else { loaded.join(", ") },
        ram,
        if top.is_empty() { "none".to_string() } else { top.join(", ") },
        if running.is_empty() { "none".to_string() } else { running.join(", ") },
    )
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
                    guide: guide_for("LLM runtime", "Ollama llama-server", "llama-server"),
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
                    guide: guide_for("Agent runtime", "Hermes", "hermes"),
                },
            ],
            agents: vec![
                AgentInfo {
                    label: "ai.hermes.gateway".to_string(),
                    state: "running".to_string(),
                    pid: Some(872),
                    last_exit: Some(0),
                    guide: agent_guide("ai.hermes.gateway"),
                },
                AgentInfo {
                    label: "ai.c0fi.memory-guard".to_string(),
                    state: "not loaded".to_string(),
                    pid: None,
                    last_exit: None,
                    guide: agent_guide("ai.c0fi.memory-guard"),
                },
            ],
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
        assert!(
            out.contains("click ⓘ"),
            "terminal render should point at dashboard info"
        );
        // Active items carry the green ANSI dot; inactive ones the grey hollow dot.
        assert!(out.contains("\u{1b}[32m●"), "expected green active dot");
        assert!(out.contains("\u{1b}[90m○"), "expected grey inactive dot");
    }

    #[test]
    fn guides_cover_stop_paths() {
        let hermes = guide_for("Agent runtime", "Hermes", "hermes");
        assert_eq!(hermes.agent_label.as_deref(), Some("ai.hermes.gateway"));
        assert!(hermes.stop.iter().any(|s| s.contains("orconx agent stop")));
        let llama = guide_for("LLM runtime", "Ollama llama-server", "llama-server");
        assert!(llama.what.contains("model-runner"));
        assert!(llama.stop.iter().any(|s| s.contains("orconx unload")));
        assert_eq!(llama.agent_label, None);
        let oc = guide_for("This app", "OpenCode", "opencode");
        assert!(oc.stop.iter().any(|s| s.contains("Don't terminate")));
        let train = guide_for(
            "Local servers",
            "server.js (training-platform)",
            "bun server.js",
        );
        assert_eq!(
            train.agent_label.as_deref(),
            Some("com.trainingplatform.server")
        );
        assert!(agent_guide("ai.c0fi.memory-guard").contains("RETIRED"));
        // Unknown labels are refused before any launchctl call.
        assert!(agent_action("com.example.definitely-not-real", "stop").is_err());
        assert!(agent_action("ai.hermes.gateway", "explode").is_err());
    }

    #[test]
    fn report_and_chat_context_are_rig_grounded() {
        let snap = XraySnapshot {
            generated_at: "2026-12-13T16:00:00Z".to_string(),
            ram: Some(RamView {
                total_gb: 36.0,
                resident_gb: 18.5,
                free_gb: 17.5,
                available_gb: 16.0,
                swap_used_gb: 1.8,
            }),
            processes: vec![ProcInfo {
                pid: 42,
                label: "Ollama llama-server".to_string(),
                category: "LLM runtime".to_string(),
                rss_gb: 9.5,
                cpu_pct: 0.4,
                started: "Sun Dec 13 09:00:00 2026".to_string(),
                ports: vec![11434],
                detail: "llama-server".to_string(),
                guide: guide_for("LLM runtime", "Ollama llama-server", "llama-server"),
            }],
            agents: vec![AgentInfo {
                label: "ai.hermes.gateway".to_string(),
                state: "running".to_string(),
                pid: Some(872),
                last_exit: Some(0),
                guide: agent_guide("ai.hermes.gateway"),
            }],
            cron: vec!["0 8 * * * python3 level.py daily".to_string()],
            endpoints: vec![crate::rig::EndpointHealth {
                name: "ollama".to_string(),
                kind: "ollama".to_string(),
                base_url: "http://127.0.0.1:11434".to_string(),
                ok: true,
                detail: "ollama 0.40.21".to_string(),
            }],
            loaded_models: vec![LoadedModel {
                name: "qwen3:8b".to_string(),
                endpoint: "ollama".to_string(),
                size_gb: Some(8.8),
            }],
        };
        let report = render_report(&snap, (0, 2, 3));
        assert!(report.starts_with("# OrConX X-Ray Report"), "{report}");
        assert!(report.contains("Ollama llama-server"));
        assert!(report.contains("orconx unload"));
        assert!(report.contains("memory bank: 0 fact(s), 2 session(s), 3 task(s)"));
        assert!(report.contains("ai.hermes.gateway"));
        assert!(report.contains("level.py daily"));
        assert!(
            !report.to_lowercase().contains("patient"),
            "report must stay rig-flavored: {report}"
        );

        let ctx = chat_context(&snap);
        assert!(ctx.contains("not a medical X-ray"), "{ctx}");
        assert!(ctx.contains("qwen3:8b"));
        assert!(ctx.contains("ollama"));
        assert!(ctx.contains("ai.hermes.gateway"));
        let bullets = report_bullets(&snap);
        assert!(bullets.iter().any(|b| b.contains("qwen3:8b")));
        assert!(bullets.iter().any(|b| b.contains("1 of 1 up")));
    }
}
