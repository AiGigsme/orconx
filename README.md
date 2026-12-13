# OrConX — X-Ray Vision for Your Local AI Rig

*OrConX (formerly OrCon) is the orchestrator/constructor that lets you peek behind the
curtain of your own rig: every LLM instance, agent gateway, daemon, and heartbeat on the
machine — plus chat, task memory, and safe stop controls, in one portable binary.*

A portable little admin tool for **any rig**: any [Ollama](https://ollama.com) install, or any
OpenAI-compatible local/headed endpoint (LM Studio, llama.cpp server, vLLM, hosted APIs).
One Rust binary, almost no dependencies (`serde` + `serde_json`; stdlib TCP for HTTP) —
build it anywhere, copy the binary anywhere.

OrConX succeeds the ad-hoc Python stack in `~/tools` (capability probing, KB/memory files,
permission ledger, schedulers — see [`docs/AUDIT.md`](docs/AUDIT.md) for the full audit and
what was folded in vs. retired). It is deliberately small: detect your rig, tell you its
health honestly, and chat with whatever models it finds — from the terminal, or from its own
localhost dashboard.

## Quick deploy

```sh
# 0) A small reliable local model (Ollama auto-loads it on first chat)
ollama pull qwen3:8b            # ~5GB; or `brew install ollama` / install.sh first if missing
cargo build --release
./target/release/orconx init     # probe endpoints, write ~/.orconx/config.json, pick a default model
./target/release/orconx doctor   # endpoint health + RAM headroom + legacy ~/tools audit
./target/release/orconx doctor --fit 24   # will a 24GB model fit on this rig right now?
./target/release/orconx models   # what can this rig run?
./target/release/orconx chat     # REPL (or: orconx chat -m qwen3:8b "hello")
./target/release/orconx serve    # dashboard + API on http://127.0.0.1:8788
```

`init` probes Ollama (`$OLLAMA_HOST`, default `http://127.0.0.1:11434`), LM Studio
(`http://127.0.0.1:1234`) and llama.cpp (`http://127.0.0.1:8080`), keeps whichever answered
(plus the Ollama entry always, so the rig works once Ollama starts), and picks a default
model (embedding models excluded; coder/chat families preferred). Re-run with `--force` to redo.

## Commands

| Command | What it does |
|---|---|
| `orconx init [--force]` | Probe candidate endpoints, write config, pick defaults |
| `orconx doctor [--tools-dir DIR] [--fit GB]` | PASS/WARN/FAIL checks: config, endpoints, models, loaded models, **RAM headroom** (total/resident/free/available/swap, loaded-model GB, top resident processes; `--fit GB` answers "will a GB-gigabyte model fit alongside current residents?"), serve-port bind, and the legacy `~/tools` audit (level score staleness, jobs file validity, knowledge memory, authorize ledger, results log). Exit 1 if any FAIL. Warn-only: doctor never kills anything |
| `orconx models [--endpoint NAME]` | List models across reachable endpoints (name, endpoint, size) |
| `orconx status` | Compact endpoint health + model/loaded summary |
| `orconx chat [-m MODEL] [--endpoint NAME] [--session NAME] [--ephemeral] [--xray-context] [PROMPT...]` | One-shot when a prompt is given; otherwise a REPL over stdin (pipeable). REPL: `/help /models /model [NAME] /system [TEXT] /clear /exit`. **History persists by default** in the `default` session (or `--session NAME`); `--ephemeral` (or `--session ""`) opts out; `--xray-context` attaches a compact live X-Ray snapshot as system context so the model answers about this rig (not medical X-rays) |
| `orconx unload [-m MODEL] [--endpoint NAME]` | Unload a model from memory (Ollama `keep_alive: 0`); with no model, unloads every loaded model on the endpoint. OpenAI-compatible endpoints report unsupported instead of pretending |
| `orconx agent stop\|start <LABEL>` | Start/stop a user launch agent directly (Hermes/OpenClaw gateways, MCPrs daemon, …) via its plist — label must be one `orconx xray` found |
| `orconx remember <TEXT...>` | Append a timestamped fact to the memory bank |
| `orconx recall [QUERY...]` | Search the memory bank (tasks + facts + saved sessions); no query = most recent facts |
| `orconx sessions` | List saved chat sessions (name, message count, updated) |
| `orconx archive create [--label L]` / `list` / `restore <ID> [--to DIR]` | Snapshot the whole memory bank (tasks/facts/sessions/reports + manifest), list snapshots, restore one (into the bank with an automatic pre-restore safety archive, or extracted to a directory with `--to`) |
| `orconx tools` / `tools scan [PATH] [--depth N]` / `tools analyze <PATH> [MIN_MB]` / `tools launch forge\|filemap [PATH]` / `tools kb <QUERY>` / `tools level` / `tools mcprs check\|bots` | The rig's existing apps as tools: status/discovery — **✓ installed** (found binary path + running processes/ports) or **✗ not installed — GitHub repo link + build hint**, FileMap headless scan/analyze passthrough, GUI launch, legacy `~/tools` webkit-kb/level passthrough, MCPrs read-only passthrough. Dashboard has a matching Tools panel |
| `orconx log-task <TITLE> [--request R] [--result B]... [--action A]... [--link U]... [--build B]...` | Store a small task-oriented memory entry (bullets + actions/links/build info for rebuilds). Persisted chats auto-create these, distilled |
| `orconx tasks [QUERY...]` / `orconx task <N>` | List task entries compactly (optional filter) / show entry N in full |
| `orconx xray` (alias `monitor`) | Behind-the-curtain monitor: categorized processes (LLM runtimes, agent runtimes like Hermes/OpenClaw, rig apps, local servers + ports), RAM, launch agents, cron, endpoints, loaded models |
| `orconx report [--save]` | Print a **detailed X-Ray report** (deterministic Markdown from the live snapshot — no LLM guessing; `--save` also stores it in the memory bank `reports/` + a task entry). Dashboard: **Detailed Report** button |
| `orconx serve [--host H] [--port N]` | Admin dashboard at `/` — **chat-first under a simple sticky ribbon** (green dot + endpoint name or none, green dot + loaded model name or none, `RAM N% used`, **Dashboard ▾**), then Chat (model dropdown + Load/Unload buttons + session field prefilled `dashboard`). Everything else is rolled up in the **Dashboard expander**: rig details (endpoints/RAM/top residents/bank), quick-start, **live X-Ray panel** (auto-refresh 5s, identical processes grouped, ⓘ info + per-model Unload + agent Stop/Start), **Memory bank panel** (task entries, facts, sessions, Remember/Recall, Archive/Restore), **Tools panel** (status + FileMap scan/analyze + launch Forge/FileMap). Ribbon + panels refresh every 5s, so the green dot clears itself when a model unloads. JSON API: `GET /api/status`, `GET /api/models`, `GET /api/xray`, `GET /api/memory`, `POST /api/load`, `POST /api/unload`, `POST /api/remember`, `POST /api/recall`, `POST /api/chat {"model":…,"endpoint":…,"session":…,"messages":[…]}`; `GET /healthz`. Thread per connection — a long cold model load no longer freezes the page. Unknown-model note: "loaded: none" is normal — Ollama loads on first chat/`/api/load` and unloads after ~5 min idle |

## Memory bank (task-oriented persistence without restarting from scratch)

The bank under `$ORCON_HOME/memory/` (default `~/.orconx/memory/`) has three layers:

- **`tasks.md` — task-oriented memory (the rebuild layer).** Every persisted chat exchange
  is auto-distilled into one small entry: the request, ≤5 bullet-point results, concrete
  actions, links, and build info extracted from the conversation (deterministic extraction,
  no extra LLM call). Example:

  ```markdown
  ## #3 2026-12-13T15:40:24Z — how long to reach the sun current tech satelite
  - request: how long to reach the sun current tech satelite
  - result: Parker Solar Probe first close approach after 7 years (gravity assists)
  - result: Realistic missions take 7-10 years to reach the Sun's vicinity
  - meta: model qwen3:8b · session dashboard · source chat
  ```

  Log build/session work the same way by hand:
  `orconx log-task "OrConX 0.5.1 green dot" --result "dot turns green when loaded" --build "cargo test 29/29" --link https://github.com/AiGigsme/orconx/commit/39f70b2`
  then read it back with `orconx tasks [query]` / `orconx task <N>` — a fresh session can
  rebuild exactly what was done, where, and how to verify it, from a few lines.
- **`sessions/<name>.json`** — full raw chat transcripts, written after every exchange
  and resumed automatically. **Persistence is on by default:** CLI chat with no
  `--session` saves to `default`, dashboard/API chat with no `session` saves to
  `dashboard`. Opt out per-chat with `--ephemeral` / `--session ""` (CLI) or an empty
  session field/string (dashboard/API).
- **`facts.md`** — quick appended facts from `orconx remember` (keep them short).

`orconx recall <topic>` searches all three layers (task bullets included, tagged
`task:#N <title>`). Point `ORCON_HOME` at any folder — a synced dir, an external drive —
and config, tasks, sessions, and facts travel with the rig. No database, no server.
**Archive & retrieve:** `orconx archive create [--label L]` snapshots the whole bank
(tasks/facts/sessions/reports + manifest) into `memory/archives/<id>/`; `archive list`
shows them; `archive restore <ID>` puts one back (taking a `pre-restore` safety archive
of the current bank first), or `archive restore <ID> --to DIR` extracts it to a directory
without touching the live bank. Dashboard Memory panel has Archive now + per-archive
Restore buttons; doctor reports the archive count.
`orconx doctor` reports bank status (facts/sessions/tasks counts; WARN only while the bank
has never been written to). This replaces the fragile terminal-era chain
(`session_carryover.json` + scheduler jobs + heartbeat state files) with plain files the
binary reads and writes itself; the legacy audit in `doctor` still reports that stack's
health without depending on it.

Running bare `orconx` is `status`.

## X-Ray monitor

`orconx xray` (terminal) and the `serve` dashboard's X-Ray panel (auto-refreshing,
backed by `GET /api/xray`) answer "what is actually running on this rig?" at a glance:
LLM instances (Ollama `llama-server`s, Magnitude, LM Studio) with RSS/CPU/ports and
loaded models; agent runtimes (Hermes, OpenClaw) and their gateways; this workspace's
own apps and daemons (MCPrs, DotDNA, C0fi, training-platform's server, …); user launch
agents with running/last-exit/not-loaded state (including installed-but-unloaded ones);
cron entries; endpoints and RAM headroom. Every dashboard row has an **ⓘ info button**:
what the thing is, its exact command line, and how to end it safely — with direct actions
where OrConX can act safely itself (Unload for loaded LLM models; Stop/Start for launchd
agents via their plists, allowlisted to agents X-Ray found). Terminal `orconx xray` is
read-only reporting; `orconx agent stop|start <LABEL>` mirrors the buttons. X-Ray
observation itself is read-only via `ps`/`lsof`/`launchctl`/`crontab` — it never signals
processes on its own; only the explicit Unload/Stop/Start actions do, one at a time.

## Configuration

File: `$ORCON_CONFIG`, else `~/.orconx/config.json`, else `./orcon.json` if present.
Written by `init`; hand-editable:

```json
{
  "endpoints": [
    { "name": "ollama", "kind": "ollama", "base_url": "http://127.0.0.1:11434" },
    { "name": "xai", "kind": "openai-compatible", "base_url": "https://api.x.ai/v1",
      "api_key_env": "XAI_API_KEY", "default_model": "grok-4" }
  ],
  "default_endpoint": "ollama",
  "default_model": "qwen3:8b"
}
```

**Secrets are never stored in the config and never printed.** An endpoint names an env var
(`api_key_env`); the key is read from the environment at request time and sent only as an
`Authorization: Bearer` header. With no key set, keyless local endpoints work unchanged.

Environment variables: `OLLAMA_HOST`, `ORCON_CONFIG`, `ORCON_HOME` (portable home carrying
config + memory bank, default `~/.orconx`), `ORCON_TOOLS_DIR` (doctor audit dir,
default `~/tools`), `ORCON_HOST`, `ORCON_PORT`, `ORCON_TOKEN`.

## Security model

- `serve` binds **`127.0.0.1` by default**. A non-loopback bind without `ORCON_TOKEN` is
  **refused outright (fail-closed)**. With a token set, every route except `/healthz`
  requires the `x-orcon-token` header (dashboard: `?token=…`).
- The server is thread-per-connection stdlib HTTP (a long cold model load blocks only
  its own chat request, not the dashboard) — still demo-grade like the other admin tools in this
  workspace. Put it behind your own TLS/access control before exposing it anywhere.
- Plain-`http` endpoints are spoken to directly over std TCP. `https` endpoints (hosted
  APIs) go through the system `curl` binary if present (no TLS stack is linked); without
  curl you get a clear error telling you so. Local rigs — the main case — need neither.

## Development

```sh
cargo test            # unit tests: config/model picking, HTTP parsing, rig fixtures, doctor audit, server
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

## Legacy stack disposition

`docs/AUDIT.md` audits every script in `~/tools` (the Python self-improvement stack OrConX
succeeds): what was folded into OrConX (doctor probing, constructor-style `init`, env-only
keys, endpoint health), what is retired in favour of the OpenCode Mac app (sessions,
subagents, skills, instructions), and what is simply broken (`jobs.json` is empty, which
crashes legacy `level.py`; OrConX's doctor reports it instead of dying on it). The original
scripts are untouched — OrConX reads their state files only.

## License

MIT — see `LICENSE`.
