//! Centralized configuration for local Ollama AI and desktop integrations.
//!
//! Mirrors `AiConfig.java` exactly, loading `conf/ai_config.properties` in UTF-8
//! with safe clamping and defaults.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::properties;

/// Default relative path to the configuration file.
pub const DEFAULT_CONFIG_PATH: &str = "conf/ai_config.properties";

/// Default relative path to the ordered OpenAI-compatible AI providers file (JSON/JSONC).
pub const DEFAULT_PROVIDERS_PATH: &str = "conf/ai_providers.json";

/// Single OpenAI-compatible `/chat/completions` provider entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiProviderConfig {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<i32>,
}

fn default_true() -> bool {
    true
}

impl AiProviderConfig {
    /// Google AI Studio (Gemini / Gemma 3 OpenAI-compatible endpoint).
    pub fn preset_gemini() -> Self {
        Self {
            name: "gemini".to_string(),
            enabled: false,
            base_url: "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
                .to_string(),
            model: "gemma-3-12b-it".to_string(),
            api_key: "env:GEMINI_API_KEY".to_string(),
            timeout_seconds: None,
        }
    }

    /// OpenRouter OpenAI-compatible endpoint.
    pub fn preset_openrouter() -> Self {
        Self {
            name: "openrouter".to_string(),
            enabled: false,
            base_url: "https://openrouter.ai/api/v1/chat/completions".to_string(),
            model: "qwen/qwen4-35b-a3b:floor".to_string(),
            api_key: "env:OPENROUTER_API_KEY".to_string(),
            timeout_seconds: None,
        }
    }

    /// Groq OpenAI-compatible endpoint.
    pub fn preset_groq() -> Self {
        Self {
            name: "groq".to_string(),
            enabled: false,
            base_url: "https://api.groq.com/openai/v1/chat/completions".to_string(),
            model: "llama-3.1-8b-instant".to_string(),
            api_key: "env:GROQ_API_KEY".to_string(),
            timeout_seconds: None,
        }
    }

    /// Cerebras OpenAI-compatible endpoint.
    pub fn preset_cerebras() -> Self {
        Self {
            name: "cerebras".to_string(),
            enabled: false,
            base_url: "https://api.cerebras.ai/v1/chat/completions".to_string(),
            model: "llama3.1-8b".to_string(),
            api_key: "env:CEREBRAS_API_KEY".to_string(),
            timeout_seconds: None,
        }
    }

    /// Local Ollama OpenAI-compatible endpoint.
    pub fn preset_ollama(model: &str) -> Self {
        Self::preset_ollama_with_url("http://localhost:11434", model)
    }

    /// Local or custom Ollama endpoint normalized to `/v1/chat/completions`.
    pub fn preset_ollama_with_url(ollama_url: &str, model: &str) -> Self {
        let base = strip_trailing_slashes(ollama_url.trim().to_string());
        let base_url = if base.ends_with("/chat/completions") {
            base
        } else if base.ends_with("/v1") {
            format!("{base}/chat/completions")
        } else {
            format!("{base}/v1/chat/completions")
        };
        Self {
            name: "ollama".to_string(),
            enabled: true,
            base_url,
            model: if model.trim().is_empty() {
                "qwen2.5:0.5b".to_string()
            } else {
                model.trim().to_string()
            },
            api_key: String::new(),
            timeout_seconds: Some(25),
        }
    }

    /// Returns `true` if `base_url` targets loopback (`localhost` or `127.0.0.1`).
    pub fn is_local(&self) -> bool {
        let lower = self.base_url.to_ascii_lowercase();
        lower.contains("127.0.0.1") || lower.contains("localhost")
    }

    /// Resolves `api_key`, supporting empty (no auth header), `env:VAR`, `${VAR}`, `$VAR`,
    /// bare uppercase environment variable names (when set in env), or literal key values.
    pub fn resolve_api_key(&self) -> Option<String> {
        let raw = self.api_key.trim();
        if raw.is_empty() {
            return None;
        }
        if let Some(var) = raw.strip_prefix("env:") {
            let var_name = var.trim();
            if var_name.is_empty() {
                return None;
            }
            return std::env::var(var_name)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty());
        }
        if let Some(var) = raw.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
            let var_name = var.trim();
            if var_name.is_empty() {
                return None;
            }
            return std::env::var(var_name)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty());
        }
        if let Some(var) = raw.strip_prefix('$') {
            let var_name = var.trim();
            if !var_name.is_empty() && is_env_var_name(var_name) {
                return std::env::var(var_name)
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty());
            }
        }
        if is_env_var_name(raw) {
            if let Ok(val) = std::env::var(raw) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
            return None;
        }
        Some(raw.to_string())
    }

    /// Returns the translation key for this provider's API key status label.
    pub fn api_key_status_key(&self) -> &'static str {
        let raw = self.api_key.trim();
        if raw.is_empty() {
            return "AiKeyStatusLocal";
        }
        if self.resolve_api_key().is_some() {
            "AiKeyStatusConfigured"
        } else {
            "AiKeyStatusMissingEnv"
        }
    }

    /// Returns a safe English status label for UI/diagnostics without exposing secret key values.
    pub fn api_key_status_label(&self) -> &'static str {
        match self.api_key_status_key() {
            "AiKeyStatusLocal" => "no key (local)",
            "AiKeyStatusConfigured" => "key configured",
            _ => "missing env var",
        }
    }

    /// Returns a localized API key status label without exposing secret key values.
    pub fn localized_api_key_status(&self, messages: &crate::AiMessages) -> String {
        messages.get(self.api_key_status_key(), self.api_key_status_label())
    }

    /// Extracts the scheme+host(+port) origin from `base_url` (e.g. `http://localhost:11434`).
    pub fn origin_url(&self) -> Option<String> {
        let trimmed = self.base_url.trim();
        let (scheme, rest) = trimmed.split_once("://")?;
        let authority = rest.split('/').next()?;
        if authority.is_empty() {
            return None;
        }
        Some(format!("{scheme}://{authority}"))
    }
}

fn is_env_var_name(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    s.len() >= 3
        && first.is_ascii_uppercase()
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// Optional JSON/JSONC wrapper structure for `conf/ai_providers.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ProvidersFile {
    #[serde(default)]
    ai_cooldown_seconds: Option<i32>,
    #[serde(default)]
    ai_timeout_seconds: Option<i32>,
    #[serde(default)]
    ai_max_tokens: Option<i32>,
    #[serde(default)]
    ai_temperature: Option<f32>,
    #[serde(default)]
    ai_providers: Vec<AiProviderConfig>,
}

/// Strips `//` line comments and `/* ... */` block comments outside JSON string literals.
/// Preserves `http://` and `https://` inside quoted strings.
pub fn strip_json_line_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;

    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                if chars[i] == '\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Parsed, clamped application configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiConfig {
    pub enabled: bool,
    pub system_prompt: String,
    pub ai_providers_file: String,
    pub ai_timeout_seconds: i32,
    pub ai_max_tokens: i32,
    pub ai_temperature: f32,
    pub ai_providers: Vec<AiProviderConfig>,
    pub ollama_url: String,
    pub model: String,
    pub num_ctx: i32,
    pub num_predict: i32,
    pub num_thread: i32,
    pub keep_alive: String,
    pub startup_timeout_seconds: i32,
    pub monitor_interval_seconds: i32,
    pub milestone_minutes: i32,
    pub context_switch_min_seconds: i32,
    pub app_renotify_minutes: i32,
    pub cooldown_seconds: i32,
    pub new_app_cooldown_seconds: i32,
    pub bubble_duration_seconds: i32,
    pub lol_enabled: bool,
    pub lol_url: String,
    pub lol_poll_interval_seconds: i32,
    pub lol_cooldown_seconds: i32,
    pub media_enabled: bool,
    pub media_poll_interval_seconds: i32,
    pub eat_sprites_dir: String,
    pub webhook_enabled: bool,
    pub webhook_port: u16,
    pub webhook_cooldown_seconds: i32,
    pub mood_schedule_enabled: bool,
    pub mood_schedule_file: String,
    pub mood_sprites_sheet: String,
    pub window_nudge_enabled: bool,
    pub window_nudge_sprites_sheet: String,
    pub sticky_note_file: String,
    pub sticky_note_sprites_sheet: String,
    pub weather_enabled: bool,
    pub weather_city: String,
    pub weather_latitude: f64,
    pub weather_longitude: f64,
    pub weather_poll_interval_minutes: i32,
    pub weather_sprites_sheet: String,
    pub cursor_interaction_enabled: bool,
    pub cursor_sprites_sheet: String,
    pub cursor_cooldown_seconds: i32,
    pub cage_sprites_sheet: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self::from_map(&HashMap::new())
    }
}

impl AiConfig {
    /// Loads configuration from [`DEFAULT_CONFIG_PATH`] and its companion providers file.
    pub fn load_default() -> Self {
        Self::load_from_base_dir(Path::new("."))
    }

    /// Loads `conf/ai_config.properties` and `ai_providers_file` relative to `base_dir`.
    pub fn load_from_base_dir(base_dir: &Path) -> Self {
        let cfg_path = base_dir.join(DEFAULT_CONFIG_PATH);
        let mut cfg = Self::load_from_path_only(&cfg_path);
        let providers_path = base_dir.join(&cfg.ai_providers_file);
        cfg.apply_providers_file_if_present(&providers_path);
        cfg
    }

    /// Loads configuration from `path`, automatically checking a sibling providers file
    /// when `ai_providers_file` exists relative to `path`'s workspace root or parent directory.
    pub fn load_from_path(path: &Path) -> Self {
        let mut cfg = Self::load_from_path_only(path);
        let base_guess = path
            .parent()
            .and_then(|p| {
                if p.file_name().and_then(|n| n.to_str()) == Some("conf") {
                    p.parent()
                } else {
                    Some(p)
                }
            })
            .unwrap_or_else(|| Path::new("."));
        let rel_path = base_guess.join(&cfg.ai_providers_file);
        if rel_path.is_file() {
            cfg.apply_providers_file_if_present(&rel_path);
        } else if let Some(parent) = path.parent() {
            if let Some(fname) = Path::new(&cfg.ai_providers_file).file_name() {
                let sibling = parent.join(fname);
                if sibling.is_file() {
                    cfg.apply_providers_file_if_present(&sibling);
                }
            }
        }
        cfg
    }

    fn load_from_path_only(path: &Path) -> Self {
        let map = if path.is_file() {
            properties::load_file(path).unwrap_or_default()
        } else {
            HashMap::new()
        };
        Self::from_map(&map)
    }

    /// Parses and applies a JSON/JSONC providers file onto `self`, keeping legacy Ollama
    /// synthesis if the file is missing or contains no providers.
    pub fn apply_providers_file_if_present(&mut self, path: &Path) {
        if !path.is_file() {
            return;
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return;
        };
        let stripped = strip_json_line_comments(&raw);
        let trimmed = stripped.trim();
        if trimmed.is_empty() {
            return;
        }
        if trimmed.starts_with('[') {
            if let Ok(list) = serde_json::from_str::<Vec<AiProviderConfig>>(trimmed) {
                if !list.is_empty() {
                    self.ai_providers = list;
                }
            }
            return;
        }
        if let Ok(file) = serde_json::from_str::<ProvidersFile>(trimmed) {
            if let Some(cd) = file.ai_cooldown_seconds {
                self.cooldown_seconds = cd.clamp(5, 3600);
            }
            if let Some(to) = file.ai_timeout_seconds {
                self.ai_timeout_seconds = to.clamp(1, 60);
            }
            if let Some(mt) = file.ai_max_tokens {
                self.ai_max_tokens = mt.clamp(16, 512);
            }
            if let Some(temp) = file.ai_temperature {
                if temp.is_finite() {
                    self.ai_temperature = temp.clamp(0.0, 2.0);
                }
            }
            if !file.ai_providers.is_empty() {
                self.ai_providers = file.ai_providers;
            }
        }
    }

    /// Returns the default ordered provider list (cloud presets disabled + local Ollama enabled).
    pub fn default_providers(ollama_url: &str, model: &str) -> Vec<AiProviderConfig> {
        vec![
            AiProviderConfig::preset_gemini(),
            AiProviderConfig::preset_openrouter(),
            AiProviderConfig::preset_groq(),
            AiProviderConfig::preset_cerebras(),
            AiProviderConfig::preset_ollama_with_url(ollama_url, model),
        ]
    }

    /// Saves the unified OpenAI-compatible provider config and global LLM parameters as JSON.
    pub fn save_providers_to_path(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let file = ProvidersFile {
            ai_cooldown_seconds: Some(self.cooldown_seconds.clamp(5, 3600)),
            ai_timeout_seconds: Some(self.ai_timeout_seconds.clamp(1, 60)),
            ai_max_tokens: Some(self.ai_max_tokens.clamp(16, 512)),
            ai_temperature: Some((self.ai_temperature.clamp(0.0, 2.0) * 100.0).round() / 100.0),
            ai_providers: self.ai_providers.clone(),
        };
        let json = serde_json::to_string_pretty(&file)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        fs::write(path, format!("{json}\n"))
    }

    /// Builds an [`AiConfig`] from a parsed key-value map with exact Java defaults and clamping.
    pub fn from_map(p: &HashMap<String, String>) -> Self {
        let ollama_url =
            strip_trailing_slashes(get_non_empty(p, "ollama.url", "http://127.0.0.1:11434"));
        let ollama_url = if ollama_url.is_empty() {
            "http://127.0.0.1:11434".to_string()
        } else {
            ollama_url
        };
        let model = get_non_empty(p, "ollama.model", "qwen2.5:0.5b");

        let lol_url = strip_trailing_slashes(get_non_empty(
            p,
            "lol.url",
            "https://127.0.0.1:2999/liveclientdata/allgamedata",
        ));
        let raw_port = parse_i32(p, "webhook.port", 45678);
        let webhook_port = if raw_port == 0 {
            0
        } else {
            raw_port.clamp(1024, 65535) as u16
        };

        let cooldown_seconds =
            parse_i32_any(p, &["ai.cooldown_seconds", "ai_cooldown_seconds"], 120).clamp(5, 3600);
        let ai_timeout_seconds =
            parse_i32_any(p, &["ai.timeout_seconds", "ai_timeout_seconds"], 5).clamp(1, 60);
        let ai_max_tokens =
            parse_i32_any(p, &["ai.max_tokens", "ai_max_tokens"], 45).clamp(16, 512);
        let ai_temperature =
            parse_f64_any(p, &["ai.temperature", "ai_temperature"], 0.8).clamp(0.0, 2.0) as f32;

        Self {
            enabled: parse_bool(p, "ai.enabled", true),
            system_prompt: p
                .get("ai.system_prompt")
                .map(|s| s.trim().to_string())
                .unwrap_or_default(),
            ai_providers_file: get_non_empty(p, "ai.providers_file", DEFAULT_PROVIDERS_PATH),
            ai_timeout_seconds,
            ai_max_tokens,
            ai_temperature,
            ai_providers: vec![AiProviderConfig::preset_ollama_with_url(
                &ollama_url,
                &model,
            )],
            ollama_url,
            model,
            num_ctx: parse_i32(p, "ollama.num_ctx", 512).clamp(128, 4096),
            num_predict: parse_i32(p, "ollama.num_predict", 60).clamp(16, 256),
            num_thread: parse_i32(p, "ollama.num_thread", 2).clamp(1, 8),
            keep_alive: get_non_empty(p, "ollama.keep_alive", "5m"),
            startup_timeout_seconds: parse_i32(p, "ollama.startup_timeout_seconds", 10)
                .clamp(2, 30),
            monitor_interval_seconds: parse_i32(p, "monitor.interval_seconds", 5).clamp(2, 60),
            milestone_minutes: parse_i32(p, "monitor.milestone_minutes", 30).clamp(1, 240),
            context_switch_min_seconds: parse_i32(p, "monitor.context_switch_min_seconds", 15)
                .clamp(5, 300),
            app_renotify_minutes: parse_i32(p, "monitor.app_renotify_minutes", 30).clamp(1, 240),
            cooldown_seconds,
            new_app_cooldown_seconds: parse_i32(p, "ai.new_app_cooldown_seconds", 25).clamp(5, 600),
            bubble_duration_seconds: parse_i32(p, "bubble.duration_seconds", 7).clamp(3, 20),
            lol_enabled: parse_bool(p, "lol.enabled", true),
            lol_url,
            lol_poll_interval_seconds: parse_i32(p, "lol.poll_interval_seconds", 20).clamp(5, 120),
            lol_cooldown_seconds: parse_i32(p, "lol.cooldown_seconds", 50).clamp(15, 600),
            media_enabled: parse_bool(p, "media.enabled", true),
            media_poll_interval_seconds: parse_i32(p, "media.poll_interval_seconds", 12)
                .clamp(5, 120),
            eat_sprites_dir: get_non_empty(p, "eat.sprites_dir", "img/Asuna/eat"),
            webhook_enabled: parse_bool(p, "webhook.enabled", true),
            webhook_port,
            webhook_cooldown_seconds: parse_i32(p, "webhook.cooldown_seconds", 5).clamp(0, 300),
            mood_schedule_enabled: parse_bool(p, "mood.schedule.enabled", true),
            mood_schedule_file: get_non_empty(p, "mood.schedule.file", "conf/mood_schedule.json"),
            mood_sprites_sheet: get_non_empty(p, "mood.sprites_sheet", "img/Asuna/mood_sheet.png"),
            window_nudge_enabled: parse_bool(p, "window.nudge.enabled", true),
            window_nudge_sprites_sheet: get_non_empty(
                p,
                "window.nudge.sprites_sheet",
                "img/Asuna/nudge_sheet.png",
            ),
            sticky_note_file: get_non_empty(p, "sticky.note.file", "conf/sticky_note.json"),
            sticky_note_sprites_sheet: get_non_empty(
                p,
                "sticky.note.sprites_sheet",
                "img/Asuna/sticky_note_sheet.png",
            ),
            weather_enabled: parse_bool(p, "weather.enabled", true),
            weather_city: p
                .get("weather.city")
                .map(|s| s.trim().to_string())
                .unwrap_or_default(),
            weather_latitude: parse_f64(p, "weather.latitude", -16.3281),
            weather_longitude: parse_f64(p, "weather.longitude", -48.9534),
            weather_poll_interval_minutes: parse_i32(p, "weather.poll_interval_minutes", 60)
                .clamp(5, 1440),
            weather_sprites_sheet: get_non_empty(
                p,
                "weather.sprites_sheet",
                "img/Asuna/weather_sheet.png",
            ),
            cursor_interaction_enabled: parse_bool(p, "cursor.interaction.enabled", true),
            cursor_sprites_sheet: get_non_empty(
                p,
                "cursor.sprites_sheet",
                "img/Asuna/cursor_sheet.png",
            ),
            cursor_cooldown_seconds: parse_i32(p, "cursor.cooldown_seconds", 18).clamp(3, 300),
            cage_sprites_sheet: get_non_empty(p, "cage.sprites_sheet", "img/Asuna/cage_sheet.png"),
        }
    }

    /// Speech bubble duration converted to milliseconds.
    pub fn bubble_duration_ms(&self) -> u64 {
        (self.bubble_duration_seconds.max(0) as u64) * 1000
    }

    /// Resolves a sprite sheet/dir path so custom characters can place their own sheets inside
    /// `mascot_dir` while remaining backward-compatible with explicit `ai_config.properties` paths.
    pub fn resolve_sheet_path(
        &self,
        base_dir: &Path,
        mascot_dir: &Path,
        configured: &str,
        mascot_rel: &str,
    ) -> PathBuf {
        let local_candidate = mascot_dir.join(mascot_rel);
        let default_asuna_rel = format!("img/Asuna/{mascot_rel}");
        if configured
            .trim()
            .replace('\\', "/")
            .eq_ignore_ascii_case(&default_asuna_rel)
            && local_candidate.exists()
        {
            return local_candidate;
        }
        let configured_path = base_dir.join(configured.trim());
        if configured_path.exists() {
            configured_path
        } else if local_candidate.exists() {
            local_candidate
        } else {
            configured_path
        }
    }

    /// Saves all 41 configuration fields to `path` in UTF-8 `.properties` format.
    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let mut out = String::new();
        out.push_str(
            "# Centralized configuration for AI providers (OpenAI-compatible) and integrations.\n",
        );
        out.push_str(&format!("ai.enabled={}\n", self.enabled));
        out.push_str(&format!(
            "ai.providers_file={}\n",
            self.ai_providers_file.trim()
        ));
        out.push_str(&format!(
            "ai.timeout_seconds={}\n",
            self.ai_timeout_seconds.clamp(1, 60)
        ));
        out.push_str(&format!(
            "ai.max_tokens={}\n",
            self.ai_max_tokens.clamp(16, 512)
        ));
        out.push_str(&format!(
            "ai.temperature={:.2}\n",
            self.ai_temperature.clamp(0.0, 2.0)
        ));
        if !self.system_prompt.trim().is_empty() {
            let escaped = self.system_prompt.replace('\r', "").replace('\n', "\\n");
            out.push_str(&format!("ai.system_prompt={escaped}\n"));
        }
        out.push_str(&format!("ollama.url={}\n", self.ollama_url.trim()));
        out.push_str(&format!("ollama.model={}\n", self.model.trim()));
        out.push_str(&format!(
            "ollama.num_ctx={}\n",
            self.num_ctx.clamp(128, 4096)
        ));
        out.push_str(&format!(
            "ollama.num_predict={}\n",
            self.num_predict.clamp(16, 256)
        ));
        out.push_str(&format!(
            "ollama.num_thread={}\n",
            self.num_thread.clamp(1, 8)
        ));
        out.push_str(&format!("ollama.keep_alive={}\n", self.keep_alive.trim()));
        out.push_str(&format!(
            "ollama.startup_timeout_seconds={}\n\n",
            self.startup_timeout_seconds.clamp(2, 30)
        ));

        out.push_str(&format!(
            "monitor.interval_seconds={}\n",
            self.monitor_interval_seconds.clamp(2, 60)
        ));
        out.push_str(&format!(
            "monitor.milestone_minutes={}\n",
            self.milestone_minutes.clamp(1, 240)
        ));
        out.push_str(&format!(
            "monitor.context_switch_min_seconds={}\n",
            self.context_switch_min_seconds.clamp(5, 300)
        ));
        out.push_str(&format!(
            "monitor.app_renotify_minutes={}\n",
            self.app_renotify_minutes.clamp(1, 240)
        ));
        out.push_str(&format!(
            "ai.cooldown_seconds={}\n",
            self.cooldown_seconds.clamp(10, 3600)
        ));
        out.push_str(&format!(
            "ai.new_app_cooldown_seconds={}\n",
            self.new_app_cooldown_seconds.clamp(5, 600)
        ));
        out.push_str(&format!(
            "bubble.duration_seconds={}\n\n",
            self.bubble_duration_seconds.clamp(3, 20)
        ));

        out.push_str("# League of Legends integration\n");
        out.push_str(&format!("lol.enabled={}\n", self.lol_enabled));
        out.push_str(&format!("lol.url={}\n", self.lol_url.trim()));
        out.push_str(&format!(
            "lol.poll_interval_seconds={}\n",
            self.lol_poll_interval_seconds.clamp(5, 120)
        ));
        out.push_str(&format!(
            "lol.cooldown_seconds={}\n\n",
            self.lol_cooldown_seconds.clamp(15, 600)
        ));

        out.push_str("# Music detection via Windows Media Session (SMTC)\n");
        out.push_str(&format!("media.enabled={}\n", self.media_enabled));
        out.push_str(&format!(
            "media.poll_interval_seconds={}\n\n",
            self.media_poll_interval_seconds.clamp(5, 120)
        ));

        out.push_str(&format!(
            "eat.sprites_dir={}\n\n",
            self.eat_sprites_dir.trim()
        ));

        out.push_str("# Local webhook for Git and Build events (127.0.0.1 only)\n");
        out.push_str(&format!("webhook.enabled={}\n", self.webhook_enabled));
        out.push_str(&format!("webhook.port={}\n", self.webhook_port));
        out.push_str(&format!(
            "webhook.cooldown_seconds={}\n\n",
            self.webhook_cooldown_seconds.clamp(0, 300)
        ));

        out.push_str("# Configurable time-of-day mood schedule\n");
        out.push_str(&format!(
            "mood.schedule.enabled={}\n",
            self.mood_schedule_enabled
        ));
        out.push_str(&format!(
            "mood.schedule.file={}\n",
            self.mood_schedule_file.trim()
        ));
        out.push_str(&format!(
            "mood.sprites_sheet={}\n\n",
            self.mood_sprites_sheet.trim()
        ));

        out.push_str("# Safe real window nudging on break reminders\n");
        out.push_str(&format!(
            "window.nudge.enabled={}\n",
            self.window_nudge_enabled
        ));
        out.push_str(&format!(
            "window.nudge.sprites_sheet={}\n\n",
            self.window_nudge_sprites_sheet.trim()
        ));

        out.push_str("# Quick sticky note held by Asuna\n");
        out.push_str(&format!(
            "sticky.note.file={}\n",
            self.sticky_note_file.trim()
        ));
        out.push_str(&format!(
            "sticky.note.sprites_sheet={}\n\n",
            self.sticky_note_sprites_sheet.trim()
        ));

        out.push_str("# Real weather reactions via Open-Meteo\n");
        out.push_str(&format!("weather.enabled={}\n", self.weather_enabled));
        if !self.weather_city.trim().is_empty() {
            out.push_str(&format!("weather.city={}\n", self.weather_city.trim()));
        }
        out.push_str(&format!("weather.latitude={}\n", self.weather_latitude));
        out.push_str(&format!("weather.longitude={}\n", self.weather_longitude));
        out.push_str(&format!(
            "weather.poll_interval_minutes={}\n",
            self.weather_poll_interval_minutes.clamp(5, 1440)
        ));
        out.push_str(&format!(
            "weather.sprites_sheet={}\n\n",
            self.weather_sprites_sheet.trim()
        ));

        out.push_str("# Playful mouse cursor interactions\n");
        out.push_str(&format!(
            "cursor.interaction.enabled={}\n",
            self.cursor_interaction_enabled
        ));
        out.push_str(&format!(
            "cursor.sprites_sheet={}\n",
            self.cursor_sprites_sheet.trim()
        ));
        out.push_str(&format!(
            "cursor.cooldown_seconds={}\n\n",
            self.cursor_cooldown_seconds.clamp(3, 300)
        ));

        out.push_str("# Cage trap interaction\n");
        out.push_str(&format!(
            "cage.sprites_sheet={}\n",
            self.cage_sprites_sheet.trim()
        ));
        fs::write(path, out)
    }
}

/// Replaces `{name}` placeholders and default Asuna persona mentions with `mascot_name`.
pub fn render_system_prompt(template: &str, mascot_name: &str) -> String {
    let clean_name = mascot_name.trim();
    if clean_name.is_empty() {
        return template.to_string();
    }
    let mut rendered = template.replace("{name}", clean_name);
    if !clean_name.eq_ignore_ascii_case("Asuna") {
        rendered = rendered
            .replace("You are Asuna", &format!("You are {clean_name}"))
            .replace("Você é Asuna", &format!("Você é {clean_name}"))
            .replace("eu sou Asuna", &format!("eu sou {clean_name}"))
            .replace("me chamo Asuna", &format!("me chamo {clean_name}"));
    }
    rendered
}

fn get_non_empty(p: &HashMap<String, String>, key: &str, fallback: &str) -> String {
    match p.get(key) {
        Some(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => fallback.to_string(),
    }
}

fn strip_trailing_slashes(mut s: String) -> String {
    while s.ends_with('/') {
        s.pop();
    }
    s
}

fn parse_i32(p: &HashMap<String, String>, key: &str, fallback: i32) -> i32 {
    p.get(key)
        .and_then(|raw| raw.trim().parse::<i32>().ok())
        .unwrap_or(fallback)
}

fn parse_i32_any(p: &HashMap<String, String>, keys: &[&str], fallback: i32) -> i32 {
    for key in keys {
        if let Some(raw) = p.get(*key) {
            if let Ok(v) = raw.trim().parse::<i32>() {
                return v;
            }
        }
    }
    fallback
}

fn parse_f64(p: &HashMap<String, String>, key: &str, fallback: f64) -> f64 {
    p.get(key)
        .and_then(|raw| raw.trim().replace(',', ".").parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(fallback)
}

fn parse_f64_any(p: &HashMap<String, String>, keys: &[&str], fallback: f64) -> f64 {
    for key in keys {
        if let Some(raw) = p.get(*key) {
            if let Ok(v) = raw.trim().replace(',', ".").parse::<f64>() {
                if v.is_finite() {
                    return v;
                }
            }
        }
    }
    fallback
}

fn parse_bool(p: &HashMap<String, String>, key: &str, fallback: bool) -> bool {
    match p.get(key).map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("true" | "1" | "yes") => true,
        Some("false" | "0" | "no") => false,
        _ => fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_java_implementation() {
        let cfg = AiConfig::default();
        assert!(cfg.enabled);
        assert_eq!(cfg.ollama_url, "http://127.0.0.1:11434");
        assert_eq!(cfg.model, "qwen2.5:0.5b");
        assert_eq!(cfg.num_ctx, 512);
        assert_eq!(cfg.num_predict, 60);
        assert_eq!(cfg.num_thread, 2);
        assert_eq!(cfg.keep_alive, "5m");
        assert_eq!(cfg.bubble_duration_ms(), 7000);
        assert_eq!(cfg.webhook_port, 45678);
        assert_eq!(cfg.cage_sprites_sheet, "img/Asuna/cage_sheet.png");
        assert!((cfg.weather_latitude - (-16.3281)).abs() < 1e-6);
        assert!((cfg.weather_longitude - (-48.9534)).abs() < 1e-6);
    }

    #[test]
    fn clamps_out_of_range_values_and_strips_slashes() {
        let mut map = HashMap::new();
        map.insert("ollama.url".into(), "http://localhost:11434///".into());
        map.insert("lol.url".into(), "https://127.0.0.1:2999/".into());
        map.insert("ollama.num_ctx".into(), "99999".into());
        map.insert("ollama.num_predict".into(), "2".into());
        map.insert("ollama.num_thread".into(), "64".into());
        map.insert("webhook.port".into(), "80".into());
        map.insert("weather.latitude".into(), "-23,5505".into());
        map.insert("ai.enabled".into(), "no".into());
        map.insert("lol.enabled".into(), "1".into());

        let cfg = AiConfig::from_map(&map);
        assert_eq!(cfg.ollama_url, "http://localhost:11434");
        assert_eq!(cfg.lol_url, "https://127.0.0.1:2999");
        assert_eq!(cfg.num_ctx, 4096);
        assert_eq!(cfg.num_predict, 16);
        assert_eq!(cfg.num_thread, 8);
        assert_eq!(cfg.webhook_port, 1024);
        assert!((cfg.weather_latitude - (-23.5505)).abs() < 1e-6);
        assert!(!cfg.enabled);
        assert!(cfg.lol_enabled);
    }

    #[test]
    fn allows_ephemeral_webhook_port_zero() {
        let mut map = HashMap::new();
        map.insert("webhook.port".into(), "0".into());
        let cfg = AiConfig::from_map(&map);
        assert_eq!(cfg.webhook_port, 0);
    }

    #[test]
    fn loads_real_workspace_config_file() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join(DEFAULT_CONFIG_PATH);
        assert!(path.is_file(), "expected real config at {:?}", path);
        let cfg = AiConfig::load_from_path(&path);
        assert_eq!(cfg.ollama_url, "http://127.0.0.1:11434");
        assert_eq!(cfg.webhook_port, 45678);
        assert_eq!(cfg.mood_schedule_file, "conf/mood_schedule.json");
    }

    #[test]
    fn save_to_path_round_trips_all_fields() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("ai_config.properties");
        let cfg = AiConfig {
            system_prompt: "You are {name}, a friendly chibi.\nReply with ACTION|PHRASE.".into(),
            model: "custom-model:1b".into(),
            ai_providers: vec![AiProviderConfig::preset_ollama("custom-model:1b")],
            weather_city: "São Paulo".into(),
            weather_latitude: -23.5505,
            weather_longitude: -46.6333,
            webhook_port: 45679,
            lol_enabled: false,
            ..AiConfig::default()
        };
        cfg.save_to_path(&path).expect("save");
        let mut loaded = AiConfig::load_from_path(&path);
        // Normalize localhost vs 127.0.0.1 for comparison of synthesized default Ollama entry
        loaded.ai_providers = vec![AiProviderConfig::preset_ollama(&loaded.model)];
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn strip_json_line_comments_preserves_https_urls() {
        let jsonc = r#"{
            // Global settings
            "ai_cooldown_seconds": 45,
            "ai_timeout_seconds": 5,
            "ai_max_tokens": 45,
            "ai_temperature": 0.8,
            "ai_providers": [
                {
                    "name": "gemini",
                    "enabled": false,
                    "base_url": "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions", // keep URL intact
                    "model": "gemma-3-12b-it",
                    "api_key": "env:GEMINI_API_KEY"
                },
                /* block comment */
                {
                    "name": "ollama",
                    "enabled": true,
                    "base_url": "http://localhost:11434/v1/chat/completions",
                    "model": "qwen2.5:0.5b",
                    "api_key": ""
                }
            ]
        }"#;
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("ai_providers.json");
        fs::write(&p, jsonc).expect("write");

        let mut cfg = AiConfig::default();
        cfg.apply_providers_file_if_present(&p);
        assert_eq!(cfg.cooldown_seconds, 45);
        assert_eq!(cfg.ai_timeout_seconds, 5);
        assert_eq!(cfg.ai_max_tokens, 45);
        assert!((cfg.ai_temperature - 0.8).abs() < 0.01);
        assert_eq!(cfg.ai_providers.len(), 2);
        assert_eq!(
            cfg.ai_providers[0].base_url,
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
        );
        assert_eq!(cfg.ai_providers[1].name, "ollama");
        assert!(cfg.ai_providers[1].enabled);
    }

    #[test]
    fn resolves_api_keys_and_round_trips_providers_file() {
        let local = AiProviderConfig::preset_ollama("qwen2.5:0.5b");
        assert_eq!(local.resolve_api_key(), None);
        assert!(local.is_local());

        let literal = AiProviderConfig {
            api_key: "sk-test-literal-123".into(),
            ..AiProviderConfig::preset_groq()
        };
        assert_eq!(
            literal.resolve_api_key().as_deref(),
            Some("sk-test-literal-123")
        );

        let missing_env = AiProviderConfig {
            api_key: "env:ASUNA_DEFINITELY_UNSET_VAR_987654".into(),
            ..AiProviderConfig::preset_gemini()
        };
        assert_eq!(missing_env.resolve_api_key(), None);

        let var_key = "ASUNA_UNIT_TEST_KEY_42";
        std::env::set_var(var_key, "secret-from-env");
        let from_env_prefix = AiProviderConfig {
            api_key: format!("env:{var_key}"),
            ..AiProviderConfig::preset_openrouter()
        };
        let from_braces = AiProviderConfig {
            api_key: format!("${{{var_key}}}"),
            ..AiProviderConfig::preset_openrouter()
        };
        let from_bare = AiProviderConfig {
            api_key: var_key.to_string(),
            ..AiProviderConfig::preset_openrouter()
        };
        assert_eq!(
            from_env_prefix.resolve_api_key().as_deref(),
            Some("secret-from-env")
        );
        assert_eq!(
            from_braces.resolve_api_key().as_deref(),
            Some("secret-from-env")
        );
        assert_eq!(
            from_bare.resolve_api_key().as_deref(),
            Some("secret-from-env")
        );
        std::env::remove_var(var_key);

        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("ai_providers.json");
        let cfg = AiConfig {
            cooldown_seconds: 60,
            ai_timeout_seconds: 7,
            ai_max_tokens: 40,
            ai_temperature: 0.75,
            ai_providers: AiConfig::default_providers("http://localhost:11434", "qwen2.5:0.5b"),
            ..AiConfig::default()
        };
        cfg.save_providers_to_path(&p).expect("save");

        let mut loaded = AiConfig::default();
        loaded.apply_providers_file_if_present(&p);
        assert_eq!(loaded.cooldown_seconds, 60);
        assert_eq!(loaded.ai_timeout_seconds, 7);
        assert_eq!(loaded.ai_max_tokens, 40);
        assert!((loaded.ai_temperature - 0.75).abs() < 0.01);
        assert_eq!(loaded.ai_providers.len(), 5);
    }

    #[test]
    fn renders_dynamic_persona_name_and_resolves_character_sheets() {
        let p = render_system_prompt("You are Asuna, hello {name}!", "Miku");
        assert_eq!(p, "You are Miku, hello Miku!");

        let dir = tempfile::tempdir().expect("tempdir");
        let miku_dir = dir.path().join("img/Miku");
        fs::create_dir_all(&miku_dir).expect("mkdir");
        let miku_cage = miku_dir.join("cage_sheet.png");
        fs::write(&miku_cage, [1u8; 4]).expect("write");

        let cfg = AiConfig::default();
        let resolved = cfg.resolve_sheet_path(
            dir.path(),
            &miku_dir,
            &cfg.cage_sprites_sheet,
            "cage_sheet.png",
        );
        assert_eq!(resolved, miku_cage);
    }
}
