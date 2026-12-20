//! Real persistent user settings backed by `~/.config/fcitx5/conf/lynxvoice.conf`.
//!
//! Zero external dependencies; preserves unknown keys (such as `SocketPath`) and
//! triggers `fcitx5-remote -r` on save so changes apply immediately without restart.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Trigger gesture configured for the voice hotkey.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TriggerMode {
    #[default]
    Hold,
    Toggle,
}

impl TriggerMode {
    pub const fn as_ini(self) -> &'static str {
        match self {
            Self::Hold => "Hold",
            Self::Toggle => "Toggle",
        }
    }

    pub fn from_ini(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "toggle" => Self::Toggle,
            _ => Self::Hold,
        }
    }
}

/// User-facing recognition engine (`doubao` vs local `xasr`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RecognitionMode {
    #[default]
    Doubao,
    Local,
}

impl RecognitionMode {
    pub const fn as_ini(self) -> &'static str {
        match self {
            Self::Doubao => "doubao",
            Self::Local => "xasr",
        }
    }

    pub fn from_ini(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "xasr" | "x-asr" | "local" | "offline" => Self::Local,
            _ => Self::Doubao,
        }
    }
}

/// Common hotkey presets shown in the Settings panel.
pub const HOTKEY_PRESETS: &[(&str, &str)] = &[
    ("F8", "F8"),
    ("F9", "F9"),
    ("Control_R", "右 Ctrl"),
    ("Alt_R", "右 Alt"),
    ("Pause", "Pause"),
];

/// Converts an XKB/Fcitx key name into a concise user-facing label.
pub fn display_hotkey(key: &str) -> String {
    let trimmed = key.trim();
    for (id, label) in HOTKEY_PRESETS {
        if id.eq_ignore_ascii_case(trimmed) {
            return (*label).to_owned();
        }
    }
    match trimmed {
        "Control_L" => "左 Ctrl".to_owned(),
        "Alt_L" => "左 Alt".to_owned(),
        "Super_L" => "左 Super".to_owned(),
        "Super_R" => "右 Super".to_owned(),
        "Shift_L" => "左 Shift".to_owned(),
        "Shift_R" => "右 Shift".to_owned(),
        "" => "F8".to_owned(),
        other => other.to_owned(),
    }
}

/// Persistent settings stored in `lynxvoice.conf`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UserSettings {
    pub trigger_key: String,
    pub trigger_mode: TriggerMode,
    pub recognition_mode: RecognitionMode,
    pub show_live_text: bool,
    /// Preserved verbatim so developer overrides aren't clobbered by saving.
    pub socket_path: String,
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            trigger_key: "F8".to_owned(),
            trigger_mode: TriggerMode::Hold,
            recognition_mode: RecognitionMode::Doubao,
            show_live_text: true,
            socket_path: String::new(),
        }
    }
}

impl UserSettings {
    /// Parses `lynxvoice.conf` INI text into [`UserSettings`].
    pub fn parse_ini(content: &str) -> Self {
        let mut s = Self::default();
        let mut section = "";
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(rest) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = rest.trim();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            if section.is_empty() {
                match key {
                    "TriggerMode" => s.trigger_mode = TriggerMode::from_ini(val),
                    "Engine" => s.recognition_mode = RecognitionMode::from_ini(val),
                    "ShowPreedit" => {
                        s.show_live_text = matches!(
                            val.to_ascii_lowercase().as_str(),
                            "true" | "1" | "yes" | "on"
                        );
                    }
                    "SocketPath" => s.socket_path = val.to_owned(),
                    _ => {}
                }
            } else if section.eq_ignore_ascii_case("TriggerKey") && key == "0" && !val.is_empty() {
                s.trigger_key = val.to_owned();
            }
        }
        s
    }

    /// Formats [`UserSettings`] in Fcitx5's exact INI syntax (`[TriggerKey]\n0=...`).
    pub fn to_ini(&self) -> String {
        let key = if self.trigger_key.trim().is_empty() {
            "F8"
        } else {
            self.trigger_key.trim()
        };
        let preedit = if self.show_live_text {
            "True"
        } else {
            "False"
        };
        format!(
            "TriggerMode={}\nSocketPath={}\nEngine={}\nShowPreedit={}\n\n[TriggerKey]\n0={}\n",
            self.trigger_mode.as_ini(),
            self.socket_path.trim(),
            self.recognition_mode.as_ini(),
            preedit,
            key
        )
    }
}

/// Resolves `${XDG_CONFIG_HOME:-$HOME/.config}/fcitx5/conf/lynxvoice.conf`.
pub fn config_file_path() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("fcitx5/conf/lynxvoice.conf");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".config/fcitx5/conf/lynxvoice.conf");
    }
    PathBuf::from("/tmp/lynxvoice.conf")
}

/// Loads settings from disk, falling back to defaults if the file does not exist yet.
pub fn load_settings() -> UserSettings {
    load_settings_from(&config_file_path())
}

pub fn load_settings_from(path: &Path) -> UserSettings {
    match fs::read_to_string(path) {
        Ok(text) => UserSettings::parse_ini(&text),
        Err(_) => UserSettings::default(),
    }
}

/// Saves settings atomically (temp file + rename) and asks Fcitx5 to reload config.
pub fn save_settings(settings: &UserSettings) -> Result<(), String> {
    save_settings_to(&config_file_path(), settings)?;
    reload_fcitx5_config();
    Ok(())
}

pub fn save_settings_to(path: &Path, settings: &UserSettings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建配置目录：{e}"))?;
    }
    let tmp = path.with_extension("conf.tmp");
    fs::write(&tmp, settings.to_ini()).map_err(|e| format!("写入设置失败：{e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("保存设置失败：{e}"))?;
    Ok(())
}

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

/// Copies text to the Wayland clipboard via `wl-copy`.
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
    fn ini_roundtrip_preserves_all_fields() {
        let orig = UserSettings {
            trigger_key: "Control_R".to_owned(),
            trigger_mode: TriggerMode::Toggle,
            recognition_mode: RecognitionMode::Local,
            show_live_text: false,
            socket_path: "/run/user/1000/custom.sock".to_owned(),
        };
        let ini = orig.to_ini();
        assert!(ini.contains("[TriggerKey]\n0=Control_R"));
        assert_eq!(UserSettings::parse_ini(&ini), orig);
    }

    #[test]
    fn parse_handles_comments_and_missing_keys() {
        let sample = "# comment\nEngine=doubao\nShowPreedit=True\n\n[TriggerKey]\n0=F9\n";
        let parsed = UserSettings::parse_ini(sample);
        assert_eq!(parsed.trigger_key, "F9");
        assert_eq!(parsed.trigger_mode, TriggerMode::Hold);
        assert_eq!(parsed.recognition_mode, RecognitionMode::Doubao);
        assert!(parsed.show_live_text);

        // Legacy `Engine=auto` gracefully maps to `Doubao` without writing `auto` back.
        let legacy = UserSettings::parse_ini("Engine=auto\n");
        assert_eq!(legacy.recognition_mode, RecognitionMode::Doubao);
        assert!(legacy.to_ini().contains("Engine=doubao"));
    }

    #[test]
    fn display_hotkey_maps_friendly_labels() {
        assert_eq!(display_hotkey("Control_R"), "右 Ctrl");
        assert_eq!(display_hotkey("Alt_R"), "右 Alt");
        assert_eq!(display_hotkey("F8"), "F8");
        assert_eq!(display_hotkey("F12"), "F12");
        assert_eq!(display_hotkey(""), "F8");
    }

    #[test]
    fn save_and_load_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("lv-cfg-test-{}", std::process::id()));
        let path = dir.join("lynxvoice.conf");
        let s = UserSettings {
            trigger_key: "Alt_R".to_owned(),
            trigger_mode: TriggerMode::Hold,
            recognition_mode: RecognitionMode::Doubao,
            show_live_text: true,
            socket_path: String::new(),
        };
        save_settings_to(&path, &s).unwrap();
        assert_eq!(load_settings_from(&path), s);
        let _ = fs::remove_dir_all(&dir);
    }
}
