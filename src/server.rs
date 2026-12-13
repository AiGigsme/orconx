//! `orconx serve`: single-threaded stdlib HTTP admin server.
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
<title>OrConX</title>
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
.ribbon{position:sticky;top:.5rem;z-index:10;background:#1c1c1c;border:1px solid #444;border-radius:10px;padding:.6rem .9rem;display:flex;flex-wrap:wrap;gap:.4rem 1.1rem;align-items:center;box-shadow:0 2px 10px rgba(0,0,0,.5)}
.ribbon button{padding:.3rem .7rem}
</style></head><body>
<h1>OrConX</h1>
<p>X-ray vision for your local AI rig — every model, gateway, daemon and heartbeat, with chat, task memory, and safe stop controls.</p>
<nav><a href="#chat-sec">Chat</a><a href="#xray-sec" data-goto="xray-sec">X-Ray</a><a href="#memory-sec" data-goto="memory-sec">Memory bank</a><a href="#tools-sec" data-goto="tools-sec">Tools</a></nav>
<div class="ribbon" id="ribbon">
<span><span id="ribbon-ep-dot" class="dot"></span><span id="ribbon-ep">endpoint…</span></span>
<span><span id="ribbon-model-dot" class="dot"></span><span id="ribbon-model">no model loaded…</span></span>
<span id="ribbon-ram">RAM …</span>
<button id="dashboardtoggle" type="button">Dashboard ▾</button>
</div>
<h2 id="chat-sec">Chat</h2>
<p><span id="modeldot" class="dot" title="not loaded"></span><label>Model: <select id="model"><option value="">Rig default (loading below…)</option></select></label>
<button id="loadbtn">Load selected model</button> <button id="unloadbtn" type="button">Unload selected model</button> <span id="modelstate" class="small"></span></p>
<p class="small" id="loadnote">“No model loaded” is normal: Ollama loads a model on first chat and unloads it after ~5 min idle. Blank model = rig default. Use Load to warm a model now (cold start can take a while).</p>
<p><label>Session (saved automatically — clear field for ephemeral): <input id="session" size="24" value="dashboard" placeholder="e.g. rig-work"></label></p>
<p><label><input type="checkbox" id="xrayctx" checked> Include X-Ray context in chat (so “xray” means this rig, not medical)</label></p>
<textarea id="prompt" placeholder="Ask the local model…"></textarea>
<p><button id="send">Send</button></p>
<div id="reply"></div>
<div id="dashboardpanel" style="display:none">
<div id="ribbondetails" class="box" style="display:none;margin-top:.5rem"></div>
<details style="margin-top:.5rem"><summary><span class="cat">Quick start — load Ollama + a small reliable model (terminal)</span></summary>
<pre class="box"># 1) Ollama set up and running? (missing? brew install ollama, or curl -fsSL https://ollama.com/install.sh | sh — then run: ollama serve)
ollama --version
# 2) Pull a small reliable model (~5GB, fits most rigs)
ollama pull qwen3:8b
# 3) Point OrConX at your rig (detects endpoints, picks a default model that fits your RAM)
orconx init --force
# 4) Verify fit, then chat (above) or serve anywhere:
orconx doctor --fit 8
orconx chat -m qwen3:8b "hello"
</pre></details>




<h2 id="xray-sec">X-Ray — behind the curtain</h2>
<div id="xray">loading…</div>
<div id="infopanel" class="box" style="display:none;margin-top:.5rem"></div>
<p><button id="reportbtn" type="button">Detailed Report</button> <button id="savereportbtn" type="button">Save report to memory</button> <span id="reportnote" class="small"></span></p>
<pre id="reportout" class="box" style="display:none;white-space:pre-wrap"></pre>
<p class="small">Auto-refreshes every 5s: LLM instances, agent runtimes (Hermes/OpenClaw), rig apps, local servers + ports, launch agents, cron. Identical processes are grouped (×N).</p>
<h2 id="memory-sec">Memory bank</h2>
<div id="meminfo" class="box">loading…</div>
<p><button id="archivenowbtn" type="button">Archive memory bank now</button> <span id="archivenote" class="small"></span></p>
<div id="archivelist"></div>
<p><b>Remember a fact</b> <span class="small">— type it in the big box, then click Remember fact (saved to the memory bank)</span></p>
<p><textarea id="facttext" placeholder="Type a short fact to store here, then click Remember fact below…"></textarea></p>
<p><button id="rememberbtn">Remember fact</button></p>
<p style="margin-top:1rem"><b>Search memory</b> <span class="small">— type in the small box, then click Recall (searches tasks + facts + sessions)</span></p>
<p><input id="recallq" size="34" placeholder="Search memory bank…">
<button id="recallbtn">Recall</button></p>
<div id="recallout" class="box" style="display:none"></div>
<h2 id="tools-sec">Tools — rig apps OrConX can drive</h2>
<div id="toolsinfo" class="box">loading…</div>
<p><label>Path for scan/analyze/launch: <input id="toolpath" size="30" value="~/Downloads"></label></p>
<p><button id="scanbtn" type="button">FileMap: scan path</button> <button id="analyzebtn" type="button">FileMap: analyze path</button> <button id="launchforgeb" type="button">Launch Forge</button> <button id="launchfilemapb" type="button">Launch FileMap</button></p>
<pre id="toolsout" class="box" style="display:none;white-space:pre-wrap"></pre>
</div>
<script>
const token = new URLSearchParams(location.search).get("token") || "";
let lastStatus = null;
let lastXray = null;
let lastMemory = null;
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
function updateRibbon(){
  const epDot = document.getElementById("ribbon-ep-dot");
  const epTxt = document.getElementById("ribbon-ep");
  const mDot = document.getElementById("ribbon-model-dot");
  const mTxt = document.getElementById("ribbon-model");
  const ramEl = document.getElementById("ribbon-ram");
  const det = document.getElementById("ribbondetails");
  if(!epDot || !lastStatus) return;
  const eps = lastStatus.endpoints||[];
  const anyOk = eps.some(e=>e.ok);
  epDot.className = "dot" + (anyOk ? " dot-on" : "");
  epTxt.textContent = eps.length ? eps.map(e=>e.name).join(" + ") : "none";
  const names = loadedNames(lastStatus);
  mDot.className = "dot" + (names.length ? " dot-on" : "");
  mDot.title = names.length ? `loaded: ${names.join(", ")}` : "no model loaded";
  mTxt.textContent = names.length ? names.join(", ") : "none";
  if(lastXray && lastXray.ram){
    const r = lastXray.ram;
    const pct = r.total_gb > 0 ? Math.round(r.resident_gb / r.total_gb * 100) : 0;
    ramEl.textContent = `RAM ${pct}% used`;
    ramEl.style.color = r.available_gb < 4 ? "#fbbf24" : "";
  }
  let d = eps.map(e=>`${e.ok?"● OK":"○ DOWN"} ${esc(e.name)} (${esc(e.kind)}) ${esc(e.base_url)} — ${esc(e.detail)}`).join("<br>");
  d += `<br>models: ${(lastStatus.models||[]).length} · rig default: ${esc(lastStatus.default_model||"-")} · endpoint default: ${esc(lastStatus.default_endpoint||"-")} · loaded: ${esc((lastStatus.loaded||[]).join(", ")||"none")}`;
  if(lastXray && lastXray.ram){
    const r = lastXray.ram;
    d += `<br>RAM: ${r.resident_gb.toFixed(1)}GB resident of ${r.total_gb.toFixed(1)}GB · ≈${r.available_gb.toFixed(1)}GB available · swap ${r.swap_used_gb.toFixed(2)}GB`;
  }
  if(lastXray && lastXray.processes){
    const top = [...lastXray.processes].sort((a,b)=>b.rss_gb-a.rss_gb).slice(0,3);
    if(top.length) d += `<br>Top residents: ${top.map(p=>`${esc(p.label)} ${p.rss_gb.toFixed(1)}GB`).join(" · ")}`;
  }
  if(lastMemory){
    d += `<br>Bank: ${esc(lastMemory.root||"")} — ${lastMemory.tasks_total||0} task(s), ${lastMemory.facts_total||0} fact(s), ${(lastMemory.sessions||[]).length} session(s)`;
    const tr = lastMemory.tasks_recent||[];
    if(tr.length) d += `<br>Latest task: #${tr[tr.length-1].idx} ${esc(tr[tr.length-1].title)}`;
  }
  det.innerHTML = d || "loading…";
}
async function load(){
  try{
    const r = await fetch("/api/status",{headers: token?{"x-orcon-token":token}:{}});
    const j = await r.json();
    lastStatus = j;
    const sel = document.getElementById("model");
    const cur = sel.value;
    sel.innerHTML = `<option value="">Rig default: ${esc(j.default_model||"(first listed)")}</option>` +
      (j.models||[]).map(m=>`<option value="${esc(m)}">${esc(m)}</option>`).join("");
    if([...sel.options].some(o=>o.value===cur)) sel.value = cur;
    updateModelDot();
    updateRibbon();
  }catch(e){ const el=document.getElementById("ribbon-ep"); if(el) el.textContent = "status failed: "+e; }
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
async function unloadModel(model, endpoint, btn){
  const note = document.getElementById("loadnote");
  const sendBtn = document.getElementById("send");
  const loadBtn = document.getElementById("loadbtn");
  if(btn) btn.disabled = true;
  sendBtn.disabled = true; loadBtn.disabled = true;
  if(note) note.textContent = "Unloading…";
  try{
    const r = await fetch("/api/unload",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})},
      body: JSON.stringify({model: model||null, endpoint: endpoint||null})});
    const j = await r.json();
    if(note) note.textContent = r.ok
      ? `Unloaded: ${(j.unloaded||[]).join(", ")||"nothing was loaded"}`
      : "unload failed: "+(j.error||r.status);
  }catch(e){ if(note) note.textContent = "unload failed: "+e; }
  if(btn) btn.disabled = false;
  sendBtn.disabled = false; loadBtn.disabled = false;
  load(); loadXray();
}
document.getElementById("unloadbtn").onclick = ()=>{
  const model = document.getElementById("model").value.trim();
  unloadModel(model||null, null, document.getElementById("unloadbtn"));
};
function showInfo(html){
  const el = document.getElementById("infopanel");
  el.innerHTML = html;
  el.style.display = "block";
  el.scrollIntoView({behavior:"smooth", block:"nearest"});
}
async function agentAction(label, action, btn){
  if(btn) btn.disabled = true;
  try{
    const r = await fetch("/api/agent",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})},
      body: JSON.stringify({label, action})});
    const j = await r.json();
    showInfo(`<p><span class="cat">${esc(action)} agent</span> ${esc(label)} — ${r.ok ? esc(j.output||"done") : esc(j.error||r.status)}</p>`);
  }catch(e){ showInfo(`<p>agent action failed: ${esc(String(e))}</p>`); }
  if(btn) btn.disabled = false;
  loadXray(); load();
}
function showProcInfo(p){
  const g = p.guide || {};
  let h = `<p><span class="cat">ⓘ ${esc(p.label)}</span> · pid ${p.pid} · ${p.rss_gb.toFixed(2)}GB · ${p.cpu_pct.toFixed(1)}%cpu${p.ports&&p.ports.length?" · :"+p.ports.join(", :"):""}${p.started?" · since "+esc(p.started):""}</p>`;
  if(g.what) h += `<p>${esc(g.what)}</p>`;
  if(p.detail) h += `<p class="small">cmd: ${esc(p.detail)}</p>`;
  if(g.stop && g.stop.length){
    h += `<p><span class="cat">How to end it safely</span></p>` + g.stop.map(s=>`<div>• ${esc(s)}</div>`).join("");
  }
  if(g.agent_label){
    const ag = (lastXray?.agents||[]).find(a=>a.label===g.agent_label);
    if(ag) h += ag.state!=="not loaded"
      ? `<p><button data-agent-stop="${esc(g.agent_label)}">Stop agent (${esc(g.agent_label)})</button></p>`
      : `<p><button data-agent-start="${esc(g.agent_label)}">Start agent (${esc(g.agent_label)})</button></p>`;
  }
  if(p.category==="LLM runtime" && lastXray?.loaded_models?.length){
    h += `<p><span class="cat">Loaded models — unload directly:</span></p>` +
      lastXray.loaded_models.map(m=>`<div><span class="dot dot-on"></span>${esc(m.name)} (${esc(m.endpoint)}) <button data-unload="${esc(m.name)}" data-endpoint="${esc(m.endpoint)}">Unload</button></div>`).join("");
  }
  showInfo(h);
}
function showAgentInfo(a){
  let h = `<p><span class="cat">ⓘ ${esc(a.label)}</span> — ${esc(a.state)}${a.pid?" · pid "+a.pid:(a.last_exit!==null&&a.last_exit!==undefined?" · last exit "+a.last_exit:"")}</p>`;
  if(a.guide) h += `<p>${esc(a.guide)}</p>`;
  h += a.state!=="not loaded"
    ? `<p><button data-agent-stop="${esc(a.label)}">Stop agent</button></p>`
    : `<p><button data-agent-start="${esc(a.label)}">Start agent</button></p>`;
  showInfo(h);
}
function onXrayClick(e){
  const stopB = e.target.closest("[data-agent-stop]");
  if(stopB){ agentAction(stopB.dataset.agentStop, "stop", stopB); return; }
  const startB = e.target.closest("[data-agent-start]");
  if(startB){ agentAction(startB.dataset.agentStart, "start", startB); return; }
  const infoB = e.target.closest("[data-info-pid]");
  if(infoB){
    const proc = (lastXray?.processes||[]).find(x=>String(x.pid)===infoB.dataset.infoPid);
    if(proc) showProcInfo(proc);
    return;
  }
  const agInfo = e.target.closest("[data-agent-info]");
  if(agInfo){
    const a = (lastXray?.agents||[]).find(x=>x.label===agInfo.dataset.agentInfo);
    if(a) showAgentInfo(a);
    return;
  }
  const b = e.target.closest("[data-unload]");
  if(b) unloadModel(b.dataset.unload, b.dataset.endpoint||null, b);
}
document.getElementById("xray").addEventListener("click", onXrayClick);
document.getElementById("infopanel").addEventListener("click", onXrayClick);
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
      body: JSON.stringify({model: model||null, session: session, xray_context: document.getElementById("xrayctx").checked, messages:[{role:"user",content}]})});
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
    lastXray = j;
    let h = "";
    if(j.ram){
      const pct = Math.round(j.ram.resident_gb/j.ram.total_gb*100);
      h += `<p class="ramrow">RAM ${j.ram.resident_gb.toFixed(1)}GB resident of ${j.ram.total_gb.toFixed(1)}GB (${pct}%) · ≈${j.ram.available_gb.toFixed(1)}GB available · swap ${j.ram.swap_used_gb.toFixed(2)}GB</p>`;
      h += `<div style="background:#222;height:10px;border-radius:5px;margin-bottom:.5rem"><div style="background:#2563eb;height:10px;border-radius:5px;width:${pct}%"></div></div>`;
    }
    if(j.loaded_models && j.loaded_models.length){
      h += `<p><span class="dot dot-on"></span><span class="cat">Loaded models (connected)</span></p>`;
      j.loaded_models.forEach(m=>{ h += `<div><span class="dot dot-on"></span>${esc(m.name)} (${esc(m.endpoint)})${m.size_gb?" — "+m.size_gb.toFixed(1)+"GB":""} <button data-unload="${esc(m.name)}" data-endpoint="${esc(m.endpoint)}" style="font-size:.75em;padding:.1rem .45rem">Unload</button></div>`; });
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
        h += `<div><span class="dot dot-on"></span>${esc(g.label)}${n} — ${g.rss.toFixed(2)}GB total · ${g.cpu.toFixed(1)}%cpu max · pid ${g.firstPid}…${ports} <button data-info-pid="${g.firstPid}" title="What is this? How do I stop it safely?" style="font-size:.75em;padding:.1rem .45rem">ⓘ</button></div>`;
      });
    }
    if(j.agents&&j.agents.length){
      h += `<p><span class="cat">Launch agents</span></p>`;
      j.agents.forEach(a=>{
        const extra = a.pid ? " pid "+a.pid : (a.last_exit!==null&&a.last_exit!==undefined ? " exit "+a.last_exit : "");
        const actBtn = a.state!=="not loaded"
          ? `<button data-agent-stop="${esc(a.label)}" style="font-size:.75em;padding:.1rem .45rem">Stop</button>`
          : `<button data-agent-start="${esc(a.label)}" style="font-size:.75em;padding:.1rem .45rem">Start</button>`;
        h += `<div><span class="dot${a.state==="running"?" dot-on":""}"></span>${esc(a.label)} — ${esc(a.state)}${extra} ${actBtn} <button data-agent-info="${esc(a.label)}" title="What is this agent?" style="font-size:.75em;padding:.1rem .45rem">ⓘ</button></div>`;
      });
    }
    el.innerHTML = h;
    updateRibbon();
  }catch(e){ el.textContent = "xray failed: "+e; }
}
document.getElementById("reportbtn").onclick = async ()=>{
  const out = document.getElementById("reportout");
  out.style.display = "block"; out.textContent = "generating detailed report…";
  try{
    const r = await fetch("/api/report",{headers: token?{"x-orcon-token":token}:{}});
    out.textContent = r.ok ? await r.text() : "report failed: "+r.status;
  }catch(e){ out.textContent = "report failed: "+e; }
};
document.getElementById("savereportbtn").onclick = async ()=>{
  const note = document.getElementById("reportnote");
  note.textContent = "saving…";
  try{
    const r = await fetch("/api/report/save",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})}, body:"{}"});
    const j = await r.json();
    note.textContent = r.ok ? `saved: ${j.path} (task #${j.task_idx})` : "save failed: "+(j.error||r.status);
    if(r.ok) loadMemory();
  }catch(e){ note.textContent = "save failed: "+e; }
};
async function loadTools(){
  const el = document.getElementById("toolsinfo");
  if(!el) return;
  try{
    const r = await fetch("/api/tools",{headers: token?{"x-orcon-token":token}:{}});
    const j = await r.json();
    el.innerHTML = (j.tools||[]).map(t=>{
      const dot = t.running>0 ? "dot dot-on" : "dot";
      const mark = t.found
        ? `<span style="color:#4ade80" title="installed">✓</span>`
        : `<span style="color:#f87171" title="not installed">✗</span>`;
      const bin = t.found
        ? esc(t.binary||"")
        : `not installed — <a href="${esc(t.repo)}" target="_blank" rel="noopener">${esc(t.repo)}</a> (${esc(t.hint)})`;
      const run = t.running>0 ? ` · running ×${t.running}${t.ports&&t.ports.length?" :"+t.ports.join(", :"):""}` : "";
      return `<div><span class="${dot}"></span>${mark} <b>${esc(t.label)}</b> (${esc(t.name)}) — ${bin}${run}</div>`;
    }).join("") || "no tools registered";
  }catch(e){ el.textContent = "tools failed: "+e; }
}
async function runTool(tool, btn){
  const out = document.getElementById("toolsout");
  const path = document.getElementById("toolpath").value.trim();
  out.style.display = "block"; out.textContent = `running ${tool} on ${path}…`;
  if(btn) btn.disabled = true;
  try{
    const r = await fetch("/api/tools/run",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})},
      body: JSON.stringify({tool, path})});
    const j = await r.json();
    out.textContent = r.ok ? (j.output||"") + `\n[exit ${j.exit_code}${j.truncated?" · truncated":""}]` : "error: "+(j.error||r.status);
  }catch(e){ out.textContent = "error: "+e; }
  if(btn) btn.disabled = false;
}
async function launchTool(tool, btn){
  const out = document.getElementById("toolsout");
  const path = document.getElementById("toolpath").value.trim();
  out.style.display = "block"; out.textContent = `launching ${tool}…`;
  if(btn) btn.disabled = true;
  try{
    const r = await fetch("/api/tools/launch",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})},
      body: JSON.stringify({tool, path})});
    const j = await r.json();
    out.textContent = r.ok ? `launched ${tool} pid ${j.pid}: ${j.binary}` : "launch failed: "+(j.error||r.status);
  }catch(e){ out.textContent = "launch failed: "+e; }
  if(btn) btn.disabled = false;
  loadTools();
}
document.getElementById("scanbtn").onclick = e=>runTool("filemap-scan", e.target);
document.getElementById("analyzebtn").onclick = e=>runTool("filemap-analyze", e.target);
document.getElementById("launchforgeb").onclick = e=>launchTool("forge", e.target);
document.getElementById("launchfilemapb").onclick = e=>launchTool("filemap", e.target);
async function loadMemory(){
  const el = document.getElementById("meminfo");
  try{
    const r = await fetch("/api/memory",{headers: token?{"x-orcon-token":token}:{}});
    const j = await r.json();
    lastMemory = j;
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
      h += `<p><span class="cat">Saved chat sessions</span></p>` + j.sessions.map(s=>`<div><span class="dot"></span>${esc(s.name)} — ${s.messages} messages · ${esc(s.updated)}</div>`).join("");
    }
    el.innerHTML = h;
    const al = document.getElementById("archivelist");
    if(al){
      al.innerHTML = (j.archives&&j.archives.length)
        ? `<p><span class="cat">Archives</span></p>` + j.archives.map(a=>`<div><span class="dot"></span>${esc(a.id)} — ${esc(a.created)} · ${a.files} file(s) <button data-archive-restore="${esc(a.id)}" style="font-size:.75em;padding:.1rem .45rem">Restore</button></div>`).join("")
        : `<p class="small">No archives yet — Archive now snapshots tasks/facts/sessions/reports.</p>`;
    }
    updateRibbon();
  }catch(e){ el.textContent = "memory failed: "+e; }
}
document.getElementById("archivenowbtn").onclick = async ()=>{
  const note = document.getElementById("archivenote");
  note.textContent = "archiving…";
  try{
    const r = await fetch("/api/archive/create",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})}, body:"{}"});
    const j = await r.json();
    note.textContent = r.ok ? `archived: ${j.id}` : "archive failed: "+(j.error||r.status);
    if(r.ok) loadMemory();
  }catch(e){ note.textContent = "archive failed: "+e; }
};
document.getElementById("archivelist").addEventListener("click", async e=>{
  const b = e.target.closest("[data-archive-restore]");
  if(!b) return;
  if(!confirm("Restore memory bank from archive "+b.dataset.archiveRestore+"? A safety archive of the current bank is created first.")) return;
  const note = document.getElementById("archivenote");
  note.textContent = "restoring…";
  try{
    const r = await fetch("/api/archive/restore",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})},
      body: JSON.stringify({id:b.dataset.archiveRestore})});
    const j = await r.json();
    note.textContent = r.ok ? `restored ${j.restored_files} file(s) from ${j.id}` : "restore failed: "+(j.error||r.status);
    loadMemory(); loadXray();
  }catch(err){ note.textContent = "restore failed: "+err; }
});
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
function setDashboard(open){
  const panel = document.getElementById("dashboardpanel");
  panel.style.display = open ? "block" : "none";
  document.getElementById("dashboardtoggle").textContent = open ? "Dashboard ▴" : "Dashboard ▾";
  if(open) updateRibbon();
}
document.getElementById("dashboardtoggle").onclick = ()=>{
  setDashboard(document.getElementById("dashboardpanel").style.display === "none");
};
document.querySelectorAll("[data-goto]").forEach(a=>{
  a.addEventListener("click", e=>{
    e.preventDefault();
    setDashboard(true);
    document.getElementById(a.dataset.goto)?.scrollIntoView({behavior:"smooth"});
  });
});
document.getElementById("model").addEventListener("change", updateModelDot);
load();
loadXray();
loadMemory();
loadTools();
setInterval(()=>{ load(); loadXray(); loadMemory(); loadTools(); }, 5000);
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
            &json!({"ok": true, "service": "orconx", "version": env!("CARGO_PKG_VERSION")}),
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
            if value
                .get("xray_context")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                let snap = crate::xray::collect_snapshot(cfg);
                messages.insert(0, ChatMsg::system(crate::xray::chat_context(&snap)));
            }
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
                    "archives": bank.list_archives().iter().map(|a| json!({
                        "id": a.id, "label": a.label, "created": a.created, "files": a.files,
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
        ("POST", "/api/unload") => {
            let value: Value = if req.body.trim().is_empty() {
                json!({})
            } else {
                match serde_json::from_str(&req.body) {
                    Ok(v) => v,
                    Err(e) => {
                        json_response(
                            stream,
                            502,
                            &json!({"error": format!("invalid JSON body: {e}")}),
                        );
                        return;
                    }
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
            match rig.unload(endpoint.as_deref(), model.as_deref()) {
                Ok((ep_name, done, errors)) => json_response(
                    stream,
                    200,
                    &json!({"endpoint": ep_name, "unloaded": done, "errors": errors}),
                ),
                Err(e) => json_response(stream, 502, &json!({"error": e})),
            }
        }
        ("POST", "/api/agent") => {
            // Direct launch-agent control (stop/start), allowlisted to the
            // agents X-Ray found — never arbitrary commands.
            let value: Value = if req.body.trim().is_empty() {
                json!({})
            } else {
                match serde_json::from_str(&req.body) {
                    Ok(v) => v,
                    Err(e) => {
                        json_response(
                            stream,
                            502,
                            &json!({"error": format!("invalid JSON body: {e}")}),
                        );
                        return;
                    }
                }
            };
            let label = value.get("label").and_then(Value::as_str).unwrap_or("");
            let action = value.get("action").and_then(Value::as_str).unwrap_or("");
            match crate::xray::agent_action(label, action) {
                Ok(msg) => json_response(
                    stream,
                    200,
                    &json!({"label": label, "action": action, "output": msg}),
                ),
                Err(e) => json_response(stream, 502, &json!({"error": e})),
            }
        }
        ("GET", "/api/report") => {
            let snap = crate::xray::collect_snapshot(cfg);
            let bank = crate::memory::Bank::new();
            let (_, facts, sessions, tasks, _archives) = bank.status();
            let report = crate::xray::render_report(&snap, (facts, sessions, tasks));
            respond(stream, 200, "text/markdown; charset=utf-8", &report);
        }
        ("POST", "/api/report/save") => {
            let snap = crate::xray::collect_snapshot(cfg);
            let bank = crate::memory::Bank::new();
            let (_, facts, sessions, tasks, _archives) = bank.status();
            let report = crate::xray::render_report(&snap, (facts, sessions, tasks));
            match bank.save_report(&report) {
                Ok(path) => {
                    let draft = crate::memory::TaskDraft {
                        title: format!("X-Ray detailed report — {}", snap.generated_at),
                        request: "Detailed X-Ray report (generated from live snapshot, no LLM)"
                            .to_string(),
                        results: crate::xray::report_bullets(&snap),
                        actions: vec![format!("report saved: {}", path.display())],
                        links: Vec::new(),
                        builds: Vec::new(),
                        meta: "source report · model none".to_string(),
                    };
                    match bank.append_task(&draft) {
                        Ok(idx) => json_response(
                            stream,
                            200,
                            &json!({"path": path.display().to_string(), "task_idx": idx}),
                        ),
                        Err(e) => json_response(stream, 502, &json!({"error": e})),
                    }
                }
                Err(e) => json_response(stream, 502, &json!({"error": e})),
            }
        }
        ("POST", "/api/archive/create") => {
            let value: Value = if req.body.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}))
            };
            let label = value
                .get("label")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty());
            let bank = crate::memory::Bank::new();
            match bank.create_archive(label.as_deref()) {
                Ok(path) => json_response(
                    stream,
                    200,
                    &json!({"path": path.display().to_string(), "id": path.file_name().unwrap_or_default().to_string_lossy().to_string()}),
                ),
                Err(e) => json_response(stream, 502, &json!({"error": e})),
            }
        }
        ("POST", "/api/archive/restore") => {
            let value: Value = serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
            let id = value.get("id").and_then(Value::as_str).unwrap_or("");
            let bank = crate::memory::Bank::new();
            match bank.restore_archive(id) {
                Ok(n) => json_response(stream, 200, &json!({"id": id, "restored_files": n})),
                Err(e) => json_response(stream, 502, &json!({"error": e})),
            }
        }
        ("GET", "/api/tools") => {
            let table = crate::tools::status_table();
            json_response(
                stream,
                200,
                &json!({"tools": table.iter().map(|t| json!({
                    "name": t.name, "label": t.label, "found": t.found,
                    "binary": t.binary, "repo": t.repo, "hint": t.hint, "running": t.running, "ports": t.ports,
                })).collect::<Vec<_>>() }),
            );
        }
        ("POST", "/api/tools/run") => {
            let value: Value = serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
            let tool = value.get("tool").and_then(Value::as_str).unwrap_or("");
            let raw_path = value
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("~/Downloads");
            let expanded = crate::tools::expand_tilde(raw_path);
            if !matches!(tool, "filemap-scan" | "filemap-analyze") {
                json_response(
                    stream,
                    502,
                    &json!({"error": format!("unknown tool run '{tool}' (filemap-scan|filemap-analyze)")}),
                );
                return;
            }
            if !expanded.exists() {
                json_response(
                    stream,
                    502,
                    &json!({"error": format!("path not found: {}", expanded.display())}),
                );
                return;
            }
            let Some((_, bin)) = crate::tools::find_tool_binary("filemap") else {
                json_response(
                    stream,
                    502,
                    &json!({"error": "filemap binary not found — build it in ~/filemap (cargo build --release)"}),
                );
                return;
            };
            let mut a: Vec<String> = if tool == "filemap-scan" {
                vec![
                    "--self-test-scan".to_string(),
                    expanded.to_string_lossy().to_string(),
                ]
            } else {
                vec![
                    "--analyze".to_string(),
                    expanded.to_string_lossy().to_string(),
                ]
            };
            if tool == "filemap-scan" {
                if let Some(d) = value.get("depth").and_then(Value::as_u64) {
                    a.push(d.to_string());
                }
            } else if let Some(mb) = value.get("min_mb").and_then(Value::as_u64) {
                a.push(mb.to_string());
            }
            match crate::tools::run_capture(&bin, &a) {
                Ok((code, output, truncated)) => json_response(
                    stream,
                    200,
                    &json!({"tool": tool, "exit_code": code, "output": output, "truncated": truncated}),
                ),
                Err(e) => json_response(stream, 502, &json!({"error": e})),
            }
        }
        ("POST", "/api/tools/launch") => {
            let value: Value = serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
            let tool = value.get("tool").and_then(Value::as_str).unwrap_or("");
            if !matches!(tool, "forge" | "filemap") {
                json_response(
                    stream,
                    502,
                    &json!({"error": format!("launch supports forge|filemap (got '{tool}')")}),
                );
                return;
            }
            let raw_path = value
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_string);
            let mut a: Vec<String> = Vec::new();
            if let Some(p) = &raw_path {
                if !p.trim().is_empty() {
                    let expanded = crate::tools::expand_tilde(p);
                    if !expanded.exists() {
                        json_response(
                            stream,
                            502,
                            &json!({"error": format!("path not found: {}", expanded.display())}),
                        );
                        return;
                    }
                    a.push(expanded.to_string_lossy().to_string());
                }
            }
            let Some((_, bin)) = crate::tools::find_tool_binary(tool) else {
                json_response(
                    stream,
                    502,
                    &json!({"error": format!("{tool} binary not found")}),
                );
                return;
            };
            match crate::tools::launch_detached(&bin, &a) {
                Ok(pid) => json_response(
                    stream,
                    200,
                    &json!({"tool": tool, "pid": pid, "binary": bin.display().to_string()}),
                ),
                Err(e) => json_response(stream, 502, &json!({"error": e})),
            }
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
    println!("OrConX serving on http://{host}:{port}  (Ctrl-C to stop)");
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
        assert!(DASHBOARD.contains("unloadbtn"));
        assert!(DASHBOARD.contains("/api/unload"));
        assert!(DASHBOARD.contains("data-unload"));
        assert!(DASHBOARD.contains("/api/tools/run"));
        assert!(DASHBOARD.contains("Archive memory bank now"));
        assert!(DASHBOARD.contains("data-archive-restore"));
        assert!(DASHBOARD.contains("not installed —"));
        // Memory fields are labeled as two separate actions (big box = remember, small box = recall).
        assert!(DASHBOARD.contains("Remember a fact"));
        assert!(DASHBOARD.contains("Search memory"));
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
    fn dashboard_layout_chat_first_with_ribbon() {
        // Chat-first layout: sticky ribbon at top, Chat section before X-Ray.
        assert!(DASHBOARD.contains("id=\"ribbon\""));
        assert!(DASHBOARD.contains("dashboardtoggle"));
        assert!(DASHBOARD.contains("id=\"dashboardpanel\""));
        assert!(DASHBOARD.contains("ribbondetails"));
        assert!(DASHBOARD.contains("updateRibbon"));
        let ribbon = DASHBOARD.find("id=\"ribbon\"").unwrap();
        let chat = DASHBOARD.find("id=\"chat-sec\"").unwrap();
        let panel = DASHBOARD.find("id=\"dashboardpanel\"").unwrap();
        let xray = DASHBOARD.find("id=\"xray-sec\"").unwrap();
        assert!(
            ribbon < chat && chat < panel && panel < xray,
            "expected ribbon < chat < dashboardpanel < xray (details rolled up)"
        );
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
