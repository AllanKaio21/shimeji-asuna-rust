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

/// Parsed, clamped application configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiConfig {
    pub enabled: bool,
    pub system_prompt: String,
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
    /// Loads configuration from [`DEFAULT_CONFIG_PATH`], falling back to defaults if unreadable.
    pub fn load_default() -> Self {
        Self::load_from_path(Path::new(DEFAULT_CONFIG_PATH))
    }

    /// Loads configuration from `path`, falling back to safe defaults if missing or unreadable.
    pub fn load_from_path(path: &Path) -> Self {
        let map = if path.is_file() {
            properties::load_file(path).unwrap_or_default()
        } else {
            HashMap::new()
        };
        Self::from_map(&map)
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

        Self {
            enabled: parse_bool(p, "ai.enabled", true),
            system_prompt: p
                .get("ai.system_prompt")
                .map(|s| s.trim().to_string())
                .unwrap_or_default(),
            ollama_url,
            model: get_non_empty(p, "ollama.model", "qwen2.5:0.5b"),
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
            cooldown_seconds: parse_i32(p, "ai.cooldown_seconds", 120).clamp(10, 3600),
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
        out.push_str("# Centralized configuration for local AI (Ollama) and integrations.\n");
        out.push_str(&format!("ai.enabled={}\n", self.enabled));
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

fn parse_f64(p: &HashMap<String, String>, key: &str, fallback: f64) -> f64 {
    p.get(key)
        .and_then(|raw| raw.trim().replace(',', ".").parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(fallback)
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
            weather_city: "São Paulo".into(),
            weather_latitude: -23.5505,
            weather_longitude: -46.6333,
            webhook_port: 45679,
            lol_enabled: false,
            ..AiConfig::default()
        };
        cfg.save_to_path(&path).expect("save");
        let loaded = AiConfig::load_from_path(&path);
        assert_eq!(loaded, cfg);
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
