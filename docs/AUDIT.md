# Audit: the legacy `~/tools` stack OrConX succeeds

> Renamed OrCon → **OrConX** on 2026-12-13 (v0.11.0): package/binary/repo `orconx`,
> home `~/.orconx` with `~/.orcon` fallback for pre-rename installs, legacy `ORCON_*`
> env vars still honored as aliases. Historical "OrCon" below refers to the same tool.

Audited 2026-12-13 on this machine. Context: in the terminal-OpenCode era, `~/tools` was a
hand-built "better harness" — persistent memory across restarts, capability self-scoring,
a permissions ledger, a web fetcher, schedulers/heartbeats, agent-team constructors. The
OpenCode Mac app now provides much of that natively (sessions, instruction files such as
`~/AGENTS.md`, skills, subagents, permission prompts, in-app browser). This audit records,
per script, what actually became of each piece: **folded into OrCon**, **superseded by the
app**, or **broken/dormant**. Nothing in `~/tools` was deleted or modified by this audit —
OrCon's `doctor` only *reads* its state files.

Evidence snapshot (2026-12-13): all `*.py` last modified Dec 8–9; `level.json` last measured
2026-12-09 (level 84.7); `jobs.json` is **0 bytes** (which crashes legacy `level.py` on
startup — `JSONDecodeError`); `bench_results.json` is from Dec 8; only `authorize.json` and
`results.tsv` are still actively appended (by agent sessions following `~/AGENTS.md`).
Cron runs `level.py daily` (08:00) and `level.py improve` (Sun 07:00) with output to
`/dev/null`, so those failures are silent. The `ai.c0fi.*` launch agents (heartbeat,
level-probe, memory-guard, keepalive-watch, lint-gate, cache-prune, gap-research,
weekly-review) are periodic short jobs; last exit codes observed: heartbeat 1, level-probe 1,
gap-research 1, **memory-guard 2**, others 0 — i.e. several are failing on schedule.

## Disposition per file

| File | What it was | Verdict | Where it lives now / notes |
|---|---|---|---|
| `level.py` + `level.json` | Measures agent capabilities vs a frontier bar, scores 0–100, logs research tasks | **Folded in (concept)** | `orcon doctor` probes rig health + audits this stack's state (level age/score, jobs validity) instead of dying on an empty `jobs.json`. Capability-vs-frontier scoring itself is retired — the Mac app doesn't need a self-grade, and the probe has been stale/broken since Dec 9 |
| `webkit.py` | Stdlib web/API fetcher: search, fetch, api, feed, weather, news, stock, hn, sources; KB search over `knowledge/` | **Stays (not ported)** | Still the tool `~/AGENTS.md` tells sessions to use for `kb`. OrCon doctor only reports the knowledge files. Reimplementing search inside OrCon was out of scope for v0.1 |
| `authorize.py` + `authorize.json` | Standing-permissions ledger: ALLOW/ASK/DENY with recorded human pre-grants | **Folded in (policy, not ledger)** | OrCon adopts its discipline: loopback-only by default, fail-closed non-loopback bind without `ORCON_TOKEN`, secrets env-only and never printed/stored. The ledger itself stays Python-side (doctor reports its presence/size, never reads grants) |
| `constructor.py` + `architect.py` | Blueprint generator / agent-team builder from approved blueprints | **Folded in (name + init)** | The "Constructor" half of OrCon: `orcon init` constructs a working rig config from probed endpoints instead of a hand-written blueprint. Team-blueprint engine: retired (app subagents + skills cover it) |
| `memory.py` | RAM guard for the Magnitude inference worker (auto-killed competing Ollama `llama-server`s under pressure) | **Reporting folded in (v0.3.0); auto-kill retired** | Magnitude retired 2026-12-13. `orcon doctor` now reports RAM headroom (total/resident/free/available = free+inactive+speculative+purgeable, swap, loaded-model GB, top resident processes) with the guard's thresholds as WARN/FAIL, plus `--fit GB` verdicts for "will a 24GB model fit?" — warn-only, never kills. The launchd `memory-guard` agent was **unloaded** (it never worked: plist passed `guard \|\| free` as literal argv → argparse exit 2 every 30 min, 446 error lines, 0 successful runs — see `docs/AUDIT.md` history); plist retained on disk, reloadable. `memory.py` itself stays as a manual snapshot tool |
| `monitor.py` | Magnitude inference watchdog | **Retired** | Magnitude ships its own service lifecycle; generic endpoint probing covers the "is my rig up" question |
| `scheduler.py` + `jobs.json`/`jobs_log.jsonl` | Unattended automation layer / job queue | **Retired + broken** | `jobs.json` is empty and crashes its consumers. Superseded by launchd (`ai.c0fi.*` agents) + cron + app automations. Doctor flags the empty file as FAIL with the explanation |
| `keepalive.py` | Infinite-session continuity | **Retired** | Mac-app sessions persist natively; continuity now flows through `~/AGENTS.md` + MEMORY files, not a keepalive loop |
| `wrapup.py` + `session_carryover.json` | Session finalizer / carry-over memory writer | **Retired** | Superseded by the MEMORY/results recording discipline in `~/AGENTS.md` + OrCon doctor audits |
| `delegate.py` | Hands scoped tasks to the Cline CLI with a results ledger | **Retired for v0.1** | App subagents cover delegation. Roadmap candidate: `orcon run` delegating to a configured CLI agent — not built |
| `toolserver.py` | MCP (stdio) server exposing the local toolbox as tools | **Retired for v0.1** | Roadmap candidate: an `orcon mcp` mode. The Mac app's native tool/MCP support covers the chat use case today |
| `grok.py` | xAI Grok client with hard token budget + spend ledger | **Folded in (endpoint-generic)** | Any OpenAI-compatible endpoint works in OrCon (xAI included, key via env var). Budget/spend ledger not ported |
| `vault.py` | Encrypted-at-rest secret store | **Superseded by policy** | OrCon's rule is stronger for its scope: never store secrets at all — env vars only, never printed. A general vault remains a separate concern |
| `fileviewer.py` | Terminal + HTTP file viewer with delete/rename | **Retired** | App file panel / Forge explorer / FileMap cover this |
| `c0fi_server.py` (copy in `~/tools`) | Duplicate of the c0fi engine | **Retired (duplicate)** | Canonical engine lives in the `~/c0fi` repo (`:8790`). OrCon talks to c0fi only if you register it as an endpoint |
| `ultimate_ai_home_setup.py`, `ultimate_bench.py` + `bench_*` | One-shot Dec-8 home setup / benchmark scripts | **Retired** | One-shots that already ran; bench state stale since Dec 8. `orcon init` is the repeatable setup path now |
| `level_log.jsonl`, `grok_usage.jsonl`, `logs/`, `__pycache__/` | Logs/caches | **Leave** | Historical record; OrCon doctor doesn't need them |
| `knowledge/` (MEMORY.md, NOTES.md, results.md, …), `MEMORY.md`, `NOTES.md`, `results.tsv`, `session_carryover.json`, `tasks.json`, `AI_HOME_MIND_MAP.md`, `OPERATIONAL_BACKUP.md`, `blueprints/`, `secrets/` | The accumulated memory corpus itself | **Keep (data, not code)** | This is the part the app cannot replace: it *is* the cross-session memory. OrCon doctor audits its presence; `~/AGENTS.md` still instructs agents to maintain it |
| `~/.agents/skills/{webkit,authorize,self-level}` | Agent skills wrapping the Python tools | **Keep** | Skills layer (app-native) pointing at the still-live Python tools; OrCon is a binary, not a skill |

## Cleanup recommendation (what "cleanup" means here)

1. **Do not delete `~/tools`.** It holds the memory corpus and two live tools (`webkit.py`
   kb, `authorize.py`) that `~/AGENTS.md` still directs sessions to use.
2. **Freeze the retired scripts in place** (or move to `~/tools/retired/` later if the user
   wants tidiness): scheduler/jobs, keepalive, wrapup, delegate, toolserver, monitor,
   fileviewer, ultimate_*, the duplicate `c0fi_server.py`, and `level.py`'s scoring (keep
   `level.json` as the historical Dec-9 record; doctor reports its age).
3. **Fix or remove the silent-failure schedules** if the user cares: cron `level.py`
   entries and the failing `ai.c0fi.*` launch agents (heartbeat/level-probe/gap-research
   exit 1, memory-guard exit 2) — either repair `jobs.json` or unload those agents. OrCon
   doctor surfaces the underlying state in one PASS/WARN/FAIL line each.
4. **Going forward:** new rig/admin capability goes in OrCon (Rust, one binary); new
   cross-session knowledge goes in the MEMORY/results files; `webkit.py`/`authorize.py`
   remain until/unless OrCon grows equivalents worth switching `~/AGENTS.md` to.
