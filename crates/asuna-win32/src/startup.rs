//! Safe Windows "Run on Startup" toggle using `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use std::path::Path;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const STARTUP_APPROVED_RUN_KEY: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// Formats the startup command line for `exe_path`, optionally pinning `--base-dir`.
pub fn format_startup_command(exe_path: &Path, base_dir: Option<&Path>) -> String {
    let exe_str = normalize_abs(exe_path);
    match base_dir {
        Some(dir) if !dir.as_os_str().is_empty() => {
            let dir_str = normalize_abs(dir);
            format!("\"{exe_str}\" --base-dir \"{dir_str}\"")
        }
        _ => format!("\"{exe_str}\""),
    }
}

fn normalize_abs(path: &Path) -> String {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy();
    s.strip_prefix(r"\\?\")
        .unwrap_or(&s)
        .trim_end_matches(['\\', '/'])
        .to_string()
}

/// Parses `reg query HKCU\...\Run` output and returns value names owned by this Shimeji app
/// (legacy `"ShimejiRust"` or any `"Shimeji*"` entry targeting `shimeji.exe` or `asuna-app.exe`).
pub fn find_shimeji_run_entries(reg_query_output: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in reg_query_output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("HKEY_") {
            continue;
        }
        let Some((name_part, rest)) = trimmed.split_once("REG_SZ") else {
            continue;
        };
        let name = name_part.trim();
        let data_lower = rest.trim().to_ascii_lowercase();
        let is_legacy_name = name.eq_ignore_ascii_case("ShimejiRust");
        let is_shimeji_rust_target = name.to_ascii_lowercase().starts_with("shimeji")
            && (data_lower.contains("shimeji.exe") || data_lower.contains("asuna-app.exe"));
        if is_legacy_name || is_shimeji_rust_target {
            found.push(name.to_string());
        }
    }
    found
}

/// Returns `true` when `value_name` exists in the current user's Windows Run registry key.
#[cfg(windows)]
pub fn is_run_on_startup_enabled(value_name: &str) -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    Command::new("reg")
        .args(["query", RUN_KEY, "/v", value_name])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|o| o.status.success())
}

#[cfg(not(windows))]
pub fn is_run_on_startup_enabled(_value_name: &str) -> bool {
    false
}

/// Returns `true` if `preferred_value_name` or any Shimeji Rust entry exists in the Run key.
#[cfg(windows)]
pub fn is_shimeji_startup_enabled(preferred_value_name: &str) -> bool {
    if is_run_on_startup_enabled(preferred_value_name) {
        return true;
    }
    query_run_key_output()
        .map(|out| !find_shimeji_run_entries(&out).is_empty())
        .unwrap_or(false)
}

#[cfg(not(windows))]
pub fn is_shimeji_startup_enabled(_preferred_value_name: &str) -> bool {
    false
}

/// Enables or disables automatic launch at Windows sign-in for the current user.
#[cfg(windows)]
pub fn set_run_on_startup(value_name: &str, exe_path: &Path, enabled: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let mut cmd = Command::new("reg");
    cmd.creation_flags(CREATE_NO_WINDOW);
    if enabled {
        let quoted = format_startup_command(exe_path, None);
        cmd.args([
            "add", RUN_KEY, "/v", value_name, "/t", "REG_SZ", "/d", &quoted, "/f",
        ]);
    } else {
        cmd.args(["delete", RUN_KEY, "/v", value_name, "/f"]);
    }
    let out = cmd.output().map_err(|e| format!("reg.exe failed: {e}"))?;
    if !enabled || out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(not(windows))]
pub fn set_run_on_startup(
    _value_name: &str,
    _exe_path: &Path,
    _enabled: bool,
) -> Result<(), String> {
    Ok(())
}

/// Enables or disables Shimeji auto-start under `value_name`, removing stale/duplicate Shimeji Rust
/// entries and pinning `--base-dir` so assets load regardless of the working directory.
#[cfg(windows)]
pub fn set_shimeji_run_on_startup(
    value_name: &str,
    exe_path: &Path,
    base_dir: &Path,
    enabled: bool,
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    if let Some(output) = query_run_key_output() {
        for old_name in find_shimeji_run_entries(&output) {
            if !enabled || old_name != value_name {
                let _ = Command::new("reg")
                    .args(["delete", RUN_KEY, "/v", &old_name, "/f"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            }
        }
    }

    if enabled {
        let cmd_str = format_startup_command(exe_path, Some(base_dir));
        let out = Command::new("reg")
            .args([
                "add", RUN_KEY, "/v", value_name, "/t", "REG_SZ", "/d", &cmd_str, "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("reg.exe failed: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        // Clear any disabled flag left in Task Manager's StartupApproved\Run key
        let _ = Command::new("reg")
            .args(["delete", STARTUP_APPROVED_RUN_KEY, "/v", value_name, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    } else {
        let _ = Command::new("reg")
            .args(["delete", RUN_KEY, "/v", value_name, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn set_shimeji_run_on_startup(
    _value_name: &str,
    _exe_path: &Path,
    _base_dir: &Path,
    _enabled: bool,
) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
fn query_run_key_output() -> Option<String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let out = Command::new("reg")
        .args(["query", RUN_KEY])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_startup_command_quotes_exe_and_base_dir() {
        let exe = Path::new(r"C:\Apps\Shimeji\shimeji.exe");
        let dir = Path::new(r"C:\Apps\Shimeji");
        assert_eq!(
            format_startup_command(exe, None),
            r#""C:\Apps\Shimeji\shimeji.exe""#
        );
        assert_eq!(
            format_startup_command(exe, Some(dir)),
            r#""C:\Apps\Shimeji\shimeji.exe" --base-dir "C:\Apps\Shimeji""#
        );
    }

    #[test]
    fn find_shimeji_run_entries_matches_only_rust_entries() {
        let sample = r#"
HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run
    Discord    REG_SZ    "C:\Discord\Update.exe" --processStart Discord.exe
    ShimejiRust    REG_SZ    "C:\foo\asuna-app.exe"
    Shimeji Asuna    REG_SZ    "C:\foo\shimeji.exe" --base-dir "C:\foo"
    Shimeji Old    REG_SZ    "C:\Program Files\Java\javaw.exe" -jar Shimeji.jar
    Shimeji Miku    REG_SZ    "C:\foo\asuna-app.exe" --base-dir "C:\foo"
"#;
        let matches = find_shimeji_run_entries(sample);
        assert_eq!(
            matches,
            vec!["ShimejiRust", "Shimeji Asuna", "Shimeji Miku"]
        );
    }
}
