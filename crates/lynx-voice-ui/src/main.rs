#![forbid(unsafe_code)]
#![cfg_attr(windows, windows_subsystem = "windows")]

mod config;
mod ipc;
mod model;
mod pill;
mod settings;
mod single_instance;
mod state;
mod theme;

use lynx_dioxus::prelude::*;
use lynx_host::{HostCapabilities, OverlayAnchor, WindowConfig, WindowPresentation};

use crate::ipc::start_ipc_listener;
use crate::model::{AppState, CliConfig, ViewMode, VoiceState, default_ipc_socket_path};
use crate::pill::PillWindow;
use crate::settings::SettingsWindow;
use crate::state::{
    APP_STATE, auto_replay_requested, init_runtime_state, ipc_socket_path, set_window_handle,
    start_replay,
};
use crate::theme::CANVAS_ARGB;

#[component]
fn App() -> Element {
    let bridge = use_lynx_bridge();
    let mut started = use_signal(|| false);

    use_effect(move || {
        if !started() {
            started.set(true);
            if let Some(socket) = ipc_socket_path() {
                start_ipc_listener(socket, bridge.clone());
            } else if auto_replay_requested() {
                start_replay(bridge.clone());
            }
        }
    });

    let mode = APP_STATE.read().view_mode;
    match mode {
        ViewMode::Pill => rsx! { PillWindow {} },
        ViewMode::Dashboard => rsx! { SettingsWindow {} },
    }
}

fn pill_window(cfg: &CliConfig, capabilities: HostCapabilities) -> WindowConfig {
    let window = WindowConfig::default()
        .with_title("LynxVoice")
        .with_size(340.0, 104.0)
        .with_resizable(false);
    if !cfg.transparent {
        return window.with_background_color(CANVAS_ARGB);
    }

    // Keep the ordinary window path available on desktops without a native overlay layer.
    let presentation = if capabilities.supports_presentation(WindowPresentation::Overlay) {
        WindowPresentation::Overlay
    } else {
        WindowPresentation::Window
    };
    window
        .with_presentation(presentation)
        .with_decorations(false)
        .with_transparent(true)
        .with_focusable(false)
        .with_overlay_anchor(OverlayAnchor::new(cfg.anchor, 0.0, 8.0))
        .with_background_color(0x0000_0000)
}

fn main() {
    let cfg = CliConfig::parse_from_args(std::env::args().skip(1));
    let _settings_guard = if cfg.mode == ViewMode::Dashboard {
        let service_socket = cfg
            .ipc_socket
            .clone()
            .unwrap_or_else(default_ipc_socket_path);
        match single_instance::try_acquire(&service_socket) {
            Some(guard) => Some(guard),
            None => return,
        }
    } else {
        None
    };

    let mut initial = AppState::for_state(cfg.mode, cfg.initial_state);
    initial.transparent = cfg.transparent && cfg.mode == ViewMode::Pill;
    initial.soft_shadow = cfg.soft_shadow;
    init_runtime_state(initial, cfg.simulate_replay, cfg.ipc_socket.clone());

    match cfg.mode {
        ViewMode::Pill => {
            let start_hidden = !cfg.simulate_replay && cfg.initial_state == VoiceState::Idle;
            let app_view = DioxusApp::new(App).with_compiled_css(
                include_bytes!(concat!(env!("OUT_DIR"), "/pill.lynx.css")).as_slice(),
            );
            lynx_host::run(move |app| {
                let win = pill_window(&cfg, app.capabilities());
                match app.open(win, app_view) {
                    Ok(handle) => {
                        set_window_handle(handle.clone());
                        if start_hidden {
                            let _ = handle.set_visible(false);
                        }
                    }
                    Err(err) => {
                        eprintln!("[lynx-voice-ui] failed to open pill window: {err}");
                    }
                }
            });
        }
        ViewMode::Dashboard => {
            let win = WindowConfig::default()
                .with_title("LynxVoice")
                .with_size(440.0, 520.0)
                .with_min_size(420.0, 480.0)
                .with_background_color(CANVAS_ARGB);
            lynx_host::run_window(win, DioxusApp::new(App));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pill_requests_native_overlay_only_for_the_transparent_indicator() {
        let mut cfg = CliConfig::parse_from_args(
            ["--mode", "pill", "--transparent", "--anchor", "top"]
                .into_iter()
                .map(str::to_owned),
        );
        let native = HostCapabilities::WINDOW.union(HostCapabilities::OVERLAY);
        let overlay = pill_window(&cfg, native);
        assert_eq!(overlay.presentation, WindowPresentation::Overlay);
        assert!(overlay.transparent && !overlay.focusable && !overlay.decorations);
        assert_eq!(
            overlay.overlay_anchor,
            Some(OverlayAnchor::new(lynx_host::ScreenAnchor::Top, 0.0, 8.0))
        );

        let ordinary = pill_window(&cfg, HostCapabilities::WINDOW);
        assert_eq!(ordinary.presentation, WindowPresentation::Window);
        assert_eq!(ordinary.overlay_anchor, overlay.overlay_anchor);
        assert!(!ordinary.focusable);

        cfg.transparent = false;
        let preview = pill_window(&cfg, native);
        assert_eq!(preview.presentation, WindowPresentation::Window);
        assert!(preview.overlay_anchor.is_none());
    }
}
