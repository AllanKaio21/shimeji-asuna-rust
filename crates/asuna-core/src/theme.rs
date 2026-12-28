//! Visual theme presets and persistent designer settings (`conf/theme.properties`).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::properties;

/// Default relative path to the theme file.
pub const DEFAULT_THEME_PATH: &str = "conf/theme.properties";

/// Simple RGBA8 color value with hex parsing/formatting and serde support.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Parses `#RRGGBB` or `RRGGBB` (or `#RRGGBBAA`).
    pub fn from_hex(raw: &str) -> Option<Self> {
        let s = raw.trim().trim_start_matches('#');
        match s.len() {
            6 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()?;
                let g = u8::from_str_radix(&s[2..4], 16).ok()?;
                let b = u8::from_str_radix(&s[4..6], 16).ok()?;
                Some(Self::rgb(r, g, b))
            }
            8 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()?;
                let g = u8::from_str_radix(&s[2..4], 16).ok()?;
                let b = u8::from_str_radix(&s[4..6], 16).ok()?;
                let a = u8::from_str_radix(&s[6..8], 16).ok()?;
                Some(Self::rgba(r, g, b, a))
            }
            _ => None,
        }
    }

    /// Formats as `#RRGGBB` uppercase.
    pub fn to_hex_rgb(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Returns `[r, g, b, a]`.
    pub const fn to_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

/// Curated visual themes tailored to Asuna plus classic NimROD and Custom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemePreset {
    #[default]
    AsunaCrimson,
    SakuraKawaii,
    AincradSunset,
    MidnightSao,
    ClassicNimrod,
    Custom,
}

impl ThemePreset {
    pub const fn id(self) -> &'static str {
        match self {
            Self::AsunaCrimson => "asuna_crimson",
            Self::SakuraKawaii => "sakura_kawaii",
            Self::AincradSunset => "aincrad_sunset",
            Self::MidnightSao => "midnight_sao",
            Self::ClassicNimrod => "classic_nimrod",
            Self::Custom => "custom",
        }
    }

    pub fn from_id(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "asuna_crimson" | "asuna" => Self::AsunaCrimson,
            "sakura_kawaii" | "sakura" => Self::SakuraKawaii,
            "aincrad_sunset" | "sunset" => Self::AincradSunset,
            "midnight_sao" | "midnight" | "dark" => Self::MidnightSao,
            "classic_nimrod" | "classic" | "nimrod" => Self::ClassicNimrod,
            "custom" => Self::Custom,
            _ => Self::AsunaCrimson,
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            Self::AsunaCrimson => "ThemeAsunaCrimson",
            Self::SakuraKawaii => "ThemeSakuraKawaii",
            Self::AincradSunset => "ThemeAincradSunset",
            Self::MidnightSao => "ThemeMidnightSao",
            Self::ClassicNimrod => "ThemeClassicNimrod",
            Self::Custom => "ThemeCustom",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::AsunaCrimson => "Asuna Crimson & Cream",
            Self::SakuraKawaii => "Sakura Kawaii",
            Self::AincradSunset => "Aincrad Sunset",
            Self::MidnightSao => "Midnight SAO (Dark)",
            Self::ClassicNimrod => "Classic Shimeji",
            Self::Custom => "Custom",
        }
    }

    pub fn localized_label(self, messages: &crate::AiMessages) -> String {
        messages.get(self.label_key(), self.display_name())
    }

    pub const fn all_presets() -> &'static [ThemePreset] {
        &[
            Self::AsunaCrimson,
            Self::SakuraKawaii,
            Self::AincradSunset,
            Self::MidnightSao,
            Self::ClassicNimrod,
            Self::Custom,
        ]
    }
}

/// Complete theme definition shared across the custom popup menu, speech bubble, and `egui` Studio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeConfig {
    pub preset: ThemePreset,
    pub primary1: RgbaColor,
    pub primary2: RgbaColor,
    pub primary3: RgbaColor,
    pub secondary1: RgbaColor,
    pub secondary2: RgbaColor,
    pub secondary3: RgbaColor,
    pub text_color: RgbaColor,
    pub list_bg: RgbaColor,
    pub bubble_bg: RgbaColor,
    pub bubble_border: RgbaColor,
    pub bubble_text: RgbaColor,
    pub menu_opacity: u8,
    pub frame_opacity: u8,
    pub corner_radius: f32,
    pub font_size: f32,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self::from_preset(ThemePreset::AsunaCrimson)
    }
}

impl ThemeConfig {
    /// Returns the curated palette for `preset`.
    pub fn from_preset(preset: ThemePreset) -> Self {
        match preset {
            ThemePreset::AsunaCrimson | ThemePreset::Custom => Self {
                preset,
                primary1: RgbaColor::rgb(0xC8, 0x3E, 0x4D), // Knights of the Blood crimson
                primary2: RgbaColor::rgb(0xE0, 0x5A, 0x6D), // Highlight button / hover border
                primary3: RgbaColor::rgb(0xFD, 0xE4, 0xE6), // Soft rose hover surface
                secondary1: RgbaColor::rgb(0xE5, 0xB8, 0xB7), // Warm rose border
                secondary2: RgbaColor::rgb(0xF6, 0xEC, 0xE3), // Subtle warm surface / inactive tab
                secondary3: RgbaColor::rgb(0xFF, 0xF9, 0xF2), // Cream background
                text_color: RgbaColor::rgb(0x4A, 0x2E, 0x24), // Warm chocolate text
                list_bg: RgbaColor::rgb(0xFF, 0xFD, 0xFA),
                bubble_bg: RgbaColor::rgb(0xFF, 0xFB, 0xF5),
                bubble_border: RgbaColor::rgb(0xC8, 0x3E, 0x4D),
                bubble_text: RgbaColor::rgb(0x4A, 0x2E, 0x24),
                menu_opacity: 248,
                frame_opacity: 255,
                corner_radius: 12.0,
                font_size: 13.5,
            },
            ThemePreset::SakuraKawaii => Self {
                preset,
                primary1: RgbaColor::rgb(0xEC, 0x6B, 0x99),
                primary2: RgbaColor::rgb(0xF4, 0x8F, 0xB1),
                primary3: RgbaColor::rgb(0xFF, 0xE5, 0xEE),
                secondary1: RgbaColor::rgb(0xF2, 0xC2, 0xD2),
                secondary2: RgbaColor::rgb(0xFC, 0xEF, 0xF4),
                secondary3: RgbaColor::rgb(0xFF, 0xF7, 0xFA),
                text_color: RgbaColor::rgb(0x52, 0x2A, 0x3A),
                list_bg: RgbaColor::rgb(0xFF, 0xFC, 0xFE),
                bubble_bg: RgbaColor::rgb(0xFF, 0xF8, 0xFB),
                bubble_border: RgbaColor::rgb(0xEC, 0x6B, 0x99),
                bubble_text: RgbaColor::rgb(0x52, 0x2A, 0x3A),
                menu_opacity: 246,
                frame_opacity: 255,
                corner_radius: 14.0,
                font_size: 13.5,
            },
            ThemePreset::AincradSunset => Self {
                preset,
                primary1: RgbaColor::rgb(0xD9, 0x6B, 0x38),
                primary2: RgbaColor::rgb(0xEC, 0x8C, 0x54),
                primary3: RgbaColor::rgb(0xFE, 0xEB, 0xDC),
                secondary1: RgbaColor::rgb(0xEB, 0xC5, 0xA4),
                secondary2: RgbaColor::rgb(0xF9, 0xEE, 0xE2),
                secondary3: RgbaColor::rgb(0xFF, 0xFA, 0xF3),
                text_color: RgbaColor::rgb(0x46, 0x2D, 0x1E),
                list_bg: RgbaColor::rgb(0xFF, 0xFD, 0xF9),
                bubble_bg: RgbaColor::rgb(0xFF, 0xFA, 0xF2),
                bubble_border: RgbaColor::rgb(0xD9, 0x6B, 0x38),
                bubble_text: RgbaColor::rgb(0x46, 0x2D, 0x1E),
                menu_opacity: 248,
                frame_opacity: 255,
                corner_radius: 10.0,
                font_size: 13.5,
            },
            ThemePreset::MidnightSao => Self {
                preset,
                primary1: RgbaColor::rgb(0x45, 0xB7, 0xF5),
                primary2: RgbaColor::rgb(0xE0, 0x5A, 0x6D),
                primary3: RgbaColor::rgb(0x2D, 0x3B, 0x52),
                secondary1: RgbaColor::rgb(0x3B, 0x47, 0x5E),
                secondary2: RgbaColor::rgb(0x23, 0x2B, 0x3A),
                secondary3: RgbaColor::rgb(0x18, 0x1D, 0x28),
                text_color: RgbaColor::rgb(0xF2, 0xF4, 0xF8),
                list_bg: RgbaColor::rgb(0x1E, 0x25, 0x33),
                bubble_bg: RgbaColor::rgb(0x20, 0x27, 0x36),
                bubble_border: RgbaColor::rgb(0x45, 0xB7, 0xF5),
                bubble_text: RgbaColor::rgb(0xF4, 0xF6, 0xFA),
                menu_opacity: 246,
                frame_opacity: 255,
                corner_radius: 12.0,
                font_size: 13.5,
            },
            ThemePreset::ClassicNimrod => Self {
                preset,
                primary1: RgbaColor::rgb(0x1E, 0xA6, 0xEB),
                primary2: RgbaColor::rgb(0x28, 0xB0, 0xF5),
                primary3: RgbaColor::rgb(0x32, 0xBA, 0xFF),
                secondary1: RgbaColor::rgb(0xBC, 0xBC, 0xBE),
                secondary2: RgbaColor::rgb(0xC6, 0xC6, 0xC8),
                secondary3: RgbaColor::rgb(0xD0, 0xD0, 0xD2),
                text_color: RgbaColor::rgb(0x10, 0x10, 0x10),
                list_bg: RgbaColor::rgb(0xFF, 0xFF, 0xFF),
                bubble_bg: RgbaColor::rgb(0xFF, 0xFF, 0xFF),
                bubble_border: RgbaColor::rgb(0x1E, 0xA6, 0xEB),
                bubble_text: RgbaColor::rgb(0x1A, 0x1A, 0x1A),
                menu_opacity: 255,
                frame_opacity: 255,
                corner_radius: 6.0,
                font_size: 13.0,
            },
        }
    }

    /// Loads `conf/theme.properties`, falling back to `fallback_preset` if only legacy keys exist
    /// or the file is absent.
    pub fn load_from_path(path: &Path, fallback_preset: &str) -> Self {
        let fallback = ThemePreset::from_id(fallback_preset);
        let map = if path.is_file() {
            properties::load_file(path).unwrap_or_default()
        } else {
            HashMap::new()
        };

        // If no modern `asuna.preset` marker exists, honor the configured preset name so users
        // immediately enjoy the modern Asuna palette instead of the old flat grey NimROD file.
        let Some(preset_raw) = map.get("asuna.preset") else {
            return Self::from_preset(fallback);
        };

        let preset = ThemePreset::from_id(preset_raw);
        let mut cfg = Self::from_preset(preset);
        if let Some(c) = map.get("nimrodlf.p1").and_then(|s| RgbaColor::from_hex(s)) {
            cfg.primary1 = c;
        }
        if let Some(c) = map.get("nimrodlf.p2").and_then(|s| RgbaColor::from_hex(s)) {
            cfg.primary2 = c;
        }
        if let Some(c) = map.get("nimrodlf.p3").and_then(|s| RgbaColor::from_hex(s)) {
            cfg.primary3 = c;
        }
        if let Some(c) = map.get("nimrodlf.s1").and_then(|s| RgbaColor::from_hex(s)) {
            cfg.secondary1 = c;
        }
        if let Some(c) = map.get("nimrodlf.s2").and_then(|s| RgbaColor::from_hex(s)) {
            cfg.secondary2 = c;
        }
        if let Some(c) = map.get("nimrodlf.s3").and_then(|s| RgbaColor::from_hex(s)) {
            cfg.secondary3 = c;
        }
        if let Some(c) = map.get("nimrodlf.b").and_then(|s| RgbaColor::from_hex(s)) {
            cfg.text_color = c;
        }
        if let Some(c) = map.get("nimrodlf.w").and_then(|s| RgbaColor::from_hex(s)) {
            cfg.list_bg = c;
        }
        if let Some(c) = map
            .get("asuna.bubble.bg")
            .and_then(|s| RgbaColor::from_hex(s))
        {
            cfg.bubble_bg = c;
        }
        if let Some(c) = map
            .get("asuna.bubble.border")
            .and_then(|s| RgbaColor::from_hex(s))
        {
            cfg.bubble_border = c;
        }
        if let Some(c) = map
            .get("asuna.bubble.text")
            .and_then(|s| RgbaColor::from_hex(s))
        {
            cfg.bubble_text = c;
        }
        if let Some(v) = map
            .get("nimrodlf.menuOpacity")
            .and_then(|s| s.trim().parse::<u8>().ok())
        {
            cfg.menu_opacity = v.clamp(160, 255);
        }
        if let Some(v) = map
            .get("nimrodlf.frameOpacity")
            .and_then(|s| s.trim().parse::<u8>().ok())
        {
            cfg.frame_opacity = v.clamp(160, 255);
        }
        if let Some(v) = map
            .get("asuna.cornerRadius")
            .and_then(|s| s.trim().replace(',', ".").parse::<f32>().ok())
            .filter(|v| v.is_finite())
        {
            cfg.corner_radius = v.clamp(0.0, 20.0);
        }
        if let Some(v) = map
            .get("asuna.fontSize")
            .and_then(|s| s.trim().replace(',', ".").parse::<f32>().ok())
            .filter(|v| v.is_finite())
        {
            cfg.font_size = v.clamp(11.0, 18.0);
        }
        cfg
    }

    /// Saves all theme fields in UTF-8 `.properties` format (`nimrodlf.*` + `asuna.*`).
    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let mut out = String::new();
        out.push_str("# Shimeji-Asuna (Rust) Theme & Menu Designer\n");
        out.push_str(&format!("asuna.preset={}\n", self.preset.id()));
        out.push_str(&format!("nimrodlf.p1={}\n", self.primary1.to_hex_rgb()));
        out.push_str(&format!("nimrodlf.p2={}\n", self.primary2.to_hex_rgb()));
        out.push_str(&format!("nimrodlf.p3={}\n", self.primary3.to_hex_rgb()));
        out.push_str(&format!("nimrodlf.s1={}\n", self.secondary1.to_hex_rgb()));
        out.push_str(&format!("nimrodlf.s2={}\n", self.secondary2.to_hex_rgb()));
        out.push_str(&format!("nimrodlf.s3={}\n", self.secondary3.to_hex_rgb()));
        out.push_str(&format!("nimrodlf.w={}\n", self.list_bg.to_hex_rgb()));
        out.push_str(&format!("nimrodlf.b={}\n", self.text_color.to_hex_rgb()));
        out.push_str(&format!(
            "asuna.bubble.bg={}\n",
            self.bubble_bg.to_hex_rgb()
        ));
        out.push_str(&format!(
            "asuna.bubble.border={}\n",
            self.bubble_border.to_hex_rgb()
        ));
        out.push_str(&format!(
            "asuna.bubble.text={}\n",
            self.bubble_text.to_hex_rgb()
        ));
        out.push_str(&format!(
            "nimrodlf.menuOpacity={}\n",
            self.menu_opacity.clamp(160, 255)
        ));
        out.push_str(&format!(
            "nimrodlf.frameOpacity={}\n",
            self.frame_opacity.clamp(160, 255)
        ));
        out.push_str(&format!(
            "asuna.cornerRadius={:.1}\n",
            self.corner_radius.clamp(0.0, 20.0)
        ));
        out.push_str(&format!(
            "asuna.fontSize={:.1}\n",
            self.font_size.clamp(11.0, 18.0)
        ));
        out.push_str("nimrodlf.font=SansSerif-PLAIN-12\n");
        fs::write(path, out)
    }

    /// Returns `true` when the theme background is visually dark.
    pub fn is_dark(&self) -> bool {
        let lum = (self.secondary3.r as u32 * 299
            + self.secondary3.g as u32 * 587
            + self.secondary3.b as u32 * 114)
            / 1000;
        lum < 128
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing_and_formatting_work() {
        let c = RgbaColor::from_hex("#c83e4d").expect("valid hex");
        assert_eq!(c, RgbaColor::rgb(0xC8, 0x3E, 0x4D));
        assert_eq!(c.to_hex_rgb(), "#C83E4D");
        assert!(RgbaColor::from_hex("bad").is_none());
    }

    #[test]
    fn all_presets_round_trip_via_save_and_load() {
        let dir = tempfile::tempdir().expect("tempdir");
        for &preset in ThemePreset::all_presets() {
            let mut cfg = ThemeConfig::from_preset(preset);
            cfg.corner_radius = 15.0;
            cfg.menu_opacity = 220;
            let path = dir.path().join(format!("{}.properties", preset.id()));
            cfg.save_to_path(&path).expect("save theme");
            let loaded = ThemeConfig::load_from_path(&path, "asuna_crimson");
            assert_eq!(loaded, cfg);
        }
        assert!(ThemeConfig::from_preset(ThemePreset::MidnightSao).is_dark());
        assert!(!ThemeConfig::from_preset(ThemePreset::AsunaCrimson).is_dark());
    }
}
