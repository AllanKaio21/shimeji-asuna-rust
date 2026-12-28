//! Pure-Rust core domain logic for Shimeji-Asuna.
//!
//! Contains configuration loading, Java-compatible `.properties` parsing,
//! i18n message lookup, AI reply parsing, mood scheduling, sticky note storage,
//! Recycle Bin safety checks, and weather classification.

pub mod action;
pub mod config;
pub mod error;
pub mod geometry;
pub mod i18n;
pub mod mood;
pub mod properties;
pub mod settings;
pub mod sticky_note;
pub mod theme;
pub mod trash_guard;
pub mod weather;

pub use action::{
    normalize_command, parse_action_and_text, AiAction, ParsedReply, DEFAULT_SYSTEM_PROMPT,
    UNINTERRUPTABLE_BEHAVIORS,
};
pub use config::{
    render_system_prompt, strip_json_line_comments, AiConfig, AiProviderConfig,
    DEFAULT_CONFIG_PATH, DEFAULT_PROVIDERS_PATH,
};
pub use error::CoreError;
pub use geometry::{Point, Rect};
pub use i18n::AiMessages;
pub use mood::{MoodBlock, MoodSchedule, MoodTransition};
pub use settings::{AllowedFlag, ScalingFilter, ShimejiSettings, DEFAULT_SETTINGS_PATH};
pub use sticky_note::{normalize_note_text, StickyNoteStore, MAX_NOTE_LENGTH};
pub use theme::{RgbaColor, ThemeConfig, ThemePreset, DEFAULT_THEME_PATH};
pub use trash_guard::{strip_windows_verbatim_prefix, SafetyResult, TrashSafetyGuard};
pub use weather::WeatherCondition;
