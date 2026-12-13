//! Rig configuration: which local-LLM endpoints exist and which model to
//! talk to by default. Config files never contain secret *values* — an
//! endpoint may name an environment variable to read its API key from.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Safety margin (GB) kept aside when judging whether a model fits RAM.
pub const FIT_SAFETY_GB: f64 = 2.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Ollama,
    #[serde(rename = "openai-compatible", alias = "openai")]
    OpenAi,
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Ollama => "ollama",
            Kind::OpenAi => "openai-compatible",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Endpoint {
    pub name: String,
    pub kind: Kind,
    pub base_url: String,
    /// Name of the env var holding the API key (never the key itself).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub endpoints: Vec<Endpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
}

/// Normalize an Ollama host setting (`host:port` or full URL) to a base URL.
pub fn normalize_base_url(raw: &str) -> String {
    let raw = raw.trim().trim_end_matches('/');
    if raw.contains("://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    }
}

fn ollama_host_from_env() -> String {
    match std::env::var("OLLAMA_HOST") {
        Ok(v) if !v.trim().is_empty() => normalize_base_url(&v),
        _ => "http://127.0.0.1:11434".to_string(),
    }
}

impl Config {
    /// Built-in default rig: local Ollama only.
    pub fn defaults() -> Self {
        Config {
            endpoints: vec![Endpoint {
                name: "ollama".to_string(),
                kind: Kind::Ollama,
                base_url: ollama_host_from_env(),
                api_key_env: None,
                default_model: None,
            }],
            default_endpoint: Some("ollama".to_string()),
            default_model: None,
        }
    }

    /// Portable home carrying config + memory bank. Resolution:
    /// `$ORCONX_HOME`, else `$ORCON_HOME` (legacy alias), else `~/.orconx`
    /// if it exists, else `~/.orcon` if it exists (pre-rename installs carry
    /// over untouched), else `~/.orconx` for fresh installs.
    pub fn config_home() -> PathBuf {
        for var in ["ORCONX_HOME", "ORCON_HOME"] {
            if let Ok(p) = std::env::var(var) {
                if !p.trim().is_empty() {
                    return PathBuf::from(p);
                }
            }
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        let new_home = PathBuf::from(&home).join(".orconx");
        if new_home.exists() {
            return new_home;
        }
        let old_home = PathBuf::from(&home).join(".orcon");
        if old_home.exists() {
            return old_home;
        }
        new_home
    }

    /// Where `init` writes and `load` looks first: `$ORCONX_CONFIG`, else
    /// `$ORCON_CONFIG` (legacy alias), else `config_home()`.
    pub fn default_path() -> PathBuf {
        for var in ["ORCONX_CONFIG", "ORCON_CONFIG"] {
            if let Ok(p) = std::env::var(var) {
                if !p.trim().is_empty() {
                    return PathBuf::from(p);
                }
            }
        }
        Self::config_home().join("config.json")
    }

    /// Load from `$ORCON_CONFIG` / `~/.orconx/config.json` / `./orcon.json`,
    /// falling back to built-in defaults. Returns (config, file_used).
    pub fn load() -> (Config, Option<PathBuf>) {
        let mut candidates = vec![Self::default_path()];
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("orconx.json"));
            candidates.push(cwd.join("orcon.json")); // legacy alias
        }
        for path in candidates {
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(cfg) = serde_json::from_str::<Config>(&text) {
                    return (cfg, Some(path));
                }
            }
        }
        (Config::defaults(), None)
    }

    pub fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        let text =
            serde_json::to_string_pretty(self).map_err(|e| format!("serialize config: {e}"))?;
        std::fs::write(path, text + "\n").map_err(|e| format!("write {}: {e}", path.display()))
    }

    pub fn endpoint<'a>(&'a self, name: Option<&str>) -> Result<&'a Endpoint, String> {
        let wanted = name
            .map(str::to_string)
            .or_else(|| self.default_endpoint.clone());
        if let Some(w) = &wanted {
            if let Some(ep) = self.endpoints.iter().find(|e| &e.name == w) {
                return Ok(ep);
            }
            return Err(format!(
                "no endpoint named '{w}' (have: {})",
                self.endpoints
                    .iter()
                    .map(|e| e.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        self.endpoints
            .first()
            .ok_or_else(|| "config has no endpoints".to_string())
    }

    pub fn default_model_for(&self, ep: &Endpoint) -> Option<String> {
        self.default_model
            .clone()
            .or_else(|| ep.default_model.clone())
    }
}

/// Pick a sane default chat model: embedding models excluded, chat/coder
/// families preferred, then larger size, then name for determinism.
/// Works over (name, size_bytes) pairs.
pub fn pick_model(models: &[(String, Option<u64>)]) -> Option<String> {
    let mut best: Option<(i64, u64, String)> = None;
    for (name, size) in models {
        let lower = name.to_lowercase();
        if lower.contains("embed") {
            continue;
        }
        let mut score: i64 = 0;
        if lower.contains("coder") {
            score += 30;
        }
        if lower.contains("qwen") {
            score += 10;
        }
        if lower.contains("llama") || lower.contains("mistral") || lower.contains("gemma") {
            score += 6;
        }
        if lower.contains("phi") {
            score += 4;
        }
        if lower.contains("instruct") {
            score += 5;
        }
        let cand = (score, size.unwrap_or(0), name.clone());
        let take = match &best {
            None => true,
            Some((bs, bsize, bname)) => {
                cand.0 > *bs
                    || (cand.0 == *bs && cand.1 > *bsize)
                    || (cand.0 == *bs && cand.1 == *bsize && cand.2 < *bname)
            }
        };
        if take {
            best = Some(cand);
        }
    }
    best.map(|(_, _, name)| name)
}

/// Like `pick_model`, but prefers models that actually fit the rig's
/// currently-available RAM (size ≤ available − safety margin). Models of
/// unknown size are kept as candidates. Falls back to `pick_model` when
/// nothing fits (or availability is unknown).
pub fn pick_model_fitting(
    models: &[(String, Option<u64>)],
    available_gb: Option<f64>,
) -> Option<String> {
    if let Some(av) = available_gb {
        let limit_bytes = ((av - FIT_SAFETY_GB).max(0.0) * 1_073_741_824.0) as u64;
        let fitting: Vec<(String, Option<u64>)> = models
            .iter()
            .filter(|(_, size)| size.map(|s| s <= limit_bytes).unwrap_or(true))
            .cloned()
            .collect();
        if !fitting.is_empty() {
            return pick_model(&fitting);
        }
    }
    pick_model(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_local_ollama() {
        let c = Config::defaults();
        assert_eq!(c.endpoints.len(), 1);
        assert_eq!(c.endpoints[0].kind, Kind::Ollama);
        assert!(c.endpoints[0].base_url.contains("11434"));
    }

    #[test]
    fn normalize_variants() {
        assert_eq!(
            normalize_base_url("127.0.0.1:11434"),
            "http://127.0.0.1:11434"
        );
        assert_eq!(
            normalize_base_url("http://127.0.0.1:11434/"),
            "http://127.0.0.1:11434"
        );
        assert_eq!(
            normalize_base_url(" localhost:1234 "),
            "http://localhost:1234"
        );
    }

    #[test]
    fn pick_excludes_embeddings_and_prefers_coder() {
        let models = vec![
            ("nomic-embed-text".to_string(), Some(300_000_000)),
            ("llama3.1:8b".to_string(), Some(5_000_000_000)),
            ("qwen3-coder:30b".to_string(), Some(19_000_000_000)),
        ];
        assert_eq!(pick_model(&models).as_deref(), Some("qwen3-coder:30b"));
    }

    #[test]
    fn pick_falls_back_deterministically() {
        let models = vec![
            ("mistral:7b".to_string(), Some(4_000_000_000)),
            ("gemma3:4b".to_string(), Some(3_000_000_000)),
        ];
        // Same family score: larger wins.
        assert_eq!(pick_model(&models).as_deref(), Some("mistral:7b"));
        assert_eq!(pick_model(&[]), None);
    }

    #[test]
    fn pick_fitting_skips_oversized_default() {
        // The 51GB-on-36GB-rig accident: available ~17GB -> limit ~15GB.
        let models = vec![
            ("qwen3-coder-next:latest".to_string(), Some(51_000_000_000)),
            ("qwen3-coder:30b".to_string(), Some(18_000_000_000)),
            ("qwen3:8b".to_string(), Some(5_200_000_000)),
        ];
        assert_eq!(
            pick_model_fitting(&models, Some(17.0)).as_deref(),
            Some("qwen3:8b")
        );
        // Nothing fits -> fall back to plain preference (coder still wins).
        assert_eq!(
            pick_model_fitting(&models, Some(4.0)).as_deref(),
            Some("qwen3-coder-next:latest")
        );
        // Unknown availability -> plain preference.
        assert_eq!(
            pick_model_fitting(&models, None).as_deref(),
            Some("qwen3-coder-next:latest")
        );
    }

    #[test]
    fn config_round_trips_without_secrets() {
        let c = Config {
            endpoints: vec![Endpoint {
                name: "xai".to_string(),
                kind: Kind::OpenAi,
                base_url: "https://api.x.ai/v1".to_string(),
                api_key_env: Some("XAI_API_KEY".to_string()),
                default_model: None,
            }],
            default_endpoint: Some("xai".to_string()),
            default_model: None,
        };
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains("XAI_API_KEY")); // env var name only…
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(back.endpoints[0].kind, Kind::OpenAi);
        assert_eq!(back.endpoint(None).unwrap().name, "xai");
        assert!(back.endpoint(Some("nope")).is_err());
    }
}
