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

const DASHBOARD: &str = r#"<!DOCTYPE html>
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
</style></head><body>
<h1>OrCon</h1>
<p>Orchestrator / constructor admin for your local LLM rig.</p>
<h2>Rig status</h2>
<div id="status">loading…</div>
<h2>X-Ray — behind the curtain</h2>
<div id="xray">loading…</div>
<p style="font-size:.85em;color:#999">Auto-refreshes every 5s: LLM instances, agent runtimes (Hermes/OpenClaw), rig apps, local servers + ports, launch agents, cron.</p>
<h2>Chat</h2>
<p><label>Model (blank = rig default): <input id="model" size="28"></label></p>
<textarea id="prompt" placeholder="Ask the local model…"></textarea>
<p><button id="send">Send</button></p>
<div id="reply"></div>
<script>
const token = new URLSearchParams(location.search).get("token") || "";
async function load(){
  try{
    const r = await fetch("/api/status",{headers: token?{"x-orcon-token":token}:{}});
    const j = await r.json();
    const lines = (j.endpoints||[]).map(e=>`${e.ok?"OK  ":"DOWN"} ${e.name} (${e.kind}) ${e.base_url} — ${e.detail}`);
    lines.push(`models: ${(j.models||[]).length}, loaded: ${(j.loaded||[]).join(", ")||"none"}`);
    document.getElementById("status").textContent = lines.join("\n");
  }catch(e){ document.getElementById("status").textContent = "status failed: "+e; }
}
document.getElementById("send").onclick = async ()=>{
  const out = document.getElementById("reply"); out.textContent = "thinking…";
  const model = document.getElementById("model").value.trim();
  const content = document.getElementById("prompt").value;
  try{
    const r = await fetch("/api/chat",{method:"POST",
      headers:{"Content-Type":"application/json", ...(token?{"x-orcon-token":token}:{})},
      body: JSON.stringify({model: model||null, messages:[{role:"user",content}]})});
    const j = await r.json();
    out.textContent = r.ok ? j.reply : ("error: "+(j.error||r.status));
  }catch(e){ out.textContent = "error: "+e; }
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
    const cats = {};
    (j.processes||[]).forEach(p=>{(cats[p.category]=cats[p.category]||[]).push(p);});
    for(const cat of Object.keys(cats)){
      h += `<p><span class="cat">${esc(cat)}</span></p>`;
      cats[cat].forEach(p=>{
        const ports = (p.ports&&p.ports.length) ? " · :"+p.ports.join(", :") : "";
        h += `<div>● ${esc(p.label)} — ${p.rss_gb.toFixed(2)}GB · ${p.cpu_pct.toFixed(1)}%cpu · pid ${p.pid}${ports}</div>`;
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
load();
loadXray();
setInterval(loadXray, 5000);
</script>
</body></html>"#;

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
                .map(str::to_string);
            let endpoint = value
                .get("endpoint")
                .and_then(Value::as_str)
                .map(str::to_string);
            let mut messages: Vec<ChatMsg> = Vec::new();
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
                    messages.push(ChatMsg { role, content });
                }
            }
            if messages.is_empty() {
                json_response(stream, 502, &json!({"error": "messages array is empty"}));
                return;
            }
            match rig.chat(endpoint.as_deref(), model.as_deref(), &messages) {
                Ok((ep_name, model_name, reply)) => json_response(
                    stream,
                    200,
                    &json!({"endpoint": ep_name, "model": model_name, "reply": reply}),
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
    println!("OrCon serving on http://{host}:{port}  (Ctrl-C to stop)");
    if token.is_some() {
        println!("token auth on: pass header x-orcon-token (dashboard: ?token=…)");
    }
    for stream in listener.incoming() {
        match stream {
            Ok(mut s) => handle(&mut s, &cfg, token.as_deref()),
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
