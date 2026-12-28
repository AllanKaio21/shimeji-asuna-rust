//! Persistent Shimeji-ee & Rust Studio settings (`conf/settings.properties`).

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::properties;

/// Default relative path to the Shimeji settings file.
pub const DEFAULT_SETTINGS_PATH: &str = "conf/settings.properties";

/// Sprite scaling resampling filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ScalingFilter {
    #[default]
    Nearest,
    Bicubic,
    Hqx,
}

impl ScalingFilter {
    pub fn id(self) -> &'static str {
        match self {
            Self::Nearest => "nearest",
            Self::Bicubic => "bicubic",
            Self::Hqx => "hqx",
        }
    }

    pub fn from_id(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bicubic" | "catmullrom" | "smooth" => Self::Bicubic,
            "hqx" | "lanczos" | "crisp" => Self::Hqx,
            _ => Self::Nearest,
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Nearest => "FilterNearest",
            Self::Bicubic => "FilterBicubic",
            Self::Hqx => "FilterHqx",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Nearest => "Nearest neighbor",
            Self::Bicubic => "Bicubic filter",
            Self::Hqx => "hqx filter (crisp)",
        }
    }

    pub fn localized_label(self, messages: &crate::AiMessages) -> String {
        messages.get(self.label_key(), self.display_name())
    }
}

/// Global allowed-behavior category toggles mirroring the Java menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AllowedFlag {
    Breeding,
    Transients,
    Transformation,
    Throwing,
    Sounds,
    Multiscreen,
}

/// Full user settings persisted to `conf/settings.properties`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShimejiSettings {
    pub language: String,
    pub active_shimeji: Vec<String>,
    pub shimeji_name_override: String,
    pub always_show_chooser: bool,
    pub always_show_info: bool,
    pub opacity: u8,
    pub scaling: f32,
    pub filter: ScalingFilter,
    pub breeding: bool,
    pub transients: bool,
    pub transformation: bool,
    pub throwing: bool,
    pub sounds: bool,
    pub multiscreen: bool,
    pub disabled_behaviors: BTreeSet<String>,
    pub interactive_windows: Vec<String>,
    pub interactive_windows_blacklist: Vec<String>,
    pub windowed_mode: bool,
    pub windowed_width: i32,
    pub windowed_height: i32,
    pub windowed_bg_hex: String,
    pub menu_dpi: u32,
    pub use_custom_themed_menu: bool,
    pub theme_preset: String,
}

impl Default for ShimejiSettings {
    fn default() -> Self {
        Self::from_map(&HashMap::new())
    }
}

impl ShimejiSettings {
    /// Loads settings from [`DEFAULT_SETTINGS_PATH`], falling back to defaults if missing.
    pub fn load_default() -> Self {
        Self::load_from_path(Path::new(DEFAULT_SETTINGS_PATH))
    }

    /// Loads settings from `path`, falling back to defaults if missing or unreadable.
    pub fn load_from_path(path: &Path) -> Self {
        let map = if path.is_file() {
            properties::load_file(path).unwrap_or_default()
        } else {
            HashMap::new()
        };
        Self::from_map(&map)
    }

    /// Parses settings from a Java `.properties` key-value map.
    pub fn from_map(p: &HashMap<String, String>) -> Self {
        let language = get_non_empty(p, "Language", "pt-BR");
        let active_shimeji = split_slash_list(p.get("ActiveShimeji").map(String::as_str));
        let active_shimeji = if active_shimeji.is_empty() {
            vec!["Asuna".to_string()]
        } else {
            active_shimeji
        };
        let shimeji_name_override = get_non_empty(p, "ShimejiEENameOverride", "Asuna");

        let mut breeding = parse_bool(p, "Breeding", true);
        // Honor per-mascot override `Breeding.<Name>=false` (e.g. `Breeding.Asuna=false`)
        let primary_key = format!(
            "Breeding.{}",
            active_shimeji
                .first()
                .map(String::as_str)
                .unwrap_or("Asuna")
        );
        if p.contains_key(&primary_key) {
            breeding = parse_bool(p, &primary_key, breeding);
        }

        let scaling = p
            .get("Scaling")
            .and_then(|v| v.trim().replace(',', ".").parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(1.0)
            .clamp(0.5, 4.0);

        let opacity = p
            .get("Opacity")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(100)
            .clamp(10, 100);

        let filter = match p.get("Filter") {
            Some(raw) if raw.trim().eq_ignore_ascii_case("true") => ScalingFilter::Hqx,
            Some(raw) if raw.trim().eq_ignore_ascii_case("false") => ScalingFilter::Nearest,
            Some(raw) => ScalingFilter::from_id(raw),
            None => ScalingFilter::Nearest,
        };

        let disabled_behaviors = split_slash_list(p.get("DisabledBehaviors").map(String::as_str))
            .into_iter()
            .collect();

        let interactive_windows = split_slash_list(p.get("InteractiveWindows").map(String::as_str));
        let interactive_windows_blacklist =
            split_slash_list(p.get("InteractiveWindowsBlacklist").map(String::as_str));

        let windowed_width = p
            .get("WindowedWidth")
            .and_then(|v| v.trim().parse::<i32>().ok())
            .unwrap_or(800)
            .clamp(320, 3840);
        let windowed_height = p
            .get("WindowedHeight")
            .and_then(|v| v.trim().parse::<i32>().ok())
            .unwrap_or(600)
            .clamp(240, 2160);
        let menu_dpi = p
            .get("MenuDPI")
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(96)
            .clamp(72, 240);

        Self {
            language,
            active_shimeji,
            shimeji_name_override,
            always_show_chooser: parse_bool(p, "AlwaysShowShimejiChooser", false),
            always_show_info: parse_bool(p, "AlwaysShowInformationScreen", false),
            opacity,
            scaling,
            filter,
            breeding,
            transients: parse_bool(p, "Transients", true),
            transformation: parse_bool(p, "Transformation", true),
            throwing: parse_bool(p, "Throwing", true),
            sounds: parse_bool(p, "Sounds", true),
            multiscreen: parse_bool(p, "Multiscreen", true),
            disabled_behaviors,
            interactive_windows,
            interactive_windows_blacklist,
            windowed_mode: parse_bool(p, "WindowedMode", false),
            windowed_width,
            windowed_height,
            windowed_bg_hex: get_non_empty(p, "WindowedBg", "#FFF9F2"),
            menu_dpi,
            use_custom_themed_menu: parse_bool(p, "CustomThemedMenu", true),
            theme_preset: get_non_empty(p, "ThemePreset", "asuna_crimson"),
        }
    }

    /// Persists all settings in UTF-8 Java-compatible `.properties` format.
    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let primary_name = self
            .active_shimeji
            .first()
            .map(String::as_str)
            .unwrap_or("Asuna");
        let disabled: Vec<String> = self.disabled_behaviors.iter().cloned().collect();
        let mut out = String::new();
        out.push_str("# Shimeji-Asuna (Rust) Configuration Options\n");
        out.push_str(&format!("Language={}\n", self.language.trim()));
        out.push_str(&format!(
            "ActiveShimeji={}\n",
            self.active_shimeji.join("/")
        ));
        out.push_str(&format!(
            "ShimejiEENameOverride={}\n",
            self.shimeji_name_override.trim()
        ));
        out.push_str(&format!(
            "AlwaysShowShimejiChooser={}\n",
            self.always_show_chooser
        ));
        out.push_str(&format!(
            "AlwaysShowInformationScreen={}\n",
            self.always_show_info
        ));
        out.push_str(&format!("Opacity={}\n", self.opacity.clamp(10, 100)));
        out.push_str(&format!("Scaling={:.2}\n", self.scaling.clamp(0.5, 4.0)));
        out.push_str(&format!("Filter={}\n", self.filter.id()));
        out.push_str(&format!("Breeding={}\n", self.breeding));
        out.push_str(&format!("Breeding.{primary_name}={}\n", self.breeding));
        out.push_str(&format!("Transients={}\n", self.transients));
        out.push_str(&format!("Transformation={}\n", self.transformation));
        out.push_str(&format!("Throwing={}\n", self.throwing));
        out.push_str(&format!("Sounds={}\n", self.sounds));
        out.push_str(&format!("Multiscreen={}\n", self.multiscreen));
        out.push_str(&format!("DisabledBehaviors={}\n", disabled.join("/")));
        out.push_str(&format!(
            "InteractiveWindows={}\n",
            self.interactive_windows.join("/")
        ));
        out.push_str(&format!(
            "InteractiveWindowsBlacklist={}\n",
            self.interactive_windows_blacklist.join("/")
        ));
        out.push_str(&format!("WindowedMode={}\n", self.windowed_mode));
        out.push_str(&format!(
            "WindowedWidth={}\n",
            self.windowed_width.clamp(320, 3840)
        ));
        out.push_str(&format!(
            "WindowedHeight={}\n",
            self.windowed_height.clamp(240, 2160)
        ));
        out.push_str(&format!("WindowedBg={}\n", self.windowed_bg_hex.trim()));
        out.push_str(&format!("MenuDPI={}\n", self.menu_dpi.clamp(72, 240)));
        out.push_str(&format!(
            "CustomThemedMenu={}\n",
            self.use_custom_themed_menu
        ));
        out.push_str(&format!("ThemePreset={}\n", self.theme_preset.trim()));
        fs::write(path, out)
    }

    /// Resets all 6 global allowed-behavior toggles back to `true` and clears disabled behaviors.
    pub fn restore_allowed_defaults(&mut self) {
        self.breeding = true;
        self.transients = true;
        self.transformation = true;
        self.throwing = true;
        self.sounds = true;
        self.multiscreen = true;
        self.disabled_behaviors.clear();
    }

    /// Reads the current value of an [`AllowedFlag`].
    pub fn get_allowed(&self, flag: AllowedFlag) -> bool {
        match flag {
            AllowedFlag::Breeding => self.breeding,
            AllowedFlag::Transients => self.transients,
            AllowedFlag::Transformation => self.transformation,
            AllowedFlag::Throwing => self.throwing,
            AllowedFlag::Sounds => self.sounds,
            AllowedFlag::Multiscreen => self.multiscreen,
        }
    }

    /// Flips the value of an [`AllowedFlag`] and returns its new state.
    pub fn toggle_allowed(&mut self, flag: AllowedFlag) -> bool {
        let slot = match flag {
            AllowedFlag::Breeding => &mut self.breeding,
            AllowedFlag::Transients => &mut self.transients,
            AllowedFlag::Transformation => &mut self.transformation,
            AllowedFlag::Throwing => &mut self.throwing,
            AllowedFlag::Sounds => &mut self.sounds,
            AllowedFlag::Multiscreen => &mut self.multiscreen,
        };
        *slot = !*slot;
        *slot
    }

    /// Evaluates whether a window with `title` may be used as an interactive border/surface.
    ///
    /// A non-empty blacklist always wins. When `interactive_windows` is empty, all
    /// non-blacklisted windows are considered interactive; otherwise the title must match
    /// at least one whitelist entry (case-insensitive substring).
    pub fn is_window_interactive(&self, title: &str) -> bool {
        let lower = title.to_lowercase();
        for blocked in &self.interactive_windows_blacklist {
            let b = blocked.trim().to_lowercase();
            if !b.is_empty() && lower.contains(&b) {
                return false;
            }
        }
        if self.interactive_windows.is_empty() {
            return true;
        }
        self.interactive_windows.iter().any(|allowed| {
            let a = allowed.trim().to_lowercase();
            !a.is_empty() && lower.contains(&a)
        })
    }

    /// Scans `base_dir/img/*/` for image sets containing `conf/actions.xml`.
    pub fn discover_image_sets(base_dir: &Path) -> Vec<String> {
        let mut sets = Vec::new();
        let img_dir = base_dir.join("img");
        if let Ok(entries) = fs::read_dir(img_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() && path.join("conf/actions.xml").is_file() {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        sets.push(name.to_string());
                    }
                }
            }
        }
        sets.sort_by_key(|a| a.to_ascii_lowercase());
        if sets.is_empty() {
            sets.push("Asuna".to_string());
        }
        sets
    }

    /// Returns the display name for the active mascot (user override, active image set, or `"Shimeji"`).
    pub fn active_mascot_name(&self) -> &str {
        let ov = self.shimeji_name_override.trim();
        if !ov.is_empty() {
            return ov;
        }
        if let Some(first) = self
            .active_shimeji
            .first()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return first;
        }
        "Shimeji"
    }

    /// Returns the application display title (`"Shimeji"` or `"Shimeji <Name>"`, e.g. `"Shimeji Asuna"`).
    pub fn display_app_title(&self) -> String {
        let name = self.active_mascot_name().trim();
        if name.is_empty() || name.eq_ignore_ascii_case("shimeji") {
            "Shimeji".to_string()
        } else if name.to_ascii_lowercase().starts_with("shimeji ") {
            name.to_string()
        } else {
            format!("Shimeji {name}")
        }
    }

    /// Resolves the directory containing the active mascot's `conf/actions.xml` and sprites.
    pub fn active_mascot_dir(&self, base_dir: &Path) -> PathBuf {
        if let Some(first) = self.active_shimeji.first().map(|s| s.trim()) {
            if !first.is_empty() {
                let candidate = base_dir.join("img").join(first);
                if candidate.join("conf/actions.xml").is_file() {
                    return candidate;
                }
            }
        }
        let sets = Self::discover_image_sets(base_dir);
        if let Some(first) = sets.first() {
            let candidate = base_dir.join("img").join(first);
            if candidate.join("conf/actions.xml").is_file() {
                return candidate;
            }
        }
        base_dir.join("img/Asuna")
    }

    /// Resolves the preferred tray/window icon for the active mascot.
    pub fn resolve_icon_path(&self, base_dir: &Path) -> PathBuf {
        let mascot_ico = self.active_mascot_dir(base_dir).join("icon.ico");
        if mascot_ico.is_file() {
            return mascot_ico;
        }
        let root_ico = base_dir.join("asuna.ico");
        if root_ico.is_file() {
            return root_ico;
        }
        base_dir.join("img/icon.ico")
    }

    /// Creates default config files on first run without overwriting any existing user files.
    pub fn ensure_default_files(base_dir: &Path) {
        let settings_path = base_dir.join(DEFAULT_SETTINGS_PATH);
        if !settings_path.is_file() {
            let _ = Self::default().save_to_path(&settings_path);
        }
        let theme_path = base_dir.join(crate::theme::DEFAULT_THEME_PATH);
        if !theme_path.is_file() {
            let _ = crate::theme::ThemeConfig::default().save_to_path(&theme_path);
        }
        let ai_path = base_dir.join(crate::config::DEFAULT_CONFIG_PATH);
        if !ai_path.is_file() {
            let _ = crate::config::AiConfig::default().save_to_path(&ai_path);
        }
        let providers_path = base_dir.join(crate::config::DEFAULT_PROVIDERS_PATH);
        if !providers_path.is_file() {
            let mut def = crate::config::AiConfig::default();
            def.ai_providers =
                crate::config::AiConfig::default_providers(&def.ollama_url, &def.model);
            let _ = def.save_providers_to_path(&providers_path);
        }
        let mood_path = base_dir.join("conf/mood_schedule.json");
        if !mood_path.is_file() {
            let msgs = crate::i18n::AiMessages::load_from_base_dir(base_dir);
            let blocks = crate::mood::MoodSchedule::default_blocks(&msgs);
            let _ = crate::mood::MoodSchedule::save_blocks_to_path(&blocks, &mood_path);
        }
    }
}

fn get_non_empty(p: &HashMap<String, String>, key: &str, fallback: &str) -> String {
    match p.get(key) {
        Some(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => fallback.to_string(),
    }
}

fn parse_bool(p: &HashMap<String, String>, key: &str, fallback: bool) -> bool {
    match p.get(key).map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("true" | "1" | "yes") => true,
        Some("false" | "0" | "no") => false,
        _ => fallback,
    }
}

fn split_slash_list(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or("")
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_real_workspace_settings_properties() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join(DEFAULT_SETTINGS_PATH);
        let s = ShimejiSettings::load_from_path(&path);
        assert_eq!(s.language, "pt-BR");
        assert_eq!(s.active_shimeji, vec!["Asuna".to_string()]);
        assert!(
            !s.breeding,
            "Breeding.Asuna=false must override Breeding=true"
        );
        assert!(s.transients);
        assert!(s.throwing);
        assert!(s
            .interactive_windows_blacklist
            .iter()
            .any(|b| b == "BongoCat"));
    }

    #[test]
    fn round_trips_save_and_load_with_disabled_behaviors() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.properties");
        let mut s = ShimejiSettings {
            language: "en".into(),
            opacity: 85,
            scaling: 1.5,
            filter: ScalingFilter::Bicubic,
            breeding: false,
            throwing: false,
            use_custom_themed_menu: true,
            theme_preset: "sakura_kawaii".into(),
            interactive_windows: vec!["Chrome".into(), "Code".into()],
            interactive_windows_blacklist: vec!["BongoCat".into()],
            ..ShimejiSettings::default()
        };
        s.disabled_behaviors.insert("Mysterious Shadow".into());
        s.disabled_behaviors.insert("PlayGame".into());
        s.save_to_path(&path).expect("save");

        let loaded = ShimejiSettings::load_from_path(&path);
        assert_eq!(loaded.language, "en");
        assert_eq!(loaded.opacity, 85);
        assert!((loaded.scaling - 1.5).abs() < 0.01);
        assert_eq!(loaded.filter, ScalingFilter::Bicubic);
        assert!(!loaded.breeding);
        assert!(!loaded.throwing);
        assert_eq!(loaded.theme_preset, "sakura_kawaii");
        assert!(loaded.disabled_behaviors.contains("Mysterious Shadow"));
        assert!(loaded.disabled_behaviors.contains("PlayGame"));
        assert_eq!(loaded.interactive_windows, vec!["Chrome", "Code"]);
    }

    #[test]
    fn window_interactivity_honors_blacklist_and_whitelist() {
        let s = ShimejiSettings {
            interactive_windows: vec!["a".into(), "e".into()],
            interactive_windows_blacklist: vec!["BongoCat".into()],
            ..ShimejiSettings::default()
        };
        assert!(!s.is_window_interactive("BongoCat App"));
        assert!(s.is_window_interactive("Visual Studio Code"));
        assert!(!s.is_window_interactive("xyz"));

        let open = ShimejiSettings {
            interactive_windows: Vec::new(),
            interactive_windows_blacklist: vec!["BongoCat".into()],
            ..ShimejiSettings::default()
        };
        assert!(open.is_window_interactive("xyz"));
        assert!(!open.is_window_interactive("bongocat"));
    }

    #[test]
    fn resolves_active_mascot_name_dir_and_creates_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        ShimejiSettings::ensure_default_files(dir.path());
        assert!(dir.path().join(DEFAULT_SETTINGS_PATH).is_file());
        assert!(dir.path().join("conf/theme.properties").is_file());
        assert!(dir.path().join("conf/ai_config.properties").is_file());
        assert!(dir.path().join("conf/mood_schedule.json").is_file());

        let miku_conf = dir.path().join("img/Miku/conf");
        fs::create_dir_all(&miku_conf).expect("mkdir");
        fs::write(miku_conf.join("actions.xml"), "<Mascot/>").expect("write");
        let custom_ico = dir.path().join("img/Miku/icon.ico");
        fs::write(&custom_ico, [0u8; 4]).expect("ico");

        let s = ShimejiSettings {
            shimeji_name_override: "Hatsune Miku".into(),
            active_shimeji: vec!["Miku".into()],
            ..ShimejiSettings::default()
        };
        assert_eq!(s.active_mascot_name(), "Hatsune Miku");
        assert_eq!(s.active_mascot_dir(dir.path()), dir.path().join("img/Miku"));
        assert_eq!(s.resolve_icon_path(dir.path()), custom_ico);
    }

    #[test]
    fn formats_display_app_title_for_variants() {
        let asuna = ShimejiSettings {
            shimeji_name_override: "Asuna".into(),
            ..ShimejiSettings::default()
        };
        assert_eq!(asuna.display_app_title(), "Shimeji Asuna");

        let miku = ShimejiSettings {
            shimeji_name_override: "Miku".into(),
            ..ShimejiSettings::default()
        };
        assert_eq!(miku.display_app_title(), "Shimeji Miku");

        let plain = ShimejiSettings {
            shimeji_name_override: "Shimeji".into(),
            ..ShimejiSettings::default()
        };
        assert_eq!(plain.display_app_title(), "Shimeji");

        let prefixed = ShimejiSettings {
            shimeji_name_override: "Shimeji Asuna".into(),
            ..ShimejiSettings::default()
        };
        assert_eq!(prefixed.display_app_title(), "Shimeji Asuna");

        let empty = ShimejiSettings {
            shimeji_name_override: "   ".into(),
            active_shimeji: Vec::new(),
            ..ShimejiSettings::default()
        };
        assert_eq!(empty.display_app_title(), "Shimeji");
    }
}
