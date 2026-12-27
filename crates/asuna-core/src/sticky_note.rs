//! Lightweight UTF-8 JSON persistence store for Asuna's quick sticky note.
//!
//! Mirrors `StickyNoteStore.java`. Never deletes files; clears by writing `{"text":""}`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// Maximum normalized length of a sticky note in Unicode scalar values.
pub const MAX_NOTE_LENGTH: usize = 120;

#[derive(Debug, Serialize)]
struct StoredNote<'a> {
    text: &'a str,
    #[serde(rename = "updatedAt")]
    updated_at: u64,
}

#[derive(Debug, Serialize)]
struct EmptyNote<'a> {
    text: &'a str,
}

#[derive(Debug, Deserialize)]
struct LoadedNote {
    #[serde(default)]
    text: String,
}

/// Normalizes user-provided note text: collapses whitespace, trims, and truncates
/// safely beyond [`MAX_NOTE_LENGTH`] characters with an ellipsis.
pub fn normalize_note_text(raw: &str) -> String {
    let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return String::new();
    }
    if cleaned.chars().count() <= MAX_NOTE_LENGTH {
        return cleaned;
    }
    let limit = MAX_NOTE_LENGTH.saturating_sub(3);
    let prefix: String = cleaned.chars().take(limit).collect();
    let cut_chars = match prefix.rfind(' ') {
        Some(byte_idx) => {
            let char_idx = prefix[..byte_idx].chars().count();
            if char_idx >= MAX_NOTE_LENGTH / 2 {
                char_idx
            } else {
                limit
            }
        }
        None => limit,
    };
    let head: String = cleaned.chars().take(cut_chars).collect();
    format!("{}...", head.trim())
}

/// File-backed persistence for a single active sticky note.
#[derive(Debug, Clone)]
pub struct StickyNoteStore {
    store_file: PathBuf,
}

impl StickyNoteStore {
    /// Creates a store backed by `store_file`.
    pub fn new(store_file: PathBuf) -> Self {
        Self { store_file }
    }

    /// Returns the path of the backing JSON file.
    pub fn path(&self) -> &Path {
        &self.store_file
    }

    /// Saves a normalized note and returns it, or clears and returns `Ok(None)` if blank.
    pub fn save(&self, raw_text: &str) -> Result<Option<String>, CoreError> {
        let normalized = normalize_note_text(raw_text);
        if normalized.is_empty() {
            self.clear()?;
            return Ok(None);
        }
        let updated_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let json = serde_json::to_string(&StoredNote {
            text: &normalized,
            updated_at,
        })?;
        self.write_json(&json)?;
        Ok(Some(normalized))
    }

    /// Loads the persisted note text, or `None` when missing, empty, or unreadable.
    pub fn load(&self) -> Option<String> {
        if !self.store_file.is_file() {
            return None;
        }
        let raw = fs::read_to_string(&self.store_file).ok()?;
        let parsed: LoadedNote = serde_json::from_str(&raw).ok()?;
        let normalized = normalize_note_text(&parsed.text);
        if normalized.is_empty() {
            None
        } else {
            Some(normalized)
        }
    }

    /// Clears the persisted note without deleting the file.
    pub fn clear(&self) -> Result<(), CoreError> {
        if !self.store_file.is_file() {
            return Ok(());
        }
        let json = serde_json::to_string(&EmptyNote { text: "" })?;
        self.write_json(&json)
    }

    fn write_json(&self, json: &str) -> Result<(), CoreError> {
        if let Some(parent) = self.store_file.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent).map_err(|source| CoreError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
        }
        fs::write(&self.store_file, json.as_bytes()).map_err(|source| CoreError::Io {
            path: self.store_file.clone(),
            source,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_whitespace_and_truncates_utf8() {
        assert_eq!(normalize_note_text("  \n\t  "), "");
        assert_eq!(
            normalize_note_text("Comprar\tcafé\n  amanhã"),
            "Comprar café amanhã"
        );

        let long = "Lembrete importante de estudo Rust ".repeat(6);
        let out = normalize_note_text(&long);
        assert!(out.ends_with("..."));
        assert!(out.chars().count() <= MAX_NOTE_LENGTH);
    }

    #[test]
    fn saves_loads_and_clears_without_deleting_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub").join("sticky_note.json");
        let store = StickyNoteStore::new(file.clone());

        assert_eq!(store.load(), None);
        let saved = store.save("Revisar crate asuna-core\nhoje").unwrap();
        assert_eq!(saved.as_deref(), Some("Revisar crate asuna-core hoje"));
        assert_eq!(
            store.load().as_deref(),
            Some("Revisar crate asuna-core hoje")
        );

        store.clear().unwrap();
        assert!(file.is_file());
        assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"text":""}"#);
        assert_eq!(store.load(), None);
    }
}
