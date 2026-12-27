//! Embeds the configured Shimeji icon and PE version metadata into the Windows executable.

use std::fs;
use std::path::Path;

fn sanitize_rc_value(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control() && *c != '"')
        .collect::<String>()
        .trim()
        .to_string()
}

fn read_settings_title_and_set() -> (String, String) {
    let settings_path = Path::new("../../conf/settings.properties");
    let mut name_override = String::new();
    let mut active_set = String::new();

    if let Ok(content) = fs::read_to_string(settings_path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                if key == "ShimejiEENameOverride" {
                    name_override = val.to_string();
                } else if key == "ActiveShimeji" {
                    active_set = val
                        .split('/')
                        .map(str::trim)
                        .find(|s| !s.is_empty())
                        .unwrap_or("")
                        .to_string();
                }
            }
        }
    }

    let mascot_name = if !name_override.is_empty() {
        name_override.as_str()
    } else if !active_set.is_empty() {
        active_set.as_str()
    } else {
        "Shimeji"
    };

    let clean_name = sanitize_rc_value(mascot_name);
    let app_title = if clean_name.is_empty() || clean_name.eq_ignore_ascii_case("shimeji") {
        "Shimeji".to_string()
    } else if clean_name.to_ascii_lowercase().starts_with("shimeji ") {
        clean_name
    } else {
        format!("Shimeji {clean_name}")
    };

    (app_title, sanitize_rc_value(&active_set))
}

fn main() {
    println!("cargo:rerun-if-changed=../../asuna.ico");
    println!("cargo:rerun-if-changed=../../conf/settings.properties");

    #[cfg(windows)]
    {
        let (app_title, active_set) = read_settings_title_and_set();
        let mascot_ico = if !active_set.is_empty() {
            format!("../../img/{active_set}/icon.ico")
        } else {
            String::new()
        };
        let icon_path = if !mascot_ico.is_empty() && Path::new(&mascot_ico).is_file() {
            println!("cargo:rerun-if-changed={mascot_ico}");
            mascot_ico
        } else if Path::new("../../asuna.ico").is_file() {
            "../../asuna.ico".to_string()
        } else {
            String::new()
        };

        let mut res = winres::WindowsResource::new();
        if !icon_path.is_empty() {
            res.set_icon(&icon_path);
        }
        res.set("FileDescription", &app_title);
        res.set("ProductName", &app_title);
        res.set("InternalName", "Shimeji");
        res.set("OriginalFilename", "shimeji.exe");
        if let Err(err) = res.compile() {
            println!("cargo:warning=Could not compile Windows resources (non-fatal): {err}");
        }
    }
}
