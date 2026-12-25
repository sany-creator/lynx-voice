//! Floating voice capsule and settings window library.

pub mod config;
pub mod ipc;
pub mod model;
pub mod pill;
pub mod runtime;
pub mod settings;
pub mod single_instance;
pub mod state;
pub mod theme;

pub use runtime::{close_all_windows, open_settings_window, run_pill_ui};
