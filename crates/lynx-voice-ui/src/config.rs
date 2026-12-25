//! Settings panel labels, clipboard and desktop notifications.
#[cfg(unix)]
use std::process::Command;
pub use voice_config::{TriggerMode, UserSettings, load_settings};

/// Common hotkey presets shown in the Settings panel.
pub const HOTKEY_PRESETS: &[(&str, &str)] = &[
    ("F8", "F8"),
    ("F9", "F9"),
    #[cfg(windows)]
    ("F7", "F7"),
    #[cfg(windows)]
    ("F10", "F10"),
    #[cfg(windows)]
    ("F11", "F11"),
    #[cfg(all(unix, not(target_os = "macos")))]
    ("Control_R", "右 Ctrl"),
    #[cfg(all(unix, not(target_os = "macos")))]
    ("Alt_R", "右 Alt"),
    #[cfg(all(unix, not(target_os = "macos")))]
    ("Pause", "Pause"),
    #[cfg(target_os = "macos")]
    ("Control_R", "右 Control"),
    #[cfg(target_os = "macos")]
    ("Alt_R", "右 Option"),
    #[cfg(target_os = "macos")]
    ("Super_R", "右 Command"),
];

/// Converts an XKB/Fcitx key name into a concise user-facing label.
pub fn display_hotkey(key: &str) -> String {
    let trimmed = key.trim();
    for (id, label) in HOTKEY_PRESETS {
        if id.eq_ignore_ascii_case(trimmed) {
            return (*label).to_owned();
        }
    }
    let mac = cfg!(target_os = "macos");
    match trimmed {
        "Control_R" => {
            if mac {
                "右 Control".to_owned()
            } else {
                "右 Ctrl".to_owned()
            }
        }
        "Alt_R" => {
            if mac {
                "右 Option".to_owned()
            } else {
                "右 Alt".to_owned()
            }
        }
        "Control_L" => {
            if mac {
                "左 Control".to_owned()
            } else {
                "左 Ctrl".to_owned()
            }
        }
        "Alt_L" => {
            if mac {
                "左 Option".to_owned()
            } else {
                "左 Alt".to_owned()
            }
        }
        "Super_L" => {
            if mac {
                "左 Command".to_owned()
            } else {
                "左 Super".to_owned()
            }
        }
        "Super_R" => {
            if mac {
                "右 Command".to_owned()
            } else {
                "右 Super".to_owned()
            }
        }
        "Shift_L" => "左 Shift".to_owned(),
        "Shift_R" => "右 Shift".to_owned(),
        "" => "F8".to_owned(),
        other => other.to_owned(),
    }
}

/// Saves settings atomically (temp file + rename) and asks Fcitx5 to reload config.
pub fn save_settings(settings: &UserSettings) -> Result<(), String> {
    voice_config::save_settings_to(&voice_config::config_file_path(), settings)?;
    #[cfg(target_os = "linux")]
    reload_fcitx5_config();
    Ok(())
}

#[cfg(target_os = "linux")]
fn reload_fcitx5_config() {
    // `fcitx5-remote -r` only reloads main config, NOT addon configs like `lynxvoice`.
    // Call `Controller1.ReloadAddonConfig("lynxvoice")` directly for instant hot-reload.
    let ok = Command::new("busctl")
        .args([
            "--user",
            "call",
            "org.fcitx.Fcitx5",
            "/controller",
            "org.fcitx.Fcitx.Controller1",
            "ReloadAddonConfig",
            "s",
            "lynxvoice",
        ])
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        let _ = Command::new("fcitx5-remote").arg("-r").status();
    }
}

#[cfg(windows)]
pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut cb| cb.set_text(text))
        .map_err(|_| "复制失败".to_owned())
}
#[cfg(target_os = "macos")]
pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new("pbcopy")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("复制失败：{e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| format!("复制失败：{e}"))?;
    }
    let status = child.wait().map_err(|e| format!("复制失败：{e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("复制失败".to_owned())
    }
}
#[cfg(all(unix, not(target_os = "macos")))]
pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("复制失败：{e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| format!("复制失败：{e}"))?;
    }
    let status = child.wait().map_err(|e| format!("复制失败：{e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("复制失败".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_hotkey_maps_friendly_labels() {
        if cfg!(target_os = "macos") {
            assert_eq!(display_hotkey("Control_R"), "右 Control");
            assert_eq!(display_hotkey("Alt_R"), "右 Option");
            assert_eq!(display_hotkey("Super_R"), "右 Command");
        } else {
            assert_eq!(display_hotkey("Control_R"), "右 Ctrl");
            assert_eq!(display_hotkey("Alt_R"), "右 Alt");
        }
        assert_eq!(display_hotkey("F8"), "F8");
        assert_eq!(display_hotkey("F12"), "F12");
        assert_eq!(display_hotkey(""), "F8");
    }
}
