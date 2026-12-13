//! Tools integration: OrConX as orchestrator over the rig's existing apps
//! (Forge, FileMap, MCPrs, DotDNA, C0fi) and the legacy `~/tools` stack.
//! Philosophy: don't embed their code — discover their binaries, report
//! live status from the X-Ray snapshot, launch them, and pass through to
//! the headless CLIs they already ship (FileMap scan/analyze, MCPrs
//! --check/bot list, webkit.py kb, level.py).

use crate::xray::{collect_processes, ProcInfo};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: &'static str,
    pub label: &'static str,
    pub repo: &'static str,
    pub candidates: Vec<&'static str>,
    pub hint: &'static str,
}

pub fn known_tools() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "forge",
            label: "Forge editor",
            repo: "https://github.com/AiGigsme/forge",
            candidates: vec![
                "~/Documents/Default Project/target/release/forge",
                "~/Documents/Default Project/dist/Forge.app/Contents/MacOS/forge",
                "~/Documents/Default Project/target/debug/forge",
                "~/forge/target/release/forge",
                "~/forge/target/debug/forge",
            ],
            hint: "build in ~/Documents/Default Project (cargo build --release)",
        },
        ToolSpec {
            name: "filemap",
            label: "FileMap",
            repo: "https://github.com/AiGigsme/filemap",
            candidates: vec![
                "~/filemap/target/release/filemap",
                "~/Documents/Default Project/filemap/target/release/filemap",
                "~/filemap/target/debug/filemap",
                "~/Applications/FileMap.app/Contents/MacOS/FileMap",
                "~/Applications/FileMap.app/Contents/MacOS/filemap",
            ],
            hint: "build in ~/filemap (cargo build --release)",
        },
        ToolSpec {
            name: "mcprs",
            label: "MCPrs daemon",
            repo: "https://github.com/AiGigsme/mcprs",
            candidates: vec![
                "~/grok-connect-bot/dist/MCPrs.app/Contents/MacOS/mcprs",
                "~/grok-connect-bot/target/release/mcprs",
            ],
            hint: "build in ~/grok-connect-bot; daemon runs via launchd (com.grokconnectbot.demo)",
        },
        ToolSpec {
            name: "dotdna",
            label: "DotDNA",
            repo: "https://github.com/AiGigsme/dotdna",
            candidates: vec![
                "~/dotdna/target/release/dotdna",
                "~/dotdna/target/debug/dotdna",
            ],
            hint: "build in ~/dotdna (cargo build --release)",
        },
        ToolSpec {
            name: "c0fi",
            label: "C0fi",
            repo: "https://github.com/AiGigsme/c0fi",
            candidates: vec!["~/c0fi/c0fi_server.py", "~/c0fi/start.sh"],
            hint: "run ./start.sh in ~/c0fi (engine on :8790)",
        },
    ]
}

pub fn expand_tilde(path: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    if path == "~" {
        PathBuf::from(home)
    } else if let Some(rest) = path.strip_prefix("~/") {
        PathBuf::from(home).join(rest)
    } else {
        PathBuf::from(path)
    }
}

pub fn expand_tilde_str(path: &str) -> String {
    expand_tilde(path).to_string_lossy().to_string()
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// Find a tool binary: $ORCONX_<NAME>_BIN, then $ORCON_<NAME>_BIN (legacy),
/// then candidate paths, then PATH.
pub fn find_binary(tool: &ToolSpec) -> Option<PathBuf> {
    let upper = tool.name.to_uppercase();
    for var in [format!("ORCONX_{upper}_BIN"), format!("ORCON_{upper}_BIN")] {
        if let Ok(p) = std::env::var(&var) {
            if !p.trim().is_empty() {
                let pb = expand_tilde(&p);
                if pb.exists() {
                    return Some(pb);
                }
            }
        }
    }
    for cand in &tool.candidates {
        let pb = expand_tilde(cand);
        if pb.exists() {
            return Some(pb);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            if dir.is_empty() {
                continue;
            }
            let pb = Path::new(dir).join(tool.name);
            if is_executable(&pb) {
                return Some(pb);
            }
        }
    }
    None
}

pub fn find_tool_binary(name: &str) -> Option<(ToolSpec, PathBuf)> {
    let spec = known_tools().into_iter().find(|t| t.name == name)?;
    let bin = find_binary(&spec)?;
    Some((spec, bin))
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolStatus {
    pub name: String,
    pub label: String,
    /// True when an installed binary was found on this rig (✓ in status UI).
    pub found: bool,
    pub binary: Option<String>,
    /// Upstream GitHub repo — shown when not installed.
    pub repo: String,
    pub hint: String,
    pub running: usize,
    pub ports: Vec<u16>,
}

/// Pure aggregation: running counts/ports per tool label from a process list.
pub fn summarize_processes(specs: &[ToolSpec], processes: &[ProcInfo]) -> Vec<(usize, Vec<u16>)> {
    specs
        .iter()
        .map(|spec| {
            let mut ports: Vec<u16> = Vec::new();
            let mut count = 0usize;
            for p in processes.iter().filter(|p| p.label == spec.label) {
                count += 1;
                for port in &p.ports {
                    if !ports.contains(port) {
                        ports.push(*port);
                    }
                }
            }
            ports.sort_unstable();
            (count, ports)
        })
        .collect()
}

pub fn status_table() -> Vec<ToolStatus> {
    let specs = known_tools();
    let processes = collect_processes();
    let summary = summarize_processes(&specs, &processes);
    specs
        .into_iter()
        .zip(summary)
        .map(|(spec, (running, ports))| {
            let binary = find_binary(&spec);
            ToolStatus {
                name: spec.name.to_string(),
                label: spec.label.to_string(),
                found: binary.is_some(),
                binary: binary.map(|b| b.to_string_lossy().to_string()),
                repo: spec.repo.to_string(),
                hint: spec.hint.to_string(),
                running,
                ports,
            }
        })
        .collect()
}

/// Run a tool binary inheriting stdio (CLI passthrough); returns exit code.
pub fn run_inherit(bin: &Path, args: &[String]) -> i32 {
    match Command::new(bin).args(args).status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            eprintln!("error: run {}: {e}", bin.display());
            1
        }
    }
}

/// Run capturing combined output (API use), capped at 256 KiB.
pub fn run_capture(bin: &Path, args: &[String]) -> Result<(i32, String, bool), String> {
    let out = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("run {}: {e}", bin.display()))?;
    let mut text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let truncated = text.len() > 256 * 1024;
    if truncated {
        text.truncate(256 * 1024);
        text.push_str("\n…(truncated)");
    }
    Ok((out.status.code().unwrap_or(1), text, truncated))
}

/// Launch a GUI tool detached; returns its PID.
pub fn launch_detached(bin: &Path, args: &[String]) -> Result<u32, String> {
    let child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("launch {}: {e}", bin.display()))?;
    Ok(child.id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_covers_rig_apps() {
        let names: Vec<&str> = known_tools().iter().map(|t| t.name).collect();
        for want in ["forge", "filemap", "mcprs", "dotdna", "c0fi"] {
            assert!(names.contains(&want), "missing {want} in {names:?}");
        }
        // Every tool links its upstream repo (shown when not installed).
        for spec in known_tools() {
            assert!(
                spec.repo.starts_with("https://github.com/AiGigsme/"),
                "{} repo={}",
                spec.name,
                spec.repo
            );
            assert!(
                spec.repo.ends_with(spec.name),
                "{} repo={}",
                spec.name,
                spec.repo
            );
        }
    }

    #[test]
    fn tilde_expansion() {
        let home = std::env::var("HOME").unwrap_or_default();
        assert_eq!(expand_tilde("~"), PathBuf::from(&home));
        assert_eq!(
            expand_tilde("~/Downloads"),
            PathBuf::from(&home).join("Downloads")
        );
        assert_eq!(expand_tilde("/abs/path"), PathBuf::from("/abs/path"));
        assert_eq!(expand_tilde("relative"), PathBuf::from("relative"));
    }

    #[test]
    fn find_binary_env_override_wins() {
        // Bogus spec whose only candidate cannot exist; env override must win.
        let dir = std::env::temp_dir().join(format!("orconx-tooltest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("fake-forge-bin");
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::env::set_var("ORCONX_FORGE_BIN", exe.to_string_lossy().to_string());
        let spec = known_tools()
            .into_iter()
            .find(|t| t.name == "forge")
            .unwrap();
        assert_eq!(find_binary(&spec), Some(exe.clone()));
        std::env::remove_var("ORCONX_FORGE_BIN");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn summarize_counts_running_and_ports() {
        let specs = known_tools();
        let mk = |label: &str, port: u16| ProcInfo {
            pid: 7,
            label: label.to_string(),
            category: "Rig apps".to_string(),
            rss_gb: 0.1,
            cpu_pct: 0.0,
            started: String::new(),
            ports: vec![port],
            detail: label.to_string(),
            guide: crate::xray::guide_for("Rig apps", label, label),
        };
        let procs = vec![
            mk("Forge editor", 0),
            mk("Forge editor", 0),
            mk("MCPrs daemon", 8790),
        ];
        let summary = summarize_processes(&specs, &procs);
        let forge_idx = specs.iter().position(|s| s.name == "forge").unwrap();
        let mcprs_idx = specs.iter().position(|s| s.name == "mcprs").unwrap();
        assert_eq!(summary[forge_idx].0, 2);
        assert_eq!(summary[mcprs_idx], (1, vec![8790]));
    }
}
