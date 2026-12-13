//! OrConX — portable orchestrator/constructor admin tool for any rig:
//! any Ollama, or any OpenAI-compatible local LLM endpoint (LM Studio,
//! llama.cpp server, vLLM, hosted APIs via env-var keys).
//!
//!   orconx init     probe the rig, write a config, pick a default model
//!   orconx doctor   endpoint health + legacy ~/tools stack audit
//!   orconx models   list models across reachable endpoints
//!   orconx status   compact health + model summary
//!   orconx chat     REPL / one-shot chat against the rig
//!   orconx serve    localhost admin dashboard + JSON API (chat included)

mod config;
mod doctor;
mod http;
mod memory;
mod rig;
mod server;
mod tools;
mod xray;

use config::{Config, Endpoint, Kind};
use doctor::Status;
use rig::{ChatMsg, Rig};
use std::io::{BufRead, Write};
use std::path::PathBuf;

const USAGE: &str = "\
OrConX — X-ray vision for your local AI rig (orchestrator/constructor for any Ollama / local-LLM endpoint)

QUICK START (Ollama + a small reliable model, a few terminal lines):
  ollama pull qwen3:8b            # small reliable model (~5GB, fits most rigs)
  orconx init --force              # detect endpoints, write config, pick a fitting default
  orconx doctor --fit 8            # verify rig + RAM fit
  orconx chat -m qwen3:8b 'hello'  # or just: orconx chat
  orconx serve                     # dashboard at http://127.0.0.1:8788
  (No Ollama yet? brew install ollama — or curl -fsSL https://ollama.com/install.sh | sh — then run: ollama serve)

USAGE:
  orconx init [--force]              probe endpoints, write config, pick a default model
  orconx doctor [--tools-dir DIR] [--fit GB]
                                    rig health (incl. RAM headroom; --fit checks whether a
                                    model of GB gigabytes fits current residents) + legacy
                                    ~/tools audit (exit 1 on any FAIL). Warn-only: never kills
  orconx models [--endpoint NAME]    list models across reachable endpoints
  orconx status                      compact endpoint + model summary
  orconx chat [-m MODEL] [--endpoint NAME] [--session NAME] [--ephemeral] [--xray-context] [PROMPT...]
                                    one-shot if PROMPT given, else interactive REPL
                                    REPL commands: /help /models /model [NAME] /system [TEXT] /clear /exit
                                    History persists in the memory bank by default
                                    (session `default`, or NAME); --ephemeral opts out
                                    for one-off chats; --xray-context attaches a compact
                                    live X-Ray snapshot as system context
  orconx unload [-m MODEL] [--endpoint NAME]
                                    unload a model from memory (Ollama keep_alive=0);
                                    with no model, unloads every loaded model on the endpoint
  orconx agent stop|start <LABEL>    start/stop a user launch agent directly (launchctl
                                    load/unload; see `orconx xray` for labels + what they are)
  orconx remember <TEXT...>          append a fact to the portable memory bank (~/.orconx/memory)
  orconx recall [QUERY...]           search the memory bank (facts + tasks + sessions)
  orconx log-task <TITLE> [--request R] [--result B]... [--action A]... [--link U]... [--build B]...
                                    store a small task-oriented memory entry for rebuilds
                                    (also auto-created, distilled, from persisted chats)
  orconx tasks [QUERY...]            list task-memory entries (compact bullets)
  orconx task <N>                    show full task entry N
  orconx sessions                    list saved chat sessions in the memory bank
  orconx archive create [--label L]  snapshot the whole memory bank (tasks/facts/sessions/reports)
  orconx archive list                list bank archives
  orconx archive restore <ID> [--to DIR]
                                    restore an archive (into the bank — safety snapshot first —
                                    or extracted to DIR with --to)
  orconx tools                       status of rig tools (Forge/FileMap/MCPrs/DotDNA/C0fi...):
                                    found binaries + running processes/ports
  orconx tools scan [PATH] [--depth N]   FileMap headless self-test scan (passthrough)
  orconx tools analyze <PATH> [MIN_MB]   FileMap headless cleanup analysis (passthrough)
  orconx tools launch forge|filemap [PATH]  launch the GUI app detached
  orconx tools kb <QUERY...>         legacy ~/tools webkit KB search (passthrough)
  orconx tools level                 legacy ~/tools level probe (passthrough)
  orconx tools mcprs check|bots      MCPrs read-only passthrough (--check / bot list)
  orconx xray                        behind-the-curtain monitor: LLM/agent processes, ports,
                                    RAM, launch agents, cron (also at serve dashboard + /api/xray)
  orconx report [--save]            print a detailed X-Ray report (deterministic, no LLM);
                                    --save also stores it in the memory bank (reports/ + task)
  orconx serve [--host H] [--port N] admin dashboard + API (default 127.0.0.1:8788)

ENV:
  OLLAMA_HOST           Ollama base URL or host:port (default http://127.0.0.1:11434)
  ORCONX_CONFIG         config file path (default ~/.orconx/config.json)
  ORCON_TOOLS_DIR       legacy tools dir for doctor audit (default ~/tools)
  ORCONX_HOST/ORCONX_PORT serve bind overrides
  ORCONX_TOKEN          token required for serve (x-orcon-token header); required to bind non-loopback
  ORCONX_HOME           home for config + memory bank (default ~/.orconx); point it at a
                        portable folder to carry sessions and facts between rigs
  (Legacy ORCON_CONFIG / ORCON_HOME / ORCON_HOST / ORCON_PORT / ORCON_TOKEN still work as aliases.)

Config files name env vars for API keys — secret values are never stored or printed.
";

struct Args {
    command: String,
    model: Option<String>,
    endpoint: Option<String>,
    session: Option<String>,
    ephemeral: bool,
    xray_context: bool,
    save_report: bool,
    label: Option<String>,
    to_path: Option<PathBuf>,
    depth: Option<u32>,
    host: Option<String>,
    port: Option<u16>,
    tools_dir: Option<PathBuf>,
    fit_gb: Option<f64>,
    force: bool,
    positionals: Vec<String>,
}

fn parse_args() -> Args {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut args = Args {
        command: argv.first().cloned().unwrap_or_default(),
        model: None,
        endpoint: None,
        session: None,
        ephemeral: false,
        xray_context: false,
        save_report: false,
        label: None,
        to_path: None,
        depth: None,
        host: None,
        port: None,
        tools_dir: None,
        fit_gb: None,
        force: false,
        positionals: Vec::new(),
    };
    let mut i = 1usize; // skip command
    while i < argv.len() {
        let a = &argv[i];
        let value = |i: &mut usize| -> Option<String> {
            *i += 1;
            argv.get(*i).cloned()
        };
        match a.as_str() {
            "-m" | "--model" => args.model = value(&mut i),
            "--endpoint" => args.endpoint = value(&mut i),
            "--session" => args.session = value(&mut i),
            "--ephemeral" => args.ephemeral = true,
            "--xray-context" => args.xray_context = true,
            "--save" => args.save_report = true,
            "--label" => args.label = value(&mut i),
            "--to" => args.to_path = value(&mut i).map(PathBuf::from),
            "--depth" => args.depth = value(&mut i).and_then(|v| v.parse().ok()),
            "--host" => args.host = value(&mut i),
            "--port" => args.port = value(&mut i).and_then(|v| v.parse().ok()),
            "--tools-dir" => args.tools_dir = value(&mut i).map(PathBuf::from),
            "--fit" => args.fit_gb = value(&mut i).and_then(|v| v.parse().ok()),
            "--force" => args.force = true,
            "-h" | "--help" | "help" => args.command = "help".to_string(),
            other => args.positionals.push(other.to_string()),
        }
        i += 1;
    }
    args
}

fn human_size(bytes: Option<u64>) -> String {
    match bytes {
        Some(b) if b >= 1_000_000_000 => format!("{:.1} GB", b as f64 / 1e9),
        Some(b) if b >= 1_000_000 => format!("{:.0} MB", b as f64 / 1e6),
        Some(b) => format!("{b} B"),
        None => "-".to_string(),
    }
}

fn print_models(models: &[rig::ModelInfo]) {
    if models.is_empty() {
        println!("(no models listed by any reachable endpoint)");
        return;
    }
    for m in models {
        println!(
            "{:<36} {:<14} {}",
            m.name,
            m.endpoint,
            human_size(m.size_bytes)
        );
    }
}

fn cmd_init(force: bool) -> i32 {
    let path = Config::default_path();
    if path.exists() && !force {
        println!("config already exists at {}", path.display());
        println!("re-run with --force to overwrite it (current file left untouched)");
        return 0;
    }
    let ollama_base = config::normalize_base_url(
        &std::env::var("OLLAMA_HOST").unwrap_or_else(|_| "127.0.0.1:11434".to_string()),
    );
    let candidates: Vec<Endpoint> = vec![
        Endpoint {
            name: "ollama".to_string(),
            kind: Kind::Ollama,
            base_url: ollama_base,
            api_key_env: None,
            default_model: None,
        },
        Endpoint {
            name: "lmstudio".to_string(),
            kind: Kind::OpenAi,
            base_url: "http://127.0.0.1:1234".to_string(),
            api_key_env: None,
            default_model: None,
        },
        Endpoint {
            name: "llamacpp".to_string(),
            kind: Kind::OpenAi,
            base_url: "http://127.0.0.1:8080".to_string(),
            api_key_env: None,
            default_model: None,
        },
    ];
    let mut endpoints: Vec<Endpoint> = Vec::new();
    let mut default_endpoint: Option<String> = None;
    let mut default_model: Option<String> = None;
    for ep in &candidates {
        let client = rig::Client { ep };
        let (ok, detail) = client.probe();
        println!(
            "[{}] {} {} — {}",
            if ok { "up" } else { "down" },
            ep.name,
            ep.base_url,
            detail
        );
        // Always keep the Ollama entry so the rig works once Ollama starts;
        // other endpoints are only kept when they actually answered.
        if ok || ep.name == "ollama" {
            if ok && default_endpoint.is_none() {
                default_endpoint = Some(ep.name.clone());
                if let Ok(models) = client.models() {
                    let pairs: Vec<(String, Option<u64>)> = models
                        .iter()
                        .map(|m| (m.name.clone(), m.size_bytes))
                        .collect();
                    let available = doctor::probe_ram().map(|r| r.available_gb);
                    if let Some(av) = available {
                        println!("available RAM ≈{av:.1}GB — default model picked to fit");
                    }
                    default_model = config::pick_model_fitting(&pairs, available);
                }
            }
            endpoints.push(ep.clone());
        }
    }
    if default_endpoint.is_none() {
        println!("warning: no endpoint answered; wrote the Ollama default anyway — start it with `ollama serve`");
        default_endpoint = Some("ollama".to_string());
    }
    let cfg = Config {
        endpoints,
        default_endpoint: default_endpoint.clone(),
        default_model: default_model.clone(),
    };
    match cfg.save_to(&path) {
        Ok(()) => {
            println!("wrote {}", path.display());
            println!("default endpoint: {}", default_endpoint.unwrap_or_default());
            match &default_model {
                Some(m) => println!("default model:    {m}"),
                None => println!("default model:    (none picked — pull one, e.g. `ollama pull qwen3:8b`, then `orconx init --force`)"),
            }
            println!("next: orconx doctor   ·   orconx chat   ·   orconx serve");
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn cmd_doctor(args: &Args) -> i32 {
    let (cfg, used) = Config::load();
    let tools_dir = args
        .tools_dir
        .clone()
        .unwrap_or_else(doctor::default_tools_dir);
    let port = args
        .port
        .or_else(|| env_first(&["ORCONX_PORT", "ORCON_PORT"]).and_then(|v| v.parse().ok()))
        .unwrap_or(8788);
    let checks = doctor::run_doctor(&cfg, used.as_deref(), &tools_dir, port, args.fit_gb);
    let mut fails = 0;
    for c in &checks {
        if c.status == Status::Fail {
            fails += 1;
        }
        println!("[{}] {:<34} {}", c.marker(), c.name, c.detail);
    }
    let warns = checks.iter().filter(|c| c.status == Status::Warn).count();
    println!(
        "doctor: {} pass, {} warn, {} fail (legacy tools audit dir: {})",
        checks.len() - warns - fails,
        warns,
        fails,
        tools_dir.display()
    );
    if fails > 0 {
        1
    } else {
        0
    }
}

fn cmd_status(args: &Args) -> i32 {
    let (cfg, _used) = Config::load();
    let rig = Rig { cfg: &cfg };
    let health = rig.health_all();
    let mut any_ok = false;
    for h in &health {
        if h.ok {
            any_ok = true;
        }
        println!(
            "[{}] {:<12} {:<22} {} — {}",
            if h.ok { "OK" } else { "DOWN" },
            h.name,
            h.base_url,
            h.kind,
            h.detail
        );
    }
    if let Some(ep_name) = &args.endpoint {
        match rig.cfg.endpoint(Some(ep_name)) {
            Ok(ep) => match rig.client(ep).models() {
                Ok(models) => print_models(&models),
                Err(e) => println!("models error: {e}"),
            },
            Err(e) => eprintln!("error: {e}"),
        }
    } else {
        let models = rig.all_models();
        println!("models: {}", models.len());
        let loaded = rig.loaded_all();
        if !loaded.is_empty() {
            println!("loaded: {}", loaded.join(", "));
        }
    }
    if any_ok {
        0
    } else {
        1
    }
}

fn cmd_models(args: &Args) -> i32 {
    let (cfg, _used) = Config::load();
    let rig = Rig { cfg: &cfg };
    if let Some(ep_name) = &args.endpoint {
        return match rig.cfg.endpoint(Some(ep_name)) {
            Ok(ep) => match rig.client(ep).models() {
                Ok(models) => {
                    print_models(&models);
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            },
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        };
    }
    print_models(&rig.all_models());
    0
}

/// Persistence-by-default resolution for CLI chat: no `--session` means the
/// `default` session; `--ephemeral` or `--session ""` opts out entirely.
fn resolve_cli_session(session: Option<&str>, ephemeral: bool) -> Option<String> {
    if ephemeral {
        return None;
    }
    match session {
        None => Some(memory::DEFAULT_CLI_SESSION.to_string()),
        Some("") => None,
        Some(s) => Some(s.to_string()),
    }
}

fn cmd_chat(args: &Args) -> i32 {
    let (cfg, _used) = Config::load();
    let rig = Rig { cfg: &cfg };
    let bank = memory::Bank::new();
    let effective_session = resolve_cli_session(args.session.as_deref(), args.ephemeral);
    let mut history: Vec<ChatMsg> = Vec::new();
    if let Some(name) = &effective_session {
        if let Err(e) = bank.session_path(name) {
            eprintln!("error: {e}");
            return 1;
        }
        match bank.load_session(name) {
            Ok(Some(msgs)) => {
                eprintln!(
                    "(resumed session {name}: {} messages from memory bank)",
                    msgs.len()
                );
                history = msgs;
            }
            Ok(None) => {
                eprintln!("(new session {name} — history will persist in the memory bank)");
            }
            Err(e) => {
                eprintln!("error: {e}");
                return 1;
            }
        }
    }
    let persist = |msgs: &[ChatMsg]| {
        if let Some(name) = &effective_session {
            if let Err(e) = bank.save_session(name, msgs) {
                eprintln!("warning: could not persist session: {e}");
            }
        }
    };
    // Task-oriented memory: distill every persisted exchange into a small
    // bullet-point task entry (request/results/actions/links/builds).
    let taskify = |user: &str, reply: &str, model: &str| {
        if let Some(name) = &effective_session {
            let draft = memory::distill_exchange(user, reply, model, name);
            if let Err(e) = bank.append_task(&draft) {
                eprintln!("warning: could not save task memory: {e}");
            }
        }
    };
    let xray_ctx: Option<String> = if args.xray_context {
        let snap = xray::collect_snapshot(&cfg);
        let ctx = xray::chat_context(&snap);
        eprintln!("(xray context attached: {} chars)", ctx.len());
        Some(ctx)
    } else {
        None
    };

    if !args.positionals.is_empty() {
        let prompt = args.positionals.join(" ");
        let mut messages = history.clone();
        messages.push(ChatMsg::user(prompt.clone()));
        if let Some(ctx) = &xray_ctx {
            messages.insert(0, ChatMsg::system(ctx.clone()));
        }
        return match rig.chat(args.endpoint.as_deref(), args.model.as_deref(), &messages) {
            Ok((_ep, model_name, reply)) => {
                let user_text = prompt.clone();
                history.push(ChatMsg::user(prompt));
                history.push(ChatMsg::assistant(reply.clone()));
                persist(&history);
                taskify(&user_text, &reply, &model_name);
                println!("{reply}");
                0
            }
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        };
    }

    // REPL over stdin (works interactively and piped).
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let mut system_prompt: Option<String> = None;
    let mut model_override: Option<String> = args.model.clone();

    loop {
        print!("orcon> ");
        let _ = std::io::stdout().flush();
        let Some(line) = lines.next() else { break };
        let Ok(line) = line else { break };
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        match line.as_str() {
            "/exit" | "/quit" => break,
            "/help" => {
                println!("commands: /models  /model [NAME]  /system [TEXT]  /clear  /exit");
                continue;
            }
            "/clear" => {
                history.clear();
                persist(&history);
                println!("(history cleared)");
                continue;
            }
            "/models" => {
                print_models(&rig.all_models());
                continue;
            }
            _ if line.starts_with("/model") => {
                let name = line.strip_prefix("/model").unwrap().trim();
                if name.is_empty() {
                    match rig.resolve(args.endpoint.as_deref(), model_override.as_deref()) {
                        Ok((ep, model)) => println!("current: {model} via {}", ep.name),
                        Err(e) => println!("error: {e}"),
                    }
                } else {
                    model_override = Some(name.to_string());
                    println!("model set to {name}");
                }
                continue;
            }
            _ if line.starts_with("/system") => {
                let text = line.strip_prefix("/system").unwrap().trim();
                if text.is_empty() {
                    system_prompt = None;
                    println!("(system prompt cleared)");
                } else {
                    system_prompt = Some(text.to_string());
                    println!("(system prompt set)");
                }
                continue;
            }
            _ => {}
        }

        let user_text = line.clone();
        history.push(ChatMsg::user(line));
        let mut messages: Vec<ChatMsg> = Vec::new();
        if let Some(ctx) = &xray_ctx {
            messages.push(ChatMsg::system(ctx.clone()));
        }
        if let Some(s) = &system_prompt {
            messages.push(ChatMsg::system(s.clone()));
        }
        messages.extend(history.iter().cloned());
        match rig.chat(
            args.endpoint.as_deref(),
            model_override.as_deref(),
            &messages,
        ) {
            Ok((_ep, model_name, reply)) => {
                println!("{reply}");
                taskify(&user_text, &reply, &model_name);
                history.push(ChatMsg::assistant(reply));
                persist(&history);
            }
            Err(e) => {
                eprintln!("error: {e}");
                history.pop();
            }
        }
    }
    0
}

fn cmd_log_task(args: &Args) -> i32 {
    let mut title = String::new();
    let mut request = String::new();
    let mut results: Vec<String> = Vec::new();
    let mut actions: Vec<String> = Vec::new();
    let mut links: Vec<String> = Vec::new();
    let mut builds: Vec<String> = Vec::new();
    let mut meta = String::new();
    let tokens = &args.positionals;
    let mut i = 0;
    while i < tokens.len() {
        let next = |i: &mut usize| -> String {
            *i += 1;
            tokens.get(*i).cloned().unwrap_or_default()
        };
        match tokens[i].as_str() {
            "--title" => title = next(&mut i),
            "--request" => request = next(&mut i),
            "--result" => results.push(next(&mut i)),
            "--action" => actions.push(next(&mut i)),
            "--link" => links.push(next(&mut i)),
            "--build" => builds.push(next(&mut i)),
            "--meta" => meta = next(&mut i),
            other => {
                if title.is_empty() {
                    title = other.to_string();
                } else if request.is_empty() {
                    request = other.to_string();
                }
            }
        }
        i += 1;
    }
    if title.is_empty() && request.is_empty() && results.is_empty() {
        eprintln!(
            "usage: orconx log-task <TITLE> [--request R] [--result B]... [--action A]... [--link U]... [--build B]..."
        );
        return 1;
    }
    if title.is_empty() {
        title = memory::derive_title(&request);
    }
    if meta.is_empty() {
        meta = "source manual".to_string();
        if let Some(m) = &args.model {
            meta.push_str(&format!(" · model {m}"));
        }
    }
    let draft = memory::TaskDraft {
        title,
        request,
        results,
        actions,
        links,
        builds,
        meta,
    };
    let bank = memory::Bank::new();
    match bank.append_task(&draft) {
        Ok(idx) => {
            println!("logged task #{idx} in {}", bank.tasks_path().display());
            if let Some(entry) = bank.tasks().iter().find(|t| t.idx == idx) {
                print!("{}", memory::render_task(entry, true));
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn cmd_tasks(args: &Args) -> i32 {
    let bank = memory::Bank::new();
    let tasks = bank.tasks();
    let query = args.positionals.join(" ").to_lowercase();
    let terms: Vec<String> = query.split_whitespace().map(str::to_string).collect();
    let filtered: Vec<&memory::TaskEntry> = tasks
        .iter()
        .filter(|t| {
            if terms.is_empty() {
                return true;
            }
            let hay = format!(
                "{} {} {} {} {} {} {}",
                t.title,
                t.request,
                t.results.join(" "),
                t.actions.join(" "),
                t.links.join(" "),
                t.builds.join(" "),
                t.meta
            )
            .to_lowercase();
            terms.iter().any(|term| hay.contains(term))
        })
        .collect();
    if filtered.is_empty() {
        println!(
            "(no task entries match — log one with: orconx log-task <TITLE> --result <bullet>)"
        );
        return 0;
    }
    for e in filtered {
        print!("{}", memory::render_task(e, false));
        println!();
    }
    0
}

fn cmd_task_show(args: &Args) -> i32 {
    let Some(n_s) = args.positionals.first() else {
        eprintln!("usage: orconx task <N>  (see: orconx tasks)");
        return 1;
    };
    let Ok(n) = n_s.parse::<usize>() else {
        eprintln!("error: task number expected, got '{n_s}'");
        return 1;
    };
    let bank = memory::Bank::new();
    match bank.tasks().iter().find(|t| t.idx == n) {
        Some(entry) => {
            print!("{}", memory::render_task(entry, true));
            0
        }
        None => {
            eprintln!("error: no task #{n} (have {})", bank.tasks().len());
            1
        }
    }
}

fn cmd_unload(args: &Args) -> i32 {
    let (cfg, _used) = Config::load();
    let rig = Rig { cfg: &cfg };
    let model_arg = args
        .model
        .clone()
        .or_else(|| args.positionals.first().cloned())
        .filter(|s| !s.is_empty());
    match rig.unload(args.endpoint.as_deref(), model_arg.as_deref()) {
        Ok((ep_name, done, errors)) => {
            if done.is_empty() && errors.is_empty() {
                println!("no models loaded on {ep_name} — nothing to unload");
            } else if !done.is_empty() {
                println!("unloaded from {ep_name}: {}", done.join(", "));
            }
            for e in &errors {
                eprintln!("warning: {e}");
            }
            if errors.is_empty() || !done.is_empty() {
                0
            } else {
                1
            }
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn cmd_agent(args: &Args) -> i32 {
    let (Some(action), Some(label)) = (args.positionals.first(), args.positionals.get(1)) else {
        eprintln!("usage: orconx agent stop|start <LABEL>  (see: orconx xray)");
        return 1;
    };
    match xray::agent_action(label, action) {
        Ok(msg) => {
            println!("{msg}");
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn cmd_report(args: &Args) -> i32 {
    let (cfg, _used) = Config::load();
    let snap = xray::collect_snapshot(&cfg);
    let bank = memory::Bank::new();
    let (_, facts, sessions, tasks, _archives) = bank.status();
    let report = xray::render_report(&snap, (facts, sessions, tasks));
    if args.save_report {
        match bank.save_report(&report) {
            Ok(path) => {
                let draft = memory::TaskDraft {
                    title: format!("X-Ray detailed report — {}", snap.generated_at),
                    request: "Detailed X-Ray report (generated from live snapshot, no LLM)"
                        .to_string(),
                    results: xray::report_bullets(&snap),
                    actions: vec![format!("report saved: {}", path.display())],
                    links: Vec::new(),
                    builds: Vec::new(),
                    meta: "source report · model none".to_string(),
                };
                match bank.append_task(&draft) {
                    Ok(idx) => eprintln!("saved {} (task #{idx})", path.display()),
                    Err(e) => eprintln!("warning: task save failed: {e}"),
                }
            }
            Err(e) => {
                eprintln!("error: {e}");
                return 1;
            }
        }
    }
    print!("{report}");
    if !report.ends_with('\n') {
        println!();
    }
    0
}

fn cmd_archive(args: &Args) -> i32 {
    let bank = memory::Bank::new();
    let Some(verb) = args.positionals.first().map(|s| s.as_str()) else {
        eprintln!("usage: orconx archive create [--label L] | list | restore <ID> [--to DIR]");
        return 1;
    };
    match verb {
        "create" => match bank.create_archive(args.label.as_deref()) {
            Ok(p) => {
                println!("archived to {}", p.display());
                0
            }
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        },
        "list" => {
            let archives = bank.list_archives();
            if archives.is_empty() {
                println!("(no archives yet — create one with: orconx archive create)");
            }
            for a in &archives {
                println!(
                    "{} {} — {} file(s) {}",
                    a.id,
                    a.created,
                    a.files,
                    a.path.display()
                );
            }
            0
        }
        "restore" => {
            let Some(id) = args.positionals.get(1) else {
                eprintln!("usage: orconx archive restore <ID> [--to DIR]");
                return 1;
            };
            let result = match &args.to_path {
                Some(dest) => bank.restore_archive_to(id, dest).map(|n| (n, false)),
                None => bank.restore_archive(id).map(|n| (n, true)),
            };
            match result {
                Ok((n, into_bank)) => {
                    println!(
                        "restored {n} file(s) from archive '{id}'{}",
                        if into_bank {
                            " (a pre-restore safety archive was created first)"
                        } else {
                            ""
                        }
                    );
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        other => {
            eprintln!("unknown archive action '{other}' (create|list|restore)");
            1
        }
    }
}

fn cmd_tools(args: &Args) -> i32 {
    let sub = args.positionals.first().map(|s| s.as_str()).unwrap_or("");
    match sub {
        "" => {
            for t in tools::status_table() {
                let dot = if t.running > 0 { "●" } else { "○" };
                let (check, bin) = if t.found {
                    ("✓", t.binary.clone().unwrap_or_default())
                } else {
                    ("✗", format!("not installed — {} ({})", t.repo, t.hint))
                };
                let run = if t.running > 0 {
                    let ports = if t.ports.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " :{}",
                            t.ports
                                .iter()
                                .map(|p| p.to_string())
                                .collect::<Vec<_>>()
                                .join(", :")
                        )
                    };
                    format!(" · running ×{}{ports}", t.running)
                } else {
                    String::new()
                };
                println!("{dot} {check} {:<8} {}{run}", t.name, bin);
            }
            0
        }
        "scan" => {
            let Some((_, bin)) = tools::find_tool_binary("filemap") else {
                eprintln!("error: filemap binary not found — build it in ~/filemap (cargo build --release)");
                return 1;
            };
            let path = args
                .positionals
                .get(1)
                .cloned()
                .unwrap_or_else(|| "~/Downloads".to_string());
            let mut a = vec![
                "--self-test-scan".to_string(),
                tools::expand_tilde_str(&path),
            ];
            if let Some(d) = args.depth {
                a.push(d.to_string());
            }
            tools::run_inherit(&bin, &a)
        }
        "analyze" => {
            let Some(path) = args.positionals.get(1) else {
                eprintln!("usage: orconx tools analyze <PATH> [MIN_MB]");
                return 1;
            };
            let Some((_, bin)) = tools::find_tool_binary("filemap") else {
                eprintln!("error: filemap binary not found — build it in ~/filemap (cargo build --release)");
                return 1;
            };
            let mut a = vec!["--analyze".to_string(), tools::expand_tilde_str(path)];
            if let Some(mb) = args.positionals.get(2) {
                a.push(mb.clone());
            }
            tools::run_inherit(&bin, &a)
        }
        "launch" => {
            let Some(tool) = args.positionals.get(1) else {
                eprintln!("usage: orconx tools launch forge|filemap [PATH]");
                return 1;
            };
            if !matches!(tool.as_str(), "forge" | "filemap") {
                eprintln!("error: launch supports forge|filemap (got '{tool}')");
                return 1;
            }
            let Some((spec, bin)) = tools::find_tool_binary(tool) else {
                let hint = tools::known_tools()
                    .iter()
                    .find(|t| t.name == tool.as_str())
                    .map(|t| t.hint)
                    .unwrap_or("not found");
                eprintln!("error: {tool} binary not found — {hint}");
                return 1;
            };
            let _ = &spec;
            let mut a: Vec<String> = Vec::new();
            let mut shown = String::new();
            if let Some(p) = args.positionals.get(2) {
                let expanded = tools::expand_tilde(p);
                if !expanded.exists() {
                    eprintln!("error: path not found: {}", expanded.display());
                    return 1;
                }
                shown = format!(" {}", expanded.display());
                a.push(expanded.to_string_lossy().to_string());
            }
            match tools::launch_detached(&bin, &a) {
                Ok(pid) => {
                    println!("launched {tool} pid {pid}: {}{shown}", bin.display());
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        "kb" => {
            let query: Vec<&str> = args
                .positionals
                .iter()
                .skip(1)
                .map(|s| s.as_str())
                .collect();
            if query.is_empty() {
                eprintln!("usage: orconx tools kb <QUERY...>");
                return 1;
            }
            let dir = args
                .tools_dir
                .clone()
                .unwrap_or_else(doctor::default_tools_dir);
            let script = dir.join("webkit.py");
            if !script.exists() {
                eprintln!(
                    "error: {} not found (legacy --tools-dir?)",
                    script.display()
                );
                return 1;
            }
            tools::run_inherit(
                std::path::Path::new("python3"),
                &[
                    script.to_string_lossy().to_string(),
                    "kb".to_string(),
                    query.join(" "),
                ],
            )
        }
        "level" => {
            let dir = args
                .tools_dir
                .clone()
                .unwrap_or_else(doctor::default_tools_dir);
            let script = dir.join("level.py");
            if !script.exists() {
                eprintln!(
                    "error: {} not found (legacy --tools-dir?)",
                    script.display()
                );
                return 1;
            }
            tools::run_inherit(
                std::path::Path::new("python3"),
                &[script.to_string_lossy().to_string()],
            )
        }
        "mcprs" => {
            let Some((_, bin)) = tools::find_tool_binary("mcprs") else {
                eprintln!("error: mcprs binary not found — build in ~/grok-connect-bot");
                return 1;
            };
            match args.positionals.get(1).map(|s| s.as_str()) {
                Some("check") => tools::run_inherit(&bin, &["--check".to_string()]),
                Some("bots") => tools::run_inherit(&bin, &["bot".to_string(), "list".to_string()]),
                _ => {
                    eprintln!("usage: orconx tools mcprs check|bots (read-only passthroughs; create/connect stays in MCPrs itself)");
                    1
                }
            }
        }
        other => {
            eprintln!("unknown tools subcommand '{other}' (scan|analyze|launch|kb|level|mcprs, or none for status)");
            1
        }
    }
}

fn cmd_remember(args: &Args) -> i32 {
    let text = args.positionals.join(" ");
    if text.trim().is_empty() {
        eprintln!("usage: orconx remember <text to store in the memory bank>");
        return 1;
    }
    let bank = memory::Bank::new();
    match bank.remember(&text) {
        Ok(path) => {
            println!("remembered in {}", path.display());
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn cmd_recall(args: &Args) -> i32 {
    let bank = memory::Bank::new();
    let query = if args.positionals.is_empty() {
        None
    } else {
        Some(args.positionals.join(" "))
    };
    let hits = bank.recall(query.as_deref());
    if hits.is_empty() {
        if query.is_none() {
            println!("(memory bank is empty — try: orconx remember \"...\")");
        } else {
            println!("(no matches in the memory bank)");
        }
        return 0;
    }
    for h in hits {
        println!("{}: {}", h.source, h.line);
    }
    0
}

fn cmd_sessions() -> i32 {
    let bank = memory::Bank::new();
    let sessions = bank.list_sessions();
    if sessions.is_empty() {
        println!("(no saved sessions yet — chat once and the `default` session appears here)");
        return 0;
    }
    for s in sessions {
        println!(
            "{:<28} {:>3} messages  {}",
            s.name,
            s.messages,
            memory::format_ts(s.updated_unix)
        );
    }
    0
}

/// First set env var among `names` (primary ORCONX_* then legacy ORCON_* alias).
fn env_first(names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|n| std::env::var(n).ok())
        .filter(|v| !v.trim().is_empty())
}

fn cmd_serve(args: &Args) -> i32 {
    let (cfg, _used) = Config::load();
    let host = args
        .host
        .clone()
        .or_else(|| env_first(&["ORCONX_HOST", "ORCON_HOST"]))
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let port = args
        .port
        .or_else(|| env_first(&["ORCONX_PORT", "ORCON_PORT"]).and_then(|v| v.parse().ok()))
        .unwrap_or(8788);
    let token = env_first(&["ORCONX_TOKEN", "ORCON_TOKEN"]);
    match server::serve(cfg, &host, port, token) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn run() -> i32 {
    let args = parse_args();
    match args.command.as_str() {
        "" | "status" => cmd_status(&args),
        "help" | "-h" | "--help" => {
            print!("{USAGE}");
            0
        }
        "init" => cmd_init(args.force),
        "doctor" => cmd_doctor(&args),
        "models" => cmd_models(&args),
        "chat" => cmd_chat(&args),
        "unload" => cmd_unload(&args),
        "agent" => cmd_agent(&args),
        "archive" => cmd_archive(&args),
        "tools" => cmd_tools(&args),
        "report" => cmd_report(&args),
        "log-task" => cmd_log_task(&args),
        "tasks" => cmd_tasks(&args),
        "task" => cmd_task_show(&args),
        "remember" => cmd_remember(&args),
        "recall" => cmd_recall(&args),
        "sessions" => cmd_sessions(),
        "xray" | "monitor" => {
            let (cfg, _used) = Config::load();
            let snap = xray::collect_snapshot(&cfg);
            print!("{}", xray::render_terminal(&snap));
            0
        }
        "serve" => cmd_serve(&args),
        other => {
            eprintln!("unknown command '{other}'\n\n{USAGE}");
            1
        }
    }
}

fn main() {
    std::process::exit(run());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_session_resolution() {
        // No flags: persist to the default session.
        assert_eq!(
            resolve_cli_session(None, false).as_deref(),
            Some(memory::DEFAULT_CLI_SESSION)
        );
        // Explicit name wins.
        assert_eq!(
            resolve_cli_session(Some("rig-work"), false).as_deref(),
            Some("rig-work")
        );
        // Opt-outs: --ephemeral, or an empty --session value.
        assert_eq!(resolve_cli_session(None, true), None);
        assert_eq!(resolve_cli_session(Some("rig-work"), true), None);
        assert_eq!(resolve_cli_session(Some(""), false), None);
    }
}
