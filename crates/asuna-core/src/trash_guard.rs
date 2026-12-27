//! Safety guard preventing critical files or folders from being sent to the Recycle Bin.
//!
//! Mirrors `TrashSafetyGuard.java`, including stripping Windows verbatim prefixes
//! (`\\?\` and `\\?\UNC\`) returned by `std::fs::canonicalize`.

use std::env;
use std::path::{Path, PathBuf};

use crate::i18n::AiMessages;

/// Result of a Recycle Bin safety evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafetyResult {
    pub allowed: bool,
    pub reason: String,
}

impl SafetyResult {
    fn allow() -> Self {
        Self {
            allowed: true,
            reason: "ok".to_string(),
        }
    }

    fn deny(reason: String) -> Self {
        Self {
            allowed: false,
            reason,
        }
    }
}

/// Validates whether a path may be safely moved to the Recycle Bin.
#[derive(Debug, Clone)]
pub struct TrashSafetyGuard {
    shimeji_root: PathBuf,
    shimeji_root_lower: String,
    protected_prefixes_lower: Vec<String>,
    protected_exact_dirs_lower: Vec<String>,
}

impl TrashSafetyGuard {
    /// Creates a guard protecting the given Shimeji root directory and system folders.
    pub fn new(shimeji_root_dir: &Path) -> Self {
        let canonical = resolve_canonical_string(shimeji_root_dir);
        let shimeji_root_lower = normalize_for_compare(&canonical);
        let shimeji_root = PathBuf::from(strip_windows_verbatim_prefix(&canonical));

        let mut protected_prefixes_lower = Vec::new();
        for var in [
            "WINDIR",
            "SystemRoot",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
            "ProgramData",
        ] {
            if let Ok(val) = env::var(var) {
                let norm = normalize_for_compare(&val);
                if !norm.is_empty() && !protected_prefixes_lower.contains(&norm) {
                    protected_prefixes_lower.push(norm);
                }
            }
        }

        let mut protected_exact_dirs_lower = Vec::new();
        if let Ok(user_profile) = env::var("USERPROFILE") {
            let base = normalize_for_compare(&user_profile);
            if !base.is_empty() {
                protected_exact_dirs_lower.push(base.clone());
                for sub in [
                    "desktop",
                    "documents",
                    "downloads",
                    "pictures",
                    "music",
                    "videos",
                    "appdata",
                    "appdata\\local",
                    "appdata\\roaming",
                    "appdata\\local\\temp",
                ] {
                    protected_exact_dirs_lower.push(format!("{base}\\{sub}"));
                }
            }
        }

        Self {
            shimeji_root,
            shimeji_root_lower,
            protected_prefixes_lower,
            protected_exact_dirs_lower,
        }
    }

    /// Creates a guard rooted at the current working directory.
    pub fn for_current_dir() -> Self {
        Self::new(Path::new("."))
    }

    /// Returns the normalized Shimeji root path protected by this guard.
    pub fn shimeji_root(&self) -> &Path {
        &self.shimeji_root
    }

    /// Checks whether an existing file or folder can safely be sent to the Recycle Bin.
    pub fn check(&self, path: &Path, messages: &AiMessages) -> SafetyResult {
        let raw_str = path.to_string_lossy();
        if raw_str.trim().is_empty() {
            return SafetyResult::deny(messages.get("AiSafetyEmptyPath", "empty path"));
        }

        let abs_str = make_absolute_string(path);
        if is_drive_or_unc_root(&abs_str) || is_drive_or_unc_root(&raw_str) {
            return SafetyResult::deny(messages.get("AiSafetyDriveRoot", "protected drive root"));
        }

        if !path.exists() {
            return SafetyResult::deny(messages.get("AiSafetyNotFound", "file not found"));
        }

        let real_str = resolve_canonical_string(path);
        if is_drive_or_unc_root(&real_str) {
            return SafetyResult::deny(messages.get("AiSafetyDriveRoot", "protected drive root"));
        }

        let real_check = self.check_normalized_path(&real_str, messages);
        if !real_check.allowed {
            return real_check;
        }
        self.check_normalized_path(&abs_str, messages)
    }

    /// Evaluates path safety rules without requiring the path to exist on disk.
    pub fn check_path_only(&self, raw_path: &str, messages: &AiMessages) -> SafetyResult {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return SafetyResult::deny(messages.get("AiSafetyEmptyPath", "empty path"));
        }
        let cleaned = strip_windows_verbatim_prefix(trimmed);
        if is_drive_or_unc_root(&cleaned) {
            return SafetyResult::deny(messages.get("AiSafetyDriveRoot", "protected drive root"));
        }
        let abs = make_absolute_string(Path::new(&cleaned));
        if is_drive_or_unc_root(&abs) {
            return SafetyResult::deny(messages.get("AiSafetyDriveRoot", "protected drive root"));
        }
        self.check_normalized_path(&abs, messages)
    }

    fn check_normalized_path(&self, full_path: &str, messages: &AiMessages) -> SafetyResult {
        let lower = normalize_for_compare(full_path);

        // 1. Shimeji root directory, any descendant, or any ancestor containing it
        if is_same_or_descendant(&lower, &self.shimeji_root_lower) {
            return SafetyResult::deny(
                messages.get("AiSafetyShimejiDir", "Shimeji's own files are protected"),
            );
        }
        if is_same_or_descendant(&self.shimeji_root_lower, &lower) {
            return SafetyResult::deny(
                messages.get("AiSafetyContainsShimeji", "this folder contains Shimeji"),
            );
        }

        // 2. Environment-derived system folders
        for prefix in &self.protected_prefixes_lower {
            if is_same_or_descendant(&lower, prefix) {
                return SafetyResult::deny(
                    messages.get("AiSafetySystemDir", "protected system folder"),
                );
            }
        }

        // 3. Standard system folders on any Windows drive letter
        let bytes = lower.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            let rest = &lower[3..];
            for prefix in [
                "windows",
                "program files",
                "program files (x86)",
                "programdata",
                "$recycle.bin",
                "system volume information",
                "recovery",
                "boot",
                "efi",
            ] {
                if rest == prefix || rest.starts_with(&format!("{prefix}\\")) {
                    return SafetyResult::deny(
                        messages.get("AiSafetySystemDir", "protected system folder"),
                    );
                }
            }
            if rest == "users" {
                return SafetyResult::deny(
                    messages.get("AiSafetyUsersRoot", "protected Users folder"),
                );
            }
        }

        // 4. Exact user profile root folders (files inside them remain allowed)
        if self.protected_exact_dirs_lower.iter().any(|d| d == &lower) {
            return SafetyResult::deny(
                messages.get("AiSafetyUserProfileDir", "protected user profile folder"),
            );
        }

        SafetyResult::allow()
    }
}

/// Strips Windows extended-length verbatim prefixes (`\\?\` and `\\?\UNC\`).
pub fn strip_windows_verbatim_prefix(raw: &str) -> String {
    if raw.len() >= 8 && raw[..8].eq_ignore_ascii_case(r"\\?\UNC\") {
        format!(r"\\{}", &raw[8..])
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.to_string()
    }
}

fn resolve_canonical_string(path: &Path) -> String {
    let raw = match std::fs::canonicalize(path) {
        Ok(canon) => canon.to_string_lossy().into_owned(),
        Err(_) => make_absolute_string(path),
    };
    strip_windows_verbatim_prefix(&raw)
}

fn make_absolute_string(path: &Path) -> String {
    let cleaned = strip_windows_verbatim_prefix(&path.to_string_lossy());
    let cleaned_path = Path::new(&cleaned);
    let joined = if cleaned_path.is_absolute() || is_windows_drive_path(&cleaned) {
        cleaned_path.to_path_buf()
    } else {
        env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(cleaned_path)
    };
    strip_windows_verbatim_prefix(&joined.to_string_lossy())
}

fn is_windows_drive_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn normalize_for_compare(raw: &str) -> String {
    let stripped = strip_windows_verbatim_prefix(raw.trim());
    let mut s = stripped.replace('/', "\\").to_ascii_lowercase();
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

fn is_drive_or_unc_root(raw: &str) -> bool {
    let t = strip_windows_verbatim_prefix(raw.trim()).replace('/', "\\");
    if t == "\\" {
        return true;
    }
    let b = t.as_bytes();
    if (b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || (b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\')
    {
        return true;
    }
    if let Some(rest) = t.strip_prefix(r"\\") {
        let parts: Vec<&str> = rest.split('\\').filter(|p| !p.is_empty()).collect();
        return parts.len() <= 2;
    }
    false
}

fn is_same_or_descendant(candidate_lower: &str, dir_lower: &str) -> bool {
    if dir_lower.is_empty() {
        return false;
    }
    candidate_lower == dir_lower || candidate_lower.starts_with(&format!("{dir_lower}\\"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_verbatim_windows_prefixes() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Windows\System32"),
            r"C:\Windows\System32"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\file.txt"),
            r"\\server\share\file.txt"
        );
    }

    #[test]
    fn blocks_drive_roots_system_dirs_and_shimeji_tree() {
        let dir = tempfile::tempdir().unwrap();
        let shimeji_root = dir.path().join("shimeji");
        std::fs::create_dir_all(&shimeji_root).unwrap();
        let guard = TrashSafetyGuard::new(&shimeji_root);
        let msgs = AiMessages::default();

        assert!(!guard.check_path_only(r"C:\", &msgs).allowed);
        assert!(!guard.check_path_only(r"D:", &msgs).allowed);
        assert!(!guard.check_path_only(r"\\server\share", &msgs).allowed);
        assert!(
            !guard
                .check_path_only(r"C:\Windows\System32\cmd.exe", &msgs)
                .allowed
        );
        assert!(
            !guard
                .check_path_only(r"\\?\C:\Program Files\App\a.dll", &msgs)
                .allowed
        );
        assert!(!guard.check_path_only(r"D:\Users", &msgs).allowed);

        // Shimeji root, child, and parent must be blocked
        let child = shimeji_root.join("conf").join("ai_config.properties");
        assert!(
            !guard
                .check_path_only(&shimeji_root.to_string_lossy(), &msgs)
                .allowed
        );
        assert!(
            !guard
                .check_path_only(&child.to_string_lossy(), &msgs)
                .allowed
        );
        assert!(
            !guard
                .check_path_only(&dir.path().to_string_lossy(), &msgs)
                .allowed
        );
    }

    #[test]
    fn allows_regular_temp_file_and_denies_missing_file() {
        let dir_shimeji = tempfile::tempdir().unwrap();
        let dir_user = tempfile::tempdir().unwrap();
        let guard = TrashSafetyGuard::new(dir_shimeji.path());
        let msgs = AiMessages::default();

        let temp_file = dir_user.path().join("old.tmp");
        std::fs::write(&temp_file, "junk").unwrap();
        assert!(guard.check(&temp_file, &msgs).allowed);

        let missing = dir_user.path().join("does_not_exist.tmp");
        assert!(!guard.check(&missing, &msgs).allowed);
    }

    #[test]
    fn blocks_exact_user_profile_desktop_but_allows_file_inside() {
        if let Ok(profile) = env::var("USERPROFILE") {
            let dir_shimeji = tempfile::tempdir().unwrap();
            let guard = TrashSafetyGuard::new(dir_shimeji.path());
            let msgs = AiMessages::default();
            let desktop = format!(r"{profile}\Desktop");
            let desktop_file = format!(r"{profile}\Desktop\trash.txt");
            assert!(!guard.check_path_only(&desktop, &msgs).allowed);
            assert!(guard.check_path_only(&desktop_file, &msgs).allowed);
        }
    }
}
