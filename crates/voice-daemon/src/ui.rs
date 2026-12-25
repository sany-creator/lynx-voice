//! Lightweight child-process supervisor for the floating pill UI (`lynx-voice-ui --mode pill`).
//!
//! Keeps `voice-daemon` as the single background service process while preserving
//! clean shutdown (SIGTERM, bounded wait, SIGKILL fallback) and zero zombies.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const STOP_WAIT_BUDGET: Duration = Duration::from_millis(500);

fn has_display_env() -> bool {
    if cfg!(target_os = "macos") {
        return true;
    }
    let nonempty = |key: &str| std::env::var_os(key).is_some_and(|v| !v.is_empty());
    nonempty("WAYLAND_DISPLAY") || nonempty("DISPLAY")
}

/// Resolve the pill binary path: explicit override first, then sibling of `voice-daemon`.
pub fn resolve_ui_bin(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return path.is_file().then(|| path.to_path_buf());
    }
    let exe = std::env::current_exe().ok()?;
    let sibling = exe.parent()?.join("lynx-voice-ui");
    sibling.is_file().then_some(sibling)
}

fn open_pill_log() -> Option<std::fs::File> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let log_dir = base.join("lynx-voice-logs");
    fs::create_dir_all(&log_dir).ok()?;
    let log_path = log_dir.join("pill.log");
    OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(log_path)
        .ok()
}

pub struct UiSupervisor {
    child: Child,
    started: Instant,
    retry_delay: Duration,
}

impl UiSupervisor {
    /// Launch `lynx-voice-ui --mode pill` connected to `socket_path`.
    ///
    /// Returns `None` (without failing the daemon) when no display server is
    /// present or the UI binary cannot be found.
    pub fn spawn(socket_path: &Path, explicit_bin: Option<&Path>) -> Option<Self> {
        if !has_display_env() {
            eprintln!("[daemon] no display environment; skipping pill UI launch");
            return None;
        }
        let Some(ui_bin) = resolve_ui_bin(explicit_bin) else {
            eprintln!("[daemon] lynx-voice-ui binary not found; skipping pill UI launch");
            return None;
        };

        let mut cmd = Command::new(&ui_bin);
        cmd.args(["--mode", "pill", "--transparent", "--anchor", "bottom", "--ipc"])
            .arg(socket_path)
            .stdin(Stdio::null());

        if let Some(log) = open_pill_log() {
            let err_log = log.try_clone().ok();
            cmd.stdout(Stdio::from(log));
            cmd.stderr(err_log.map(Stdio::from).unwrap_or_else(Stdio::null));
        } else {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }

        match cmd.spawn() {
            Ok(child) => {
                eprintln!("[daemon] spawned pill UI pid={} ({})", child.id(), ui_bin.display());
                Some(Self {
                    child,
                    started: Instant::now(),
                    retry_delay: Duration::from_secs(1),
                })
            }
            Err(err) => {
                eprintln!("[daemon] failed to spawn pill UI ({}): {err}", ui_bin.display());
                None
            }
        }
    }

    pub fn check(&mut self, socket: &Path, bin: Option<&Path>) {
        if self.started.elapsed() < self.retry_delay {
            return;
        }
        if let Ok(Some(status)) = self.child.try_wait() {
            eprintln!("[daemon] indicator exited ({status}); restarting");
            let delay = if self.started.elapsed() >= Duration::from_secs(60) {
                Duration::from_secs(1)
            } else {
                (self.retry_delay * 2).min(Duration::from_secs(30))
            };
            if let Some(next) = Self::spawn(socket, bin) {
                *self = next;
            } else {
                self.started = Instant::now();
            }
            self.retry_delay = delay;
        }
    }

    pub fn stop(&mut self) {
        if let Ok(Some(_)) = self.child.try_wait() {
            return;
        }
        #[cfg(unix)]
        {
            const SIGTERM: i32 = 15;
            extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            // SAFETY: valid child PID spawned by this process and not yet reaped.
            unsafe {
                kill(self.child.id() as i32, SIGTERM);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = self.child.kill();
        }

        let deadline = Instant::now() + STOP_WAIT_BUDGET;
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for UiSupervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_ui_bin_returns_none_for_missing_explicit_path() {
        assert!(resolve_ui_bin(Some(Path::new("/nonexistent/lynx-voice-ui"))).is_none());
    }
}
