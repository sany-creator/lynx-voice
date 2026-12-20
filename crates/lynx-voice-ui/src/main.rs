#![forbid(unsafe_code)]

mod dashboard;
mod ipc;
mod model;
mod pill;
mod state;
mod theme;

use lynx_dioxus::prelude::*;
use lynx_host::{OverlayAnchor, WindowConfig};

use crate::dashboard::DashboardWindow;
use crate::ipc::start_ipc_listener;
use crate::model::{AppState, CliConfig, ViewMode, VoiceState};
use crate::pill::PillWindow;
use crate::state::{
    APP_STATE, auto_replay_requested, init_runtime_state, ipc_socket_path, set_window_handle,
    start_replay,
};
use crate::theme::BACKDROP_ARGB;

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
        ViewMode::Dashboard => rsx! { DashboardWindow {} },
    }
}

fn main() {
    let cfg = CliConfig::parse_from_args(std::env::args().skip(1));
    let mut initial = AppState::for_state(cfg.mode, cfg.initial_state);
    initial.transparent = cfg.transparent && cfg.mode == ViewMode::Pill;
    initial.soft_shadow = cfg.soft_shadow;
    init_runtime_state(initial, cfg.simulate_replay, cfg.ipc_socket.clone());

    match cfg.mode {
        ViewMode::Pill => {
            let win = if cfg.transparent {
                WindowConfig::default()
                    .with_title("LynxVoice Pill")
                    .with_size(340.0, 104.0)
                    .with_resizable(false)
                    .with_decorations(false)
                    .with_transparent(true)
                    .with_focusable(false)
                    .with_overlay_anchor(OverlayAnchor::new(cfg.anchor, 0.0, 8.0))
                    .with_background_color(0x0000_0000)
            } else {
                WindowConfig::default()
                    .with_title("LynxVoice Pill")
                    .with_size(340.0, 104.0)
                    .with_resizable(false)
                    .with_background_color(BACKDROP_ARGB)
            };

            let start_hidden = !cfg.simulate_replay && cfg.initial_state == VoiceState::Idle;
            lynx_host::run(move |app| match app.open(win, DioxusApp::new(App)) {
                Ok(handle) => {
                    set_window_handle(handle.clone());
                    if start_hidden {
                        let _ = handle.set_visible(false);
                    }
                }
                Err(err) => {
                    eprintln!("[lynx-voice-ui] failed to open pill window: {err}");
                }
            });
        }
        ViewMode::Dashboard => {
            let win = WindowConfig::default()
                .with_title("LynxVoice 控制台")
                .with_size(720.0, 648.0)
                .with_min_size(680.0, 620.0)
                .with_background_color(BACKDROP_ARGB);
            lynx_host::run_window(win, DioxusApp::new(App));
        }
    }
}
