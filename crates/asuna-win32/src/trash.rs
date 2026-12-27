//! Safe Windows Recycle Bin service integrated with [`TrashSafetyGuard`].
//!
//! SAFETY RULE: This module NEVER calls `std::fs::remove_file` or `std::fs::remove_dir*`.
//! It uses `SHFileOperationW` exclusively with `FO_DELETE | FOF_ALLOWUNDO`.

use std::path::{Path, PathBuf};

use asuna_core::{strip_windows_verbatim_prefix, AiMessages, TrashSafetyGuard};

/// Result of attempting to move a single file or directory to the Recycle Bin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashResult {
    pub success: bool,
    pub message: String,
    pub method: String,
}

/// Abstract Recycle Bin service enabling deterministic mock testing.
pub trait FileTrashService: Send + Sync {
    /// Moves `path` to the OS Recycle Bin (never permanent deletion).
    fn move_to_trash(&self, path: &Path) -> TrashResult;
}

/// Native Windows Recycle Bin adapter backed by `shell32.dll::SHFileOperationW`.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsFileTrashService;

impl WindowsFileTrashService {
    /// Creates a new Windows Recycle Bin adapter.
    pub const fn new() -> Self {
        Self
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
impl FileTrashService for WindowsFileTrashService {
    fn move_to_trash(&self, path: &Path) -> TrashResult {
        if !path.exists() {
            return TrashResult {
                success: false,
                message: "File does not exist".to_string(),
                method: "none".to_string(),
            };
        }

        let abs = match std::fs::canonicalize(path) {
            Ok(p) => strip_windows_verbatim_prefix(&p.to_string_lossy()),
            Err(_) => {
                let fallback = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    std::env::current_dir()
                        .unwrap_or_else(|_| PathBuf::from("."))
                        .join(path)
                };
                strip_windows_verbatim_prefix(&fallback.to_string_lossy())
            }
        };

        if abs.is_empty() {
            return TrashResult {
                success: false,
                message: "Empty path".to_string(),
                method: "SHFileOperationW".to_string(),
            };
        }

        // SHFileOperationW requires a double-NUL-terminated UTF-16LE string list.
        let mut wide: Vec<u16> = abs.encode_utf16().collect();
        wide.push(0);
        wide.push(0);

        use windows::core::PCWSTR;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Shell::{
            SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
            FO_DELETE, SHFILEOPSTRUCTW,
        };

        let mut op = SHFILEOPSTRUCTW {
            hwnd: HWND::default(),
            wFunc: FO_DELETE,
            pFrom: PCWSTR(wide.as_ptr()),
            pTo: PCWSTR::null(),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
            ..Default::default()
        };

        let rc = unsafe { SHFileOperationW(&mut op) };
        if rc == 0 && !op.fAnyOperationsAborted.as_bool() {
            TrashResult {
                success: true,
                message: "Moved to Windows Recycle Bin".to_string(),
                method: "SHFileOperationW".to_string(),
            }
        } else {
            TrashResult {
                success: false,
                message: format!(
                    "SHFileOperationW failed (rc={rc}, aborted={})",
                    op.fAnyOperationsAborted.as_bool()
                ),
                method: "SHFileOperationW".to_string(),
            }
        }
    }
}

#[cfg(not(windows))]
impl FileTrashService for WindowsFileTrashService {
    fn move_to_trash(&self, _path: &Path) -> TrashResult {
        TrashResult {
            success: false,
            message: "Recycle Bin is only implemented on Windows".to_string(),
            method: "unsupported".to_string(),
        }
    }
}

/// Outcome of validating and trashing a batch of dropped files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SafeBatchTrashOutcome {
    pub eaten: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub rejected: Vec<PathBuf>,
    pub reject_reason: Option<String>,
}

/// Validates every file in `files` against `guard` before moving any file to the Recycle Bin.
///
/// Follows the all-or-nothing safety contract: if any item is protected, zero files are moved.
pub fn trash_files_safely<S: FileTrashService>(
    files: &[PathBuf],
    guard: &TrashSafetyGuard,
    service: &S,
    messages: &AiMessages,
) -> SafeBatchTrashOutcome {
    let mut outcome = SafeBatchTrashOutcome::default();
    if files.is_empty() {
        return outcome;
    }

    for path in files {
        let check = guard.check(path, messages);
        if !check.allowed {
            outcome.rejected.push(path.clone());
            if outcome.reject_reason.is_none() {
                outcome.reject_reason = Some(check.reason);
            }
        }
    }

    if !outcome.rejected.is_empty() {
        return outcome;
    }

    for path in files {
        let res = service.move_to_trash(path);
        if res.success {
            outcome.eaten.push(path.clone());
        } else {
            outcome.failed.push((path.clone(), res.message));
        }
    }

    outcome
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct MockTrash {
        moved: Mutex<Vec<PathBuf>>,
    }

    impl FileTrashService for MockTrash {
        fn move_to_trash(&self, path: &Path) -> TrashResult {
            self.moved.lock().unwrap().push(path.to_path_buf());
            TrashResult {
                success: true,
                message: "mock ok".to_string(),
                method: "mock".to_string(),
            }
        }
    }

    #[test]
    fn batch_trash_handles_single_multiple_and_mixed_rejection() {
        let fake_root = tempfile::tempdir().unwrap();
        let f1 = tempfile::NamedTempFile::new().unwrap();
        let f2 = tempfile::NamedTempFile::new().unwrap();
        let guard = TrashSafetyGuard::new(fake_root.path());
        let msgs = AiMessages::default();
        let mock = MockTrash {
            moved: Mutex::new(Vec::new()),
        };

        let single = trash_files_safely(&[f1.path().to_path_buf()], &guard, &mock, &msgs);
        assert_eq!(single.eaten.len(), 1);
        assert!(single.rejected.is_empty());

        let multi = trash_files_safely(
            &[f1.path().to_path_buf(), f2.path().to_path_buf()],
            &guard,
            &mock,
            &msgs,
        );
        assert_eq!(multi.eaten.len(), 2);
        assert!(multi.rejected.is_empty());

        mock.moved.lock().unwrap().clear();
        let mixed = trash_files_safely(
            &[f1.path().to_path_buf(), PathBuf::from(r"C:\Windows")],
            &guard,
            &mock,
            &msgs,
        );
        assert!(mock.moved.lock().unwrap().is_empty());
        assert_eq!(mixed.rejected.len(), 1);
        assert!(mixed
            .reject_reason
            .unwrap_or_default()
            .contains("protected"));
    }

    #[test]
    fn missing_file_returns_failure_without_panicking() {
        let res = WindowsFileTrashService::new()
            .move_to_trash(Path::new(r"C:\__definitely_missing_asuna_file__.tmp"));
        assert!(!res.success);
        assert_eq!(res.method, "none");
    }

    #[cfg(windows)]
    #[test]
    fn windows_recycle_bin_moves_temp_file_safely() {
        let tmp = tempfile::Builder::new()
            .prefix("asuna-rust-trash-test-")
            .suffix(".tmp")
            .tempfile()
            .unwrap();
        let path = tmp.into_temp_path().keep().unwrap();
        assert!(path.exists());

        let res = WindowsFileTrashService::new().move_to_trash(&path);
        assert!(res.success, "expected Recycle Bin success, got: {res:?}");
        assert_eq!(res.method, "SHFileOperationW");
        assert!(!path.exists(), "file should have moved to the Recycle Bin");
    }
}
