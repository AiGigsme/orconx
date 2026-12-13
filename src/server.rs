//! `orcon serve`: single-threaded stdlib HTTP admin server.
//!
//! Dashboard at `/`, JSON API under `/api/*`, `POST /api/chat` for browser
//! chat. Binds loopback by default; a non-loopback bind without
//! `ORCON_TOKEN` is refused (fail-closed, same pattern as DotDNA).
//! Demo-grade like other stdlib servers here — put it behind your own
//! TLS/access control before exposing it anywhere.

use crate::config::Config;
use crate::rig::{ChatMsg, Rig};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

pub struct Request {
    pub method: String,
    pub path: String,
    pub token: Option<String>,
    pub body: String,
}

/// Parse a request head + body already read from the socket.
pub fn parse_request(raw: &[u8]) -> Option<Request> {
    let text = String::from_utf8_lossy(raw).to_string();
    let (head, body) = match text.split_once("\r\n\r\n") {
        Some((h, b)) => (h, b.to_string()),
        None => (text.as_str(), String::new()),
    };
    let mut lines = head.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut token = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("x-orcon-token") {
                token = Some(v.trim().to_string());
            }
        }
    }
    Some(Request {
        method,
        path,
        token,
        body,
    })
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

fn respond(stream: &mut TcpStream, status: u16, content_type: &str, body: &str) {
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        404 => "Not Found",
        502 => "Bad Gateway",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn json_response(stream: &mut TcpStream, status: u16, value: &Value) {
    respond(stream, status, "application/json", &value.to_string());
}

const DASHBOARD: &str = r##"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<title>OrCon</title>
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
body{font-family:system-ui,sans-serif;margin:2rem auto;max-width:760px;padding:0 1rem;background:#111;color:#eee}
code{background:#222;padding:.1em .3em;border-radius:4px}
#status{background:#1a1a1a;border:1px solid #333;border-radius:8px;padding:1rem;white-space:pre-wrap;font-size:.9em}
textarea{width:100%;height:5rem;background:#1a1a1a;color:#eee;border:1px solid #333;border-radius:8px}
button{background:#2563eb;color:#fff;border:0;border-radius:6px;padding:.5rem 1rem;cursor:pointer}
#reply{background:#1a1a1a;border:1px solid #333;border-radius:8px;padding:1rem;white-space:pre-wrap;margin-top:1rem}
#xray{background:#1a1a1a;border:1px solid #333;border-radius:8px;padding:1rem;font-size:.92em}
.cat{color:#7dd3fc;font-weight:600}
.ramrow{font-weight:600}
.box{background:#1a1a1a;border:1px solid #333;border-radius:8px;padding:1rem;font-size:.92em}
input,select{background:#1a1a1a;color:#eee;border:1px solid #444;border-radius:6px;padding:.35rem}
button:disabled{opacity:.5;cursor:wait}
nav a{color:#7dd3fc;margin-right:.8rem}
.small{font-size:.85em;color:#999}
.dot{display:inline-block;width:11px;height:11px;border-radius:50%;background:#666;margin-right:7px;vertical-align:middle}
.dot-on{background:#22c55e;box-shadow:0 0 8px #22c55e}
</style></head><body>
<h1>OrCon</h1>
<p>Orchestrator / constructor admin for your local LLM rig.</p>
<nav><a href="#status-sec">Status</a><a href="#xray-sec">X-Ray</a><a href="#memory-sec">Memory bank</a><a href="#chat-sec">Chat</a></nav>
<h2 id="status-sec">Rig status</h2>
<div id="status">loading…</div>
<h2 id="xray-sec">X-Ray — behind the curtain</h2>
<div id="xray">loading…</div>
<p class="small">Auto-refreshes every 5s: LLM instances, agent runtimes (Hermes/OpenClaw), rig apps, local servers + ports, launch agents, cron. Identical processes are grouped (×N).</p>
<h2 id="memory-sec">Memory bank</h2>
<div id="meminfo" class="box">loading…</div>
<p><textarea id="facttext" placeholder="Remember this… (stored in ~/.orcon/memory/facts.md)"></textarea></p>
<p><button id="rememberbtn">Remember</button>
<input id="recallq" size="34" placeholder="Search memory bank…">
<button id="recallbtn">Recall</button></p>
<div id="recallout" class="box" style="display:none"></div>
<h2 id="chat-sec">Chat</h2>
<p><span id="modeldot" class="dot" title="not loaded"></span><label>Model: <select id="model"><option value="">Rig default (loading below…)</option></select></label>
<button id="loadbtn">Load selected model</button> <span id="modelstate" class="small"></span></p>
<p class="small" id="loadnote">“No model loaded” is normal: Ollama loads a model on first chat and unloads it after ~5 min idle. Blank model = rig default. Use Load to warm a model now (cold start can take a while).</p>
<p><label>Session (saved automatically — clear field for ephemeral): <input id="session" size="24" value="dashboard" placeholder="e.g. rig-work"></label></p>
<textarea id="prompt" placeholder="Ask the local model…"></textarea>
<p><button id="send">Send</button></p>
<div id="reply"></div>
<script>
const token = new URLSearchParams(location.search).get("token") || "";
let lastStatus = null;
function loadedNames(j){ return (j.loaded||[]).map(s=>String(s).split(" (")[0].trim()); }
function updateModelDot(){
  const sel = document.getElementById("model");
  const dot = document.getElementById("modeldot");
  const state = document.getElementById("modelstate");
  if(!sel || !dot || !state || !lastStatus) return;
  const names = loadedNames(lastStatus);
  const selected = sel.value || lastStatus.default_model || "";
  const on = selected !== "" && names.includes(selected);
  dot.className = "dot" + (on ? " dot-on" : "");
  dot.title = on ? `loaded: ${selected}` : "not loaded";
  state.textContent = !selected ? "" : on
    ? `connected — ${selected} loaded`
    : `not loaded — Load or first chat will start ${selected}`;
  state.style.color = on ? "#4ade80" : "";
}
async function load(){
  try{
    const r = await fetch("/api/status",{headers: token?{"x-orcon-token":token}:{}});
    const j = await r.json();
    const lines = (j.endpoints||[]).map(e=>`${e.ok?"OK  ":"DOWN"} ${e.name} (${e.kind}) ${e.base_url} — ${e.detail}`);
    lines.push(`models: ${(j.models||[]).length}, loaded: ${(j.loaded||[]).join(", ")||"none (first chat or Load will start one)"}`);
    lastStatus = j;
    const anyLoaded = (j.loaded||[]).length > 0;
    document.getElementById("status").innerHTML = `<span class="dot${anyLoaded?" dot-on":""}" title="${anyLoaded?"a model is loaded":"no model loaded"}"></span>` + esc(lines.join("\n"));
    const sel = document.getElementById("model");
    const cur = sel.value;
    sel.innerHTML = `<option value="">Rig default: ${esc(j.default_model||"(first listed)")}</option>` +
      (j.models||[]).map(m=>`<option value="${esc(m)}">${esc(m)}</option>`).join("");
    if([...sel.options].some(o=>o.value===cur)) sel.value = cur;
    updateModelDot();
  }catch(e){ document.getElementById("status").textContent = "status failed: "+e; }
}
document.getElementById("loadbtn").onclick = async ()=>{
  const btn = document.getElementById("loadbtn");
  const sendBtn = document.getElementById("send");
  const note = document.getElementById("loadnote");
  const model = document.getElementById("model").value.trim();
  btn.disabled = true;
  sendBtn.disabled = true; // avoid racing the model load with a chat request
  note.textContent = "Loading model… cold start can take a while (the rest of the page stays live).";
  try{
    const r = await fetch("/api/load",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})},
      body: JSON.stringify({model: model||null})});
    const j = await r.json();
    note.textContent = r.ok ? `Loaded ${j.model} — chat away.` : ("load failed: "+(j.error||r.status)+" — pick a smaller model from the dropdown (see doctor --fit).");
  }catch(e){ note.textContent = "load failed: "+e; }
  btn.disabled = false;
  sendBtn.disabled = false;
  load();
};
document.getElementById("send").onclick = async ()=>{
  const btn = document.getElementById("send");
  const out = document.getElementById("reply");
  const session = document.getElementById("session").value.trim();
  btn.disabled = true;
  out.textContent = "Waiting for the model… (first use loads it — cold start can take a minute; the rest of the page stays live)";
  const model = document.getElementById("model").value.trim();
  const content = document.getElementById("prompt").value;
  try{
    const r = await fetch("/api/chat",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})},
      body: JSON.stringify({model: model||null, session: session, messages:[{role:"user",content}]})});
    const j = await r.json();
    out.textContent = r.ok ? j.reply + (j.session ? `\n\n(saved to memory session "${j.session}")` : "") : ("error: "+(j.error||r.status));
  }catch(e){ out.textContent = "error: "+e; }
  btn.disabled = false;
  load();
};
function esc(s){return String(s).replace(/[&<>"']/g,c=>({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"}[c]));}
async function loadXray(){
  const el = document.getElementById("xray");
  try{
    const r = await fetch("/api/xray",{headers: token?{"x-orcon-token":token}:{}});
    const j = await r.json();
    let h = "";
    if(j.ram){
      const pct = Math.round(j.ram.resident_gb/j.ram.total_gb*100);
      h += `<p class="ramrow">RAM ${j.ram.resident_gb.toFixed(1)}GB resident of ${j.ram.total_gb.toFixed(1)}GB (${pct}%) · ≈${j.ram.available_gb.toFixed(1)}GB available · swap ${j.ram.swap_used_gb.toFixed(2)}GB</p>`;
      h += `<div style="background:#222;height:10px;border-radius:5px;margin-bottom:.5rem"><div style="background:#2563eb;height:10px;border-radius:5px;width:${pct}%"></div></div>`;
    }
    if(j.loaded_models && j.loaded_models.length){
      h += `<p><span class="dot dot-on"></span><span class="cat">Loaded models (connected)</span></p>`;
      j.loaded_models.forEach(m=>{ h += `<div>● ${esc(m.name)} (${esc(m.endpoint)})${m.size_gb?" — "+m.size_gb.toFixed(1)+"GB":""}</div>`; });
    }
    const cats = {};
    (j.processes||[]).forEach(p=>{(cats[p.category]=cats[p.category]||[]).push(p);});
    for(const cat of Object.keys(cats)){
      h += `<p><span class="cat">${esc(cat)}</span></p>`;
      const groups = {};
      cats[cat].forEach(p=>{
        const g = groups[p.label] || (groups[p.label] = {label:p.label, count:0, rss:0, cpu:0, ports:new Set(), firstPid:p.pid});
        g.count++; g.rss += p.rss_gb; g.cpu = Math.max(g.cpu, p.cpu_pct);
        (p.ports||[]).forEach(x=>g.ports.add(x));
      });
      Object.values(groups).sort((a,b)=>b.rss-a.rss).forEach(g=>{
        const ports = g.ports.size ? " · :"+[...g.ports].sort((a,b)=>a-b).join(", :") : "";
        const n = g.count>1 ? ` ×${g.count}` : "";
        h += `<div>● ${esc(g.label)}${n} — ${g.rss.toFixed(2)}GB total · ${g.cpu.toFixed(1)}%cpu max · pid ${g.firstPid}…${ports}</div>`;
      });
    }
    if(j.agents&&j.agents.length){
      h += `<p><span class="cat">Launch agents</span></p>`;
      j.agents.forEach(a=>{
        const extra = a.pid ? " pid "+a.pid : (a.last_exit!==null&&a.last_exit!==undefined ? " exit "+a.last_exit : "");
        h += `<div>${a.state==="running"?"●":"○"} ${esc(a.label)} — ${esc(a.state)}${extra}</div>`;
      });
    }
    el.innerHTML = h;
  }catch(e){ el.textContent = "xray failed: "+e; }
}
async function loadMemory(){
  const el = document.getElementById("meminfo");
  try{
    const r = await fetch("/api/memory",{headers: token?{"x-orcon-token":token}:{}});
    const j = await r.json();
    let h = `<p><span class="cat">Bank:</span> ${esc(j.root)} — ${j.tasks_total||0} task(s), ${j.facts_total} fact(s), ${(j.sessions||[]).length} session(s)</p>`;
    if(j.tasks_recent && j.tasks_recent.length){
      h += `<p><span class="cat">Task memory (auto-distilled bullets)</span></p>` + j.tasks_recent.map(t=>{
        const rows = (t.results||[]).slice(0,3).map(r=>`<div>&nbsp;&nbsp;- ${esc(r)}</div>`).join("");
        const acts = (t.actions||[]).map(a=>`<div>&nbsp;&nbsp;action: ${esc(a)}</div>`).join("");
        const links = (t.links||[]).map(l=>`<div>&nbsp;&nbsp;link: ${esc(l)}</div>`).join("");
        const builds = (t.builds||[]).map(b=>`<div>&nbsp;&nbsp;build: ${esc(b)}</div>`).join("");
        return `<div><b>#${t.idx} ${esc(t.title)}</b>${rows}${acts}${links}${builds}</div>`;
      }).join("");
    }
    if(j.facts_recent && j.facts_recent.length){
      h += `<p><span class="cat">Recent facts</span></p>` + j.facts_recent.map(f=>`<div>• ${esc(f)}</div>`).join("");
    } else if(!j.tasks_recent || !j.tasks_recent.length) {
      h += `<p>Empty — chats save automatically as task entries; use Remember below for quick facts.</p>`;
    }
    if(j.sessions && j.sessions.length){
      h += `<p><span class="cat">Saved chat sessions</span></p>` + j.sessions.map(s=>`<div>● ${esc(s.name)} — ${s.messages} messages · ${esc(s.updated)}</div>`).join("");
    }
    el.innerHTML = h;
  }catch(e){ el.textContent = "memory failed: "+e; }
}
document.getElementById("rememberbtn").onclick = async ()=>{
  const text = document.getElementById("facttext").value.trim();
  if(!text) return;
  try{
    const r = await fetch("/api/remember",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})},
      body: JSON.stringify({text})});
    const j = await r.json();
    if(r.ok){ document.getElementById("facttext").value=""; loadMemory(); }
    else alert("remember failed: "+(j.error||r.status));
  }catch(e){ alert("remember failed: "+e); }
};
document.getElementById("recallbtn").onclick = async ()=>{
  const out = document.getElementById("recallout");
  const q = document.getElementById("recallq").value.trim();
  out.style.display = "block"; out.textContent = "searching…";
  try{
    const r = await fetch("/api/recall",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})},
      body: JSON.stringify({query:q||null})});
    const j = await r.json();
    out.innerHTML = (j.hits&&j.hits.length)
      ? j.hits.map(h=>`<div>• [${esc(h.source)}] ${esc(h.line)}</div>`).join("")
      : "(no matches in the memory bank)";
  }catch(e){ out.textContent = "recall failed: "+e; }
};
document.getElementById("model").addEventListener("change", updateModelDot);
load();
loadXray();
loadMemory();
setInterval(()=>{ load(); loadXray(); loadMemory(); }, 5000);
</script>
</body></html>"##;

/// Persistence-by-default for API/dashboard chat: a missing or null
/// `session` means the `dashboard` session; an explicit empty string is
/// the ephemeral opt-out.
fn resolve_api_session(value: &Value) -> Option<String> {
    match value.get("session") {
        None | Some(Value::Null) => Some(crate::memory::DEFAULT_API_SESSION.to_string()),
        Some(v) => match v.as_str() {
            Some("") => None,
            Some(s) => Some(s.to_string()),
            None => Some(crate::memory::DEFAULT_API_SESSION.to_string()),
        },
    }
}

fn handle(stream: &mut TcpStream, cfg: &Config, token: Option<&str>) {
    // Read request: headers then Content-Length body (cap 1 MiB total).
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    let mut header_end: Option<usize> = None;
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > 1024 * 1024 {
                    break;
                }
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = Some(pos + 4);
                    // Stop once the declared body has arrived.
                    let head = String::from_utf8_lossy(&raw[..pos]).to_string();
                    let mut want = 0usize;
                    for line in head.lines() {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                want = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if raw.len() >= pos + 4 + want {
                        break;
                    }
                }
            }
            Err(_) => return,
        }
    }
    let _ = header_end;
    let Some(req) = parse_request(&raw) else {
        json_response(stream, 404, &json!({"error": "bad request"}));
        return;
    };
    let rig = Rig { cfg };
    let path = req.path.split('?').next().unwrap_or("/").to_string();

    let needs_auth = token.is_some() && path != "/healthz";
    if needs_auth && req.token.as_deref() != token {
        json_response(
            stream,
            401,
            &json!({"error": "token required (x-orcon-token header)"}),
        );
        return;
    }

    match (req.method.as_str(), path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            respond(stream, 200, "text/html; charset=utf-8", DASHBOARD)
        }
        ("GET", "/healthz") => json_response(
            stream,
            200,
            &json!({"ok": true, "service": "orcon", "version": env!("CARGO_PKG_VERSION")}),
        ),
        ("GET", "/api/status") => {
            let endpoints = rig.health_all();
            let models = rig.all_models();
            json_response(
                stream,
                200,
                &json!({
                    "ok": endpoints.iter().any(|e| e.ok),
                    "endpoints": endpoints,
                    "models": models.iter().map(|m| m.name.clone()).collect::<Vec<_>>(),
                    "loaded": rig.loaded_all(),
                    "default_endpoint": cfg.default_endpoint,
                    "default_model": cfg.default_model,
                }),
            );
        }
        ("GET", "/api/models") => {
            let models = rig.all_models();
            json_response(
                stream,
                200,
                &json!({
                    "models": models.iter().map(|m| json!({
                        "name": m.name, "endpoint": m.endpoint, "size_bytes": m.size_bytes
                    })).collect::<Vec<_>>()
                }),
            );
        }
        ("POST", "/api/chat") => {
            let parsed: Result<Value, _> = serde_json::from_str(&req.body);
            let value = match parsed {
                Ok(v) => v,
                Err(e) => {
                    json_response(
                        stream,
                        502,
                        &json!({"error": format!("invalid JSON body: {e}")}),
                    );
                    return;
                }
            };
            let model = value
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty());
            let endpoint = value
                .get("endpoint")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty());
            let session_name = resolve_api_session(&value);
            let bank = crate::memory::Bank::new();
            let mut history: Vec<ChatMsg> = Vec::new();
            if let Some(name) = &session_name {
                match bank.load_session(name) {
                    Ok(Some(msgs)) => history = msgs,
                    Ok(None) => {}
                    Err(e) => {
                        json_response(stream, 502, &json!({"error": e}));
                        return;
                    }
                }
            }
            let mut new_messages: Vec<ChatMsg> = Vec::new();
            if let Some(arr) = value.get("messages").and_then(Value::as_array) {
                for m in arr {
                    let role = m
                        .get("role")
                        .and_then(Value::as_str)
                        .unwrap_or("user")
                        .to_string();
                    let content = m
                        .get("content")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    new_messages.push(ChatMsg { role, content });
                }
            }
            if new_messages.is_empty() {
                json_response(stream, 502, &json!({"error": "messages array is empty"}));
                return;
            }
            let mut messages = history.clone();
            messages.extend(new_messages.iter().cloned());
            match rig.chat(endpoint.as_deref(), model.as_deref(), &messages) {
                Ok((ep_name, model_name, reply)) => {
                    if let Some(name) = &session_name {
                        let user_text = new_messages
                            .last()
                            .map(|m| m.content.clone())
                            .unwrap_or_default();
                        history.extend(new_messages);
                        history.push(ChatMsg::assistant(reply.clone()));
                        if let Err(e) = bank.save_session(name, &history) {
                            eprintln!("warning: could not persist session {name}: {e}");
                        }
                        // Task-oriented memory: distilled bullet entry per exchange.
                        let draft =
                            crate::memory::distill_exchange(&user_text, &reply, &model_name, name);
                        if let Err(e) = bank.append_task(&draft) {
                            eprintln!("warning: could not save task memory: {e}");
                        }
                    }
                    json_response(
                        stream,
                        200,
                        &json!({"endpoint": ep_name, "model": model_name, "reply": reply, "session": session_name}),
                    )
                }
                Err(e) => json_response(stream, 502, &json!({"error": e})),
            }
        }
        ("POST", "/api/load") => {
            // Warm a model into memory: one tiny chat round-trip. Ollama
            // loads on first request and unloads after ~5 min idle, which
            // is why status can show "loaded: none" minutes later.
            let parsed: Result<Value, _> = serde_json::from_str(&req.body);
            let value = match parsed {
                Ok(v) => v,
                Err(e) => {
                    json_response(
                        stream,
                        502,
                        &json!({"error": format!("invalid JSON body: {e}")}),
                    );
                    return;
                }
            };
            let model = value
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty());
            let endpoint = value
                .get("endpoint")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty());
            match rig.resolve(endpoint.as_deref(), model.as_deref()) {
                Ok((ep, model_name)) => {
                    match rig.client(ep).chat(&model_name, &[ChatMsg::user("ping")]) {
                        Ok(_) => json_response(
                            stream,
                            200,
                            &json!({"endpoint": ep.name, "model": model_name, "loaded": true}),
                        ),
                        Err(e) => json_response(stream, 502, &json!({"error": e})),
                    }
                }
                Err(e) => json_response(stream, 502, &json!({"error": e})),
            }
        }
        ("GET", "/api/memory") => {
            let bank = crate::memory::Bank::new();
            let facts = bank.facts();
            let recent: Vec<String> = facts.iter().rev().take(20).rev().cloned().collect();
            let tasks = bank.tasks();
            let tasks_recent: Vec<Value> = tasks
                .iter()
                .rev()
                .take(5)
                .rev()
                .map(|t| {
                    json!({
                        "idx": t.idx, "ts": t.ts, "title": t.title,
                        "request": t.request, "results": t.results,
                        "actions": t.actions, "links": t.links, "builds": t.builds,
                    })
                })
                .collect();
            json_response(
                stream,
                200,
                &json!({
                    "root": bank.root.display().to_string(),
                    "facts_total": facts.len(),
                    "facts_recent": recent,
                    "tasks_total": tasks.len(),
                    "tasks_recent": tasks_recent,
                    "sessions": bank.list_sessions().iter().map(|s| json!({
                        "name": s.name,
                        "messages": s.messages,
                        "updated": crate::memory::format_ts(s.updated_unix),
                    })).collect::<Vec<_>>(),
                }),
            );
        }
        ("POST", "/api/remember") => {
            let parsed: Result<Value, _> = serde_json::from_str(&req.body);
            let value = match parsed {
                Ok(v) => v,
                Err(e) => {
                    json_response(
                        stream,
                        502,
                        &json!({"error": format!("invalid JSON body: {e}")}),
                    );
                    return;
                }
            };
            let text = value.get("text").and_then(Value::as_str).unwrap_or("");
            let bank = crate::memory::Bank::new();
            match bank.remember(text) {
                Ok(path) => json_response(
                    stream,
                    200,
                    &json!({"ok": true, "path": path.display().to_string()}),
                ),
                Err(e) => json_response(stream, 502, &json!({"error": e})),
            }
        }
        ("POST", "/api/recall") => {
            let parsed: Result<Value, _> = serde_json::from_str(&req.body);
            let value = match parsed {
                Ok(v) => v,
                Err(e) => {
                    json_response(
                        stream,
                        502,
                        &json!({"error": format!("invalid JSON body: {e}")}),
                    );
                    return;
                }
            };
            let query = value
                .get("query")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty());
            let bank = crate::memory::Bank::new();
            let hits = bank.recall(query.as_deref());
            json_response(
                stream,
                200,
                &json!({"hits": hits.iter().map(|h| json!({"source": h.source, "line": h.line, "score": h.score})).collect::<Vec<_>>() }),
            );
        }
        ("GET", "/api/xray") => {
            let snap = crate::xray::collect_snapshot(cfg);
            match serde_json::to_value(&snap) {
                Ok(v) => json_response(stream, 200, &v),
                Err(e) => json_response(
                    stream,
                    502,
                    &json!({"error": format!("xray serialize: {e}")}),
                ),
            }
        }
        _ => json_response(stream, 404, &json!({"error": "not found"})),
    }
}

pub fn serve(cfg: Config, host: &str, port: u16, token: Option<String>) -> Result<(), String> {
    if !is_loopback(host) && token.is_none() {
        return Err(format!(
            "refusing to bind non-loopback {host}:{port} without a token \
             (set ORCON_TOKEN or bind 127.0.0.1) — fail-closed"
        ));
    }
    let listener =
        TcpListener::bind((host, port)).map_err(|e| format!("bind {host}:{port}: {e}"))?;
    println!("OrCon serving on http://{host}:{port}  (Ctrl-C to stop)");
    if token.is_some() {
        println!("token auth on: pass header x-orcon-token (dashboard: ?token=…)");
    }
    let cfg = std::sync::Arc::new(cfg);
    for stream in listener.incoming() {
        match stream {
            Ok(mut s) => {
                let cfg = std::sync::Arc::clone(&cfg);
                let token = token.clone();
                // Thread per connection: a long cold model load in /api/chat
                // must not freeze the dashboard, xray refresh, or healthz.
                std::thread::spawn(move || handle(&mut s, &cfg, token.as_deref()));
            }
            Err(e) => eprintln!("accept error: {e}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_request_fixture() {
        let raw = b"POST /api/chat HTTP/1.1\r\nHost: x\r\nx-orcon-token: sekrit\r\nContent-Length: 2\r\n\r\n{}";
        let req = parse_request(raw).unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/api/chat");
        assert_eq!(req.token.as_deref(), Some("sekrit"));
        assert_eq!(req.body, "{}");
    }

    #[test]
    fn dashboard_has_connected_indicator() {
        // Green-dot loaded indicator (status line + model selector) and the
        // load/memory API wiring must be present in the served dashboard.
        assert!(DASHBOARD.contains("modeldot"));
        assert!(DASHBOARD.contains("dot-on"));
        assert!(DASHBOARD.contains("updateModelDot"));
        assert!(DASHBOARD.contains("/api/load"));
        assert!(DASHBOARD.contains("/api/memory"));
    }

    #[test]
    fn api_session_resolution() {
        use serde_json::json;
        // Missing or null session -> persist to the dashboard default.
        assert_eq!(
            resolve_api_session(&json!({"messages": []})).as_deref(),
            Some(crate::memory::DEFAULT_API_SESSION)
        );
        assert_eq!(
            resolve_api_session(&json!({"session": null})).as_deref(),
            Some(crate::memory::DEFAULT_API_SESSION)
        );
        // Explicit name kept; empty string is the ephemeral opt-out.
        assert_eq!(
            resolve_api_session(&json!({"session": "rig-work"})).as_deref(),
            Some("rig-work")
        );
        assert_eq!(resolve_api_session(&json!({"session": ""})), None);
    }

    #[test]
    fn loopback_detection() {
        assert!(is_loopback("127.0.0.1"));
        assert!(is_loopback("localhost"));
        assert!(!is_loopback("0.0.0.0"));
        assert!(!is_loopback("192.168.1.5"));
    }

    #[test]
    fn non_loopback_without_token_refused() {
        let cfg = Config::defaults();
        let err = serve(cfg, "0.0.0.0", 0, None).unwrap_err();
        assert!(err.contains("refusing to bind"), "{err}");
    }
}
