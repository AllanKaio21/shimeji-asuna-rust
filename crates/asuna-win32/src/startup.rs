//! Safe Windows "Run on Startup" toggle using `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use std::path::Path;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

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

/// Enables or disables automatic launch at Windows sign-in for the current user.
#[cfg(windows)]
pub fn set_run_on_startup(value_name: &str, exe_path: &Path, enabled: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let mut cmd = Command::new("reg");
    cmd.creation_flags(CREATE_NO_WINDOW);
    if enabled {
        let quoted = format!("\"{}\"", exe_path.display());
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
