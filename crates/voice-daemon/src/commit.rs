//! Final text delivery router (`dry-run`, `wl-copy`, `wtype`).
//!
//! # Future Wayland / `fcitx5` Integration
//! The recommended primary delivery path for flicker-free Wayland dictation is a
//! dedicated `fcitx5` frontend addon that connects passively to
//! `$XDG_RUNTIME_DIR/voice-daemon.sock`:
//! - On `ev: "partial"`: call `inputContext->updatePreedit(...)` (zero document
//!   mutation, handles two-pass rewrites without backspace hacks).
//! - On `ev: "final"`: clear preedit and call `commitString(final_text)` once.
//!
//! `WlCopy` and `Wtype` remain as fallbacks for apps/terminals/games without IME focus.

use crate::protocol::CommitMode;
use std::io::{self, Write};
use std::process::{Command, Stdio};

/// Routes finalized transcripts to the configured delivery backend.
#[derive(Debug)]
pub struct CommitRouter {
    mode: CommitMode,
    dry_run_log: Vec<String>,
    commit_count: u64,
}

impl CommitRouter {
    pub fn new(mode: CommitMode) -> Self {
        Self {
            mode,
            dry_run_log: Vec::new(),
            commit_count: 0,
        }
    }

    pub fn mode(&self) -> CommitMode {
        self.mode
    }

    pub fn commit_count(&self) -> u64 {
        self.commit_count
    }

    /// Recorded commits when running in [`CommitMode::DryRun`].
    pub fn dry_run_history(&self) -> &[String] {
        &self.dry_run_log
    }

    /// Deliver `text` according to the configured [`CommitMode`].
    pub fn commit(&mut self, session_id: &str, text: &str) -> io::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        match self.mode {
            CommitMode::DryRun => {
                eprintln!("[commit:dry-run] session={session_id} text={text:?}");
                self.dry_run_log.push(text.to_string());
                self.commit_count += 1;
                Ok(())
            }
            CommitMode::WlCopy => {
                // Keep the finalized transcript on the Wayland clipboard so the user can
                // paste immediately with Ctrl+V / Ctrl+Shift+V (restoring after a fixed delay
                // would overwrite the transcript when no auto-paste tool is installed).
                write_wl_copy(text.as_bytes())?;
                self.commit_count += 1;
                Ok(())
            }
            CommitMode::Wtype => {
                let status = Command::new("wtype").arg("--").arg(text).status().map_err(
                    |err| {
                        io::Error::new(
                            err.kind(),
                            format!("failed to invoke wtype (is wtype installed?): {err}"),
                        )
                    },
                )?;
                if !status.success() {
                    return Err(io::Error::other(format!(
                        "wtype exited with status {status}"
                    )));
                }
                self.commit_count += 1;
                Ok(())
            }
            CommitMode::Mac => {
                #[cfg(target_os = "macos")]
                {
                    crate::macos::input::post_text(text).map_err(|err| {
                        io::Error::new(
                            err.kind(),
                            format!("macOS text insertion failed: {err}"),
                        )
                    })?;
                    self.commit_count += 1;
                    Ok(())
                }
                #[cfg(not(target_os = "macos"))]
                {
                    Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "mac commit mode is only available on macOS",
                    ))
                }
            }
        }
    }
}

fn write_wl_copy(bytes: &[u8]) -> io::Result<()> {
    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| io::Error::new(err.kind(), format!("failed to spawn wl-copy: {err}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes)?;
    }
    let status = child.wait()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "wl-copy exited with status {status}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_run_records_without_touching_clipboard() {
        let mut router = CommitRouter::new(CommitMode::DryRun);
        router.commit("s1", "").unwrap();
        assert_eq!(router.commit_count(), 0);

        router.commit("s1", "测试文本").unwrap();
        router.commit("s2", "second").unwrap();
        assert_eq!(router.commit_count(), 2);
        assert_eq!(router.dry_run_history(), &["测试文本", "second"]);
    }
}
