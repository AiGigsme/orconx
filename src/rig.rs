//! Endpoint clients (Ollama native + OpenAI-compatible) behind one rig
//! facade: health, model listing, loaded models, and chat.

use crate::config::{Config, Endpoint, Kind};
use crate::http;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

type ParsedModels = Result<Vec<(String, Option<u64>)>, String>;
type ModelsParser = fn(&str) -> ParsedModels;

const TIMEOUT: Duration = Duration::from_secs(120);
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMsg {
    pub role: String,
    pub content: String,
}

impl ChatMsg {
    pub fn user(content: impl Into<String>) -> Self {
        ChatMsg {
            role: "user".to_string(),
            content: content.into(),
        }
    }
    pub fn system(content: impl Into<String>) -> Self {
        ChatMsg {
            role: "system".to_string(),
            content: content.into(),
        }
    }
    pub fn assistant(content: impl Into<String>) -> Self {
        ChatMsg {
            role: "assistant".to_string(),
            content: content.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelInfo {
    pub name: String,
    pub endpoint: String,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EndpointHealth {
    pub name: String,
    pub kind: String,
    pub base_url: String,
    pub ok: bool,
    pub detail: String,
}

fn auth_headers(ep: &Endpoint) -> Vec<(String, String)> {
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    if let Some(env_name) = &ep.api_key_env {
        if let Ok(key) = std::env::var(env_name) {
            if !key.is_empty() {
                headers.push(("Authorization".to_string(), format!("Bearer {key}")));
            }
        }
    }
    headers
}

fn err_snippet(resp: &http::Response) -> String {
    let body = resp.body.trim();
    let body = if body.len() > 300 {
        format!("{}…", &body[..300])
    } else {
        body.to_string()
    };
    format!("HTTP {}: {body}", resp.status)
}

pub fn parse_ollama_tags(body: &str) -> Result<Vec<(String, Option<u64>)>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("parse /api/tags: {e}"))?;
    let mut out = Vec::new();
    if let Some(models) = v.get("models").and_then(Value::as_array) {
        for m in models {
            if let Some(name) = m.get("name").and_then(Value::as_str) {
                out.push((name.to_string(), m.get("size").and_then(Value::as_u64)));
            }
        }
    }
    Ok(out)
}

pub fn parse_openai_models(body: &str) -> Result<Vec<(String, Option<u64>)>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("parse /v1/models: {e}"))?;
    let mut out = Vec::new();
    if let Some(data) = v.get("data").and_then(Value::as_array) {
        for m in data {
            if let Some(id) = m.get("id").and_then(Value::as_str) {
                out.push((id.to_string(), None));
            }
        }
    }
    Ok(out)
}

pub fn parse_ollama_loaded(body: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(models) = v.get("models").and_then(Value::as_array) {
        for m in models {
            if let Some(name) = m.get("name").and_then(Value::as_str) {
                out.push(name.to_string());
            }
        }
    }
    out
}

pub fn parse_ollama_loaded_sizes(body: &str) -> Vec<(String, Option<u64>)> {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(models) = v.get("models").and_then(Value::as_array) {
        for m in models {
            if let Some(name) = m.get("name").and_then(Value::as_str) {
                out.push((name.to_string(), m.get("size").and_then(Value::as_u64)));
            }
        }
    }
    out
}

pub fn parse_ollama_chat(body: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("parse chat reply: {e}"))?;
    if let Some(err) = v.get("error").and_then(Value::as_str) {
        return Err(format!("ollama error: {err}"));
    }
    v.get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "chat reply missing message.content".to_string())
}

pub fn parse_openai_chat(body: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("parse chat reply: {e}"))?;
    if let Some(err) = v.get("error") {
        return Err(format!("endpoint error: {err}"));
    }
    v.get("choices")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "chat reply missing choices[0].message.content".to_string())
}

/// Which loaded models to unload: the named one, or all of them.
pub fn unload_targets(loaded: &[String], model: Option<&str>) -> Vec<String> {
    match model {
        Some(m) => vec![m.to_string()],
        None => loaded.to_vec(),
    }
}

pub struct Client<'a> {
    pub ep: &'a Endpoint,
}

impl<'a> Client<'a> {
    fn get(&self, path: &str, timeout: Duration) -> Result<http::Response, String> {
        let url = format!("{}{path}", self.ep.base_url.trim_end_matches('/'));
        http::request("GET", &url, &auth_headers(self.ep), None, timeout)
    }

    fn post_json(&self, path: &str, body: &Value) -> Result<http::Response, String> {
        let url = format!("{}{path}", self.ep.base_url.trim_end_matches('/'));
        let text = body.to_string();
        http::request("POST", &url, &auth_headers(self.ep), Some(&text), TIMEOUT)
    }

    /// (ok, detail) — used by health checks and `init` probing.
    pub fn probe(&self) -> (bool, String) {
        match self.ep.kind {
            Kind::Ollama => match self.get("/api/version", PROBE_TIMEOUT) {
                Ok(r) if r.status == 200 => {
                    let version = serde_json::from_str::<Value>(&r.body)
                        .ok()
                        .and_then(|v| v.get("version").and_then(Value::as_str).map(str::to_string))
                        .unwrap_or_else(|| "version unknown".to_string());
                    (true, format!("ollama {version}"))
                }
                Ok(r) => (false, err_snippet(&r)),
                Err(e) => (false, e),
            },
            Kind::OpenAi => match self.get("/v1/models", PROBE_TIMEOUT) {
                Ok(r) if r.status == 200 => (true, "openai-compatible endpoint up".to_string()),
                Ok(r) => (false, err_snippet(&r)),
                Err(e) => (false, e),
            },
        }
    }

    pub fn models(&self) -> Result<Vec<ModelInfo>, String> {
        let (path, parse): (&str, ModelsParser) = match self.ep.kind {
            Kind::Ollama => ("/api/tags", parse_ollama_tags),
            Kind::OpenAi => ("/v1/models", parse_openai_models),
        };
        let resp = self.get(path, TIMEOUT)?;
        if resp.status != 200 {
            return Err(err_snippet(&resp));
        }
        Ok(parse(&resp.body)?
            .into_iter()
            .map(|(name, size_bytes)| ModelInfo {
                name,
                endpoint: self.ep.name.clone(),
                size_bytes,
            })
            .collect())
    }

    /// Models currently loaded in memory (Ollama only; empty elsewhere).
    pub fn loaded(&self) -> Vec<String> {
        if self.ep.kind != Kind::Ollama {
            return Vec::new();
        }
        match self.get("/api/ps", PROBE_TIMEOUT) {
            Ok(r) if r.status == 200 => parse_ollama_loaded(&r.body),
            _ => Vec::new(),
        }
    }

    /// Loaded models with on-disk/RAM sizes (Ollama only; empty elsewhere).
    pub fn loaded_detailed(&self) -> Vec<(String, Option<u64>)> {
        if self.ep.kind != Kind::Ollama {
            return Vec::new();
        }
        match self.get("/api/ps", PROBE_TIMEOUT) {
            Ok(r) if r.status == 200 => parse_ollama_loaded_sizes(&r.body),
            _ => Vec::new(),
        }
    }

    /// Unload a model from memory. Ollama: a generate request with
    /// `keep_alive: 0` unloads immediately after responding. Other
    /// endpoint kinds are server-managed — reported, never faked.
    pub fn unload(&self, model: &str) -> Result<(), String> {
        if self.ep.kind != Kind::Ollama {
            return Err(format!(
                "unload not supported for {} endpoints (endpoint '{}' is server-managed)",
                self.ep.kind.as_str(),
                self.ep.name
            ));
        }
        let body = json!({"model": model, "prompt": "", "stream": false, "keep_alive": 0});
        let resp = self.post_json("/api/generate", &body)?;
        if resp.status != 200 {
            return Err(err_snippet(&resp));
        }
        Ok(())
    }

    pub fn chat(&self, model: &str, messages: &[ChatMsg]) -> Result<String, String> {
        let msgs: Vec<Value> = messages
            .iter()
            .map(|m| json!({"role": m.role, "content": m.content}))
            .collect();
        match self.ep.kind {
            Kind::Ollama => {
                let body = json!({"model": model, "messages": msgs, "stream": false});
                let resp = self.post_json("/api/chat", &body)?;
                if resp.status != 200 {
                    return Err(err_snippet(&resp));
                }
                parse_ollama_chat(&resp.body)
            }
            Kind::OpenAi => {
                let body = json!({"model": model, "messages": msgs, "stream": false});
                let resp = self.post_json("/v1/chat/completions", &body)?;
                if resp.status != 200 {
                    return Err(err_snippet(&resp));
                }
                parse_openai_chat(&resp.body)
            }
        }
    }
}

pub struct Rig<'a> {
    pub cfg: &'a Config,
}

impl<'a> Rig<'a> {
    pub fn client(&self, ep: &'a Endpoint) -> Client<'a> {
        Client { ep }
    }

    pub fn health_all(&self) -> Vec<EndpointHealth> {
        self.cfg
            .endpoints
            .iter()
            .map(|ep| {
                let (ok, detail) = self.client(ep).probe();
                EndpointHealth {
                    name: ep.name.clone(),
                    kind: ep.kind.as_str().to_string(),
                    base_url: ep.base_url.clone(),
                    ok,
                    detail,
                }
            })
            .collect()
    }

    /// All models across reachable endpoints; unreachable ones are skipped
    /// (use health_all for the failure detail).
    pub fn all_models(&self) -> Vec<ModelInfo> {
        let mut out = Vec::new();
        for ep in &self.cfg.endpoints {
            if let Ok(mut models) = self.client(ep).models() {
                out.append(&mut models);
            }
        }
        out
    }

    pub fn loaded_all(&self) -> Vec<String> {
        let mut out = Vec::new();
        for ep in &self.cfg.endpoints {
            if ep.kind == Kind::Ollama {
                for name in self.client(ep).loaded() {
                    out.push(format!("{} ({})", name, ep.name));
                }
            }
        }
        out
    }

    /// (name, endpoint, size_bytes) for every loaded Ollama model.
    pub fn loaded_detailed_all(&self) -> Vec<(String, String, Option<u64>)> {
        let mut out = Vec::new();
        for ep in &self.cfg.endpoints {
            if ep.kind == Kind::Ollama {
                for (name, size) in self.client(ep).loaded_detailed() {
                    out.push((name, ep.name.clone(), size));
                }
            }
        }
        out
    }

    /// Resolve (endpoint, model): explicit args win, then config defaults,
    /// then the first endpoint / first listed model.
    pub fn resolve(
        &self,
        endpoint_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<(&'a Endpoint, String), String> {
        let ep = self.cfg.endpoint(endpoint_name)?;
        let model = match model {
            Some(m) => m.to_string(),
            None => match self.cfg.default_model_for(ep) {
                Some(m) => m,
                None => {
                    let models = self.client(ep).models()?;
                    let pairs: Vec<(String, Option<u64>)> = models
                        .iter()
                        .map(|m| (m.name.clone(), m.size_bytes))
                        .collect();
                    // Prefer a model that fits current available RAM — never
                    // silently pick a 51GB model for a 36GB rig.
                    let available = crate::doctor::probe_ram().map(|r| r.available_gb);
                    crate::config::pick_model_fitting(&pairs, available)
                        .ok_or_else(|| format!("endpoint '{}' lists no chat models", ep.name))?
                }
            },
        };
        Ok((ep, model))
    }

    /// Unload one model, or every loaded model on the endpoint when
    /// `model` is None. Returns (endpoint, unloaded, per-model errors).
    pub fn unload(
        &self,
        endpoint_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<(String, Vec<String>, Vec<String>), String> {
        let ep = self.cfg.endpoint(endpoint_name)?;
        let client = self.client(ep);
        let loaded: Vec<String> = client
            .loaded_detailed()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        let targets = unload_targets(&loaded, model);
        let mut done = Vec::new();
        let mut errors = Vec::new();
        for t in &targets {
            match client.unload(t) {
                Ok(()) => done.push(t.clone()),
                Err(e) => errors.push(format!("{t}: {e}")),
            }
        }
        if done.is_empty() && !errors.is_empty() {
            return Err(errors.join("; "));
        }
        Ok((ep.name.clone(), done, errors))
    }

    pub fn chat(
        &self,
        endpoint_name: Option<&str>,
        model: Option<&str>,
        messages: &[ChatMsg],
    ) -> Result<(String, String, String), String> {
        let (ep, model) = self.resolve(endpoint_name, model)?;
        let reply = self.client(ep).chat(&model, messages)?;
        Ok((ep.name.clone(), model, reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_fixtures() {
        let tags = r#"{"models":[{"name":"qwen3:8b","size":5225380896},{"name":"nomic-embed-text:latest","size":274302450}]}"#;
        let parsed = parse_ollama_tags(tags).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "qwen3:8b");
        assert_eq!(parsed[0].1, Some(5225380896));

        let oai = r#"{"data":[{"id":"llama-3.2"},{"id":"qwen2.5-coder"}]}"#;
        assert_eq!(parse_openai_models(oai).unwrap().len(), 2);

        let chat = r#"{"message":{"role":"assistant","content":"OK"}}"#;
        assert_eq!(parse_ollama_chat(chat).unwrap(), "OK");
        assert!(parse_ollama_chat(r#"{"error":"model not found"}"#).is_err());

        let oai_chat = r#"{"choices":[{"message":{"content":"hi there"}}]}"#;
        assert_eq!(parse_openai_chat(oai_chat).unwrap(), "hi there");

        let loaded = r#"{"models":[{"name":"qwen3:8b"}]}"#;
        assert_eq!(parse_ollama_loaded(loaded), vec!["qwen3:8b".to_string()]);
    }

    #[test]
    fn unload_targets_named_or_all() {
        let loaded = vec!["qwen3:8b".to_string(), "llama3.1:8b".to_string()];
        assert_eq!(unload_targets(&loaded, Some("qwen3:8b")), vec!["qwen3:8b"]);
        assert_eq!(unload_targets(&loaded, None), loaded);
        assert_eq!(unload_targets(&[], None), Vec::<String>::new());
        // Named model is attempted even if not currently listed loaded.
        assert_eq!(unload_targets(&loaded, Some("ghost:1b")), vec!["ghost:1b"]);
    }

    #[test]
    fn resolve_prefers_config_default_model() {
        let cfg = Config {
            endpoints: vec![Endpoint {
                name: "ollama".to_string(),
                kind: Kind::Ollama,
                base_url: "http://127.0.0.1:9".to_string(),
                api_key_env: None,
                default_model: Some("ep-default".to_string()),
            }],
            default_endpoint: Some("ollama".to_string()),
            default_model: None,
        };
        let rig = Rig { cfg: &cfg };
        let (_ep, model) = rig.resolve(None, None).unwrap();
        assert_eq!(model, "ep-default");
        let (_ep, model) = rig.resolve(None, Some("explicit")).unwrap();
        assert_eq!(model, "explicit");
        assert!(rig.resolve(Some("ghost"), None).is_err());
    }
}
