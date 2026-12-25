//! Low-latency voice input daemon library.

pub mod asr;
#[cfg(unix)]
pub mod audio;
pub mod capture;
pub mod commit;
#[cfg(windows)]
pub mod delivery;
#[cfg(unix)]
pub mod daemon;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod protocol;
pub mod ring_buffer;
#[cfg(unix)]
pub mod ui;
