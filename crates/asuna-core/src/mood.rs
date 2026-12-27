//! Time-of-day mood schedule with hot-reload support.
//!
//! Mirrors `MoodScheduleManager.java`, using explicit hour injection for
//! deterministic unit testing.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::i18n::AiMessages;

/// A single time-of-day mood configuration block.
#[derive(Debug, Clone, PartialEq)]
pub struct MoodBlock {
    pub name: String,
    pub start_hour: u8,
    pub end_hour: u8,
    pub default_animation: String,
    pub idle_frequency_multiplier: f64,
    pub ollama_tone_hint: String,
    pub fallback_messages: Vec<String>,
}

impl MoodBlock {
    /// Constructs a normalized [`MoodBlock`] with safe clamping.
    pub fn new(
        name: impl Into<String>,
        start_hour: i32,
        end_hour: i32,
        default_animation: impl Into<String>,
        idle_frequency_multiplier: f64,
        ollama_tone_hint: impl Into<String>,
        fallback_messages: Vec<String>,
    ) -> Self {
        let raw_name = name.into();
        let name = if raw_name.trim().is_empty() {
            "DEFAULT".to_string()
        } else {
            raw_name.trim().to_string()
        };

        let raw_anim = default_animation.into();
        let default_animation = if raw_anim.trim().is_empty() {
            "WAVE".to_string()
        } else {
            raw_anim.trim().to_ascii_uppercase()
        };

        let mult = if idle_frequency_multiplier.is_finite() {
            idle_frequency_multiplier.clamp(0.1, 3.0)
        } else {
            1.0
        };

        Self {
            name,
            start_hour: clamp_hour(start_hour),
            end_hour: clamp_hour(end_hour),
            default_animation,
            idle_frequency_multiplier: mult,
            ollama_tone_hint: ollama_tone_hint.into().trim().to_string(),
            fallback_messages,
        }
    }

    /// Returns `true` when `hour` (0..=23) falls inside `[start_hour, end_hour)`,
    /// handling midnight wrap-around blocks such as `23 -> 6`.
    pub fn matches_hour(&self, hour: u8) -> bool {
        let h = hour % 24;
        if self.start_hour == self.end_hour {
            return true;
        }
        if self.start_hour < self.end_hour {
            h >= self.start_hour && h < self.end_hour
        } else {
            h >= self.start_hour || h < self.end_hour
        }
    }

    /// Picks a fallback message using `index` modulo the available list.
    pub fn pick_fallback_message(&self, index: usize, messages: &AiMessages) -> String {
        if self.fallback_messages.is_empty() {
            return messages.get("AiDefaultSpeech", "I am right here watching you~");
        }
        self.fallback_messages[index % self.fallback_messages.len()].clone()
    }
}

/// Transition emitted strictly once when the active mood block changes.
#[derive(Debug, Clone, PartialEq)]
pub struct MoodTransition {
    pub previous: Option<MoodBlock>,
    pub current: MoodBlock,
}

#[derive(Debug, Serialize, Deserialize)]
struct RawMoodFile {
    #[serde(default)]
    blocks: Vec<RawMoodBlock>,
}

#[derive(Debug, Serialize, Deserialize)]
struct RawMoodBlock {
    #[serde(default)]
    name: String,
    #[serde(rename = "startHour", default)]
    start_hour: i32,
    #[serde(rename = "endHour", default)]
    end_hour: i32,
    #[serde(rename = "defaultAnimation", default = "default_animation")]
    default_animation: String,
    #[serde(rename = "idleFrequencyMultiplier", default = "default_multiplier")]
    idle_frequency_multiplier: f64,
    #[serde(rename = "ollamaToneHint", default)]
    ollama_tone_hint: String,
    #[serde(rename = "fallbackMessages", default)]
    fallback_messages: Vec<String>,
}

fn default_animation() -> String {
    "WAVE".to_string()
}

fn default_multiplier() -> f64 {
    1.0
}

/// Stateful mood schedule manager supporting JSON hot-reload.
#[derive(Debug, Clone)]
pub struct MoodSchedule {
    schedule_file: PathBuf,
    enabled: bool,
    blocks: Vec<MoodBlock>,
    current_mood: Option<MoodBlock>,
    last_modified: Option<SystemTime>,
}

impl MoodSchedule {
    /// Creates a new schedule and immediately attempts to load `schedule_file`.
    pub fn load(schedule_file: PathBuf, enabled: bool, messages: &AiMessages) -> Self {
        let mut sched = Self {
            schedule_file,
            enabled,
            blocks: Vec::new(),
            current_mood: None,
            last_modified: None,
        };
        sched.reload_from_disk(messages);
        sched
    }

    /// Saves mood schedule blocks to `path` as pretty-printed UTF-8 JSON.
    pub fn save_blocks_to_path(blocks: &[MoodBlock], path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let raw = RawMoodFile {
            blocks: blocks
                .iter()
                .map(|b| RawMoodBlock {
                    name: b.name.clone(),
                    start_hour: b.start_hour as i32,
                    end_hour: b.end_hour as i32,
                    default_animation: b.default_animation.clone(),
                    idle_frequency_multiplier: b.idle_frequency_multiplier,
                    ollama_tone_hint: b.ollama_tone_hint.clone(),
                    fallback_messages: b.fallback_messages.clone(),
                })
                .collect(),
        };
        let json = serde_json::to_string_pretty(&raw).map_err(std::io::Error::other)?;
        fs::write(path, json)
    }

    /// Parses a mood schedule JSON string into [`MoodBlock`]s.
    pub fn parse_json(json: &str) -> Result<Vec<MoodBlock>, serde_json::Error> {
        let raw: RawMoodFile = serde_json::from_str(json)?;
        let blocks = raw
            .blocks
            .into_iter()
            .filter(|b| !b.name.trim().is_empty())
            .map(|b| {
                let msgs = b
                    .fallback_messages
                    .into_iter()
                    .map(|m| m.trim().to_string())
                    .filter(|m| !m.is_empty())
                    .collect();
                MoodBlock::new(
                    b.name,
                    b.start_hour,
                    b.end_hour,
                    b.default_animation,
                    b.idle_frequency_multiplier,
                    b.ollama_tone_hint,
                    msgs,
                )
            })
            .collect();
        Ok(blocks)
    }

    /// Returns the 4 built-in default mood blocks.
    pub fn default_blocks(messages: &AiMessages) -> Vec<MoodBlock> {
        vec![
            MoodBlock::new(
                "MORNING_ENERGETIC",
                6,
                12,
                "MOOD_STRETCH",
                1.25,
                "energetic, cheerful, encouraging morning vibe",
                vec![messages.get(
                    "AiMoodFallbackMorning",
                    "Good morning! Ready to tackle today with full energy~",
                )],
            ),
            MoodBlock::new(
                "AFTERNOON_FOCUS",
                12,
                18,
                "SIT",
                0.9,
                "focused, supportive, lightly witty afternoon vibe",
                vec![messages.get(
                    "AiMoodFallbackAfternoon",
                    "Afternoon focus mode on! Keeping an eye on your progress.",
                )],
            ),
            MoodBlock::new(
                "EVENING_CHILL",
                18,
                23,
                "DANGLE",
                1.0,
                "relaxed, playful, cozy evening vibe",
                vec![messages.get(
                    "AiMoodFallbackEvening",
                    "Cozy evening time... perfect to chill or play one more match!",
                )],
            ),
            MoodBlock::new(
                "LATE_NIGHT_SLEEPY",
                23,
                6,
                "MOOD_YAWN",
                0.55,
                "sleepy, cozy, gently teasing about staying up late",
                vec![messages.get(
                    "AiMoodFallbackLateNight",
                    "*yawn*... It is getting late, huh? Go get some sleep!",
                )],
            ),
        ]
    }

    /// Reloads blocks from disk, falling back to built-in defaults if missing or invalid.
    /// Returns `true` if valid blocks were loaded from disk.
    pub fn reload_from_disk(&mut self, messages: &AiMessages) -> bool {
        if !self.schedule_file.is_file() {
            self.blocks = Self::default_blocks(messages);
            self.last_modified = None;
            info!(
                file = %self.schedule_file.display(),
                "Mood schedule file not found; using built-in defaults"
            );
            return false;
        }

        let modified = file_modified(&self.schedule_file);
        match fs::read_to_string(&self.schedule_file) {
            Ok(json) => match Self::parse_json(&json) {
                Ok(parsed) if !parsed.is_empty() => {
                    info!(
                        count = parsed.len(),
                        file = %self.schedule_file.display(),
                        "Loaded mood schedule blocks"
                    );
                    self.blocks = parsed;
                    self.last_modified = modified;
                    true
                }
                Ok(_) => {
                    warn!("Mood schedule JSON had no valid blocks; using built-in defaults");
                    self.blocks = Self::default_blocks(messages);
                    self.last_modified = modified;
                    false
                }
                Err(err) => {
                    warn!(%err, "Failed to parse mood schedule JSON; using built-in defaults");
                    self.blocks = Self::default_blocks(messages);
                    self.last_modified = modified;
                    false
                }
            },
            Err(err) => {
                warn!(%err, "Failed to read mood schedule file; using built-in defaults");
                self.blocks = Self::default_blocks(messages);
                self.last_modified = modified;
                false
            }
        }
    }

    /// Reloads the file from disk only if its modification timestamp has changed.
    pub fn reload_if_modified(&mut self, messages: &AiMessages) -> bool {
        if !self.schedule_file.is_file() {
            return false;
        }
        let modified = file_modified(&self.schedule_file);
        if modified.is_some() && modified != self.last_modified {
            return self.reload_from_disk(messages);
        }
        false
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn blocks(&self) -> &[MoodBlock] {
        &self.blocks
    }

    pub fn current_mood(&self) -> Option<&MoodBlock> {
        self.current_mood.as_ref()
    }

    pub fn current_tone_hint(&self) -> &str {
        self.current_mood
            .as_ref()
            .map(|m| m.ollama_tone_hint.as_str())
            .unwrap_or("")
    }

    pub fn idle_frequency_multiplier(&self) -> f64 {
        self.current_mood
            .as_ref()
            .map(|m| m.idle_frequency_multiplier)
            .unwrap_or(1.0)
    }

    /// Resolves the matching block for `hour` (0..=23).
    pub fn resolve_mood_for_hour(&self, hour: u8) -> Option<&MoodBlock> {
        self.blocks
            .iter()
            .find(|b| b.matches_hour(hour))
            .or_else(|| self.blocks.first())
    }

    /// Evaluates `hour` against the active schedule, emitting a [`MoodTransition`]
    /// strictly once per transition to a different block name (case-insensitive).
    pub fn check_hour(&mut self, hour: u8) -> Option<MoodTransition> {
        if !self.enabled {
            return None;
        }
        let next = self.resolve_mood_for_hour(hour)?.clone();
        if let Some(ref prev) = self.current_mood {
            if prev.name.eq_ignore_ascii_case(&next.name) {
                return None;
            }
        }
        let previous = self.current_mood.replace(next.clone());
        Some(MoodTransition {
            previous,
            current: next,
        })
    }
}

fn clamp_hour(h: i32) -> u8 {
    if h < 0 {
        0
    } else if h > 23 {
        (h % 24) as u8
    } else {
        h as u8
    }
}

fn file_modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_midnight_wrap_around_and_transitions_once() {
        let msgs = AiMessages::default();
        let mut sched = MoodSchedule::load(PathBuf::from("nonexistent_mood.json"), true, &msgs);
        assert_eq!(sched.blocks().len(), 4);

        let t1 = sched.check_hour(23).unwrap();
        assert!(t1.previous.is_none());
        assert_eq!(t1.current.name, "LATE_NIGHT_SLEEPY");

        // Same block at 02:00 must not re-fire
        assert!(sched.check_hour(2).is_none());

        let t2 = sched.check_hour(7).unwrap();
        assert_eq!(t2.previous.as_ref().unwrap().name, "LATE_NIGHT_SLEEPY");
        assert_eq!(t2.current.name, "MORNING_ENERGETIC");
    }

    #[test]
    fn loads_real_workspace_mood_schedule_json() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("conf")
            .join("mood_schedule.json");
        let msgs = AiMessages::default();
        let sched = MoodSchedule::load(path, true, &msgs);
        assert_eq!(sched.blocks().len(), 4);
        assert_eq!(
            sched.resolve_mood_for_hour(14).map(|b| b.name.as_str()),
            Some("AFTERNOON_FOCUS")
        );
        assert_eq!(
            sched.resolve_mood_for_hour(1).map(|b| b.name.as_str()),
            Some("LATE_NIGHT_SLEEPY")
        );
    }

    #[test]
    fn hot_reloads_when_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mood.json");
        let v1 =
            r#"{"blocks":[{"name":"A","startHour":0,"endHour":24,"defaultAnimation":"wave"}]}"#;
        fs::write(&file, v1).unwrap();

        let msgs = AiMessages::default();
        let mut sched = MoodSchedule::load(file.clone(), true, &msgs);
        assert_eq!(sched.blocks()[0].name, "A");
        assert_eq!(sched.blocks()[0].default_animation, "WAVE");

        // Invalid JSON falls back cleanly without panicking
        fs::write(&file, "{broken json").unwrap();
        sched.reload_from_disk(&msgs);
        assert_eq!(sched.blocks().len(), 4);

        // Save/load round-trip preserves edited blocks
        let custom = vec![MoodBlock::new(
            "STUDY_TIME",
            9,
            17,
            "SIT",
            1.1,
            "focused",
            vec!["Bora focar!".into()],
        )];
        MoodSchedule::save_blocks_to_path(&custom, &file).unwrap();
        let reloaded = MoodSchedule::load(file, true, &msgs);
        assert_eq!(reloaded.blocks().len(), 1);
        assert_eq!(reloaded.blocks()[0].name, "STUDY_TIME");
        assert_eq!(reloaded.blocks()[0].fallback_messages, vec!["Bora focar!"]);
    }
}
