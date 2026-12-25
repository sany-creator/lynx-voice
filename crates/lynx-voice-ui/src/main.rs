//! Legacy Windows wrapper binary (`legacy-windows` feature).
//!
//! Linux/macOS use the unified `lynx-voice` binary and `crates/lynx-voice-ui::runtime`.
//! Keep this entrypoint isolated until Windows also moves to the unified runtime.

#![deny(unsafe_code)]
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
use lynx_host::{HostCapabilities, OverlayAnchor, OverlayConfig, WindowConfig, WindowPresentation};

use crate::ipc::start_ipc_listener;
use crate::model::{AppState, CliConfig, ViewMode, VoiceState, default_ipc_socket_path};
use crate::pill::PillWindow;
use crate::settings::SettingsWindow;
use crate::state::{
    APP_STATE, auto_replay_requested, init_runtime_state, ipc_socket_path, set_window_handle,
    start_replay,
};
use crate::theme::CANVAS_ARGB;

const PILL_WINDOW_WIDTH: f64 = 340.0;
const PILL_WINDOW_HEIGHT: f64 = 176.0;

#[cfg(target_os = "macos")]
fn configure_macos_activation_policy(mode: ViewMode) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSViewController, NSWindow, NSWindowStyleMask,
    };
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let policy = match mode {
        ViewMode::Pill => NSApplicationActivationPolicy::Accessory,
        ViewMode::Dashboard => NSApplicationActivationPolicy::Regular,
    };
    app.setActivationPolicy(policy);
    if let Some(screen) = objc2_app_kit::NSScreen::mainScreen(mtm) {
        let fps = screen.maximumFramesPerSecond();
        if fps > 0 {
            crate::state::set_display_refresh_rate(fps as u32);
        }
    }
    if mode == ViewMode::Pill {
        // Hiding the only window makes AppKit invoke
        // applicationShouldTerminateAfterLastWindowClosed, which lynx-host answers
        // with `true`. Keep one tiny transparent click-through window alive so the
        // resident pill process stays running while idle.
        let controller = NSViewController::new(mtm);
        let keeper = NSWindow::windowWithContentViewController(&controller);
        keeper.setStyleMask(NSWindowStyleMask::Borderless);
        keeper.setFrame_display(
            CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1.0, 1.0)),
            false,
        );
        keeper.setOpaque(false);
        keeper.setAlphaValue(0.0);
        keeper.setIgnoresMouseEvents(true);
        keeper.setHidesOnDeactivate(false);
        keeper.orderFrontRegardless();
        std::mem::forget(controller);
        std::mem::forget(keeper);
    }
}

#[cfg(target_os = "macos")]
fn configure_macos_pill_windows() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSFloatingWindowLevel};

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let windows = app.windows();
    for idx in 0..windows.len() {
        let window = windows.objectAtIndex(idx);
        let is_pill = window.level() == NSFloatingWindowLevel;
        // Transparent HUD windows must not add AppKit's rectangular shadow.
        // The floating pill itself needs mouse events for the hover settings
        // shortcut; only the invisible keep-alive helper window passes clicks through.
        window.setHasShadow(false);
        window.setIgnoresMouseEvents(!is_pill);
        if is_pill {
            enable_macos_pill_hover(&window);
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn enable_macos_pill_hover(window: &objc2_app_kit::NSWindow) {
    use objc2::{msg_send, sel};

    let Some(content_view) = window.contentView() else {
        return;
    };
    for view in content_view.subviews().to_vec() {
        let areas = view.trackingAreas().to_vec();
        for area in areas {
            let Some(owner) = area.owner() else {
                continue;
            };
            // Lynx's embedded ClayViewProvider installs its tracking area as
            // NSTrackingActiveInKeyWindow. A non-focusable overlay panel never
            // becomes key, so pointer events would never reach the page and the
            // hover shortcut would never appear. Switch it to NSTrackingActiveAlways.
            // Tracked upstream in sany-creator/lynx-rust#5; remove once the SDK
            // exposes a public pointer-tracking option.
            let responds: bool =
                unsafe { msg_send![&*owner, respondsToSelector: sel!(setMouseTrackingMode:)] };
            if responds {
                // SAFETY: `owner` responded to setMouseTrackingMode:, and the
                // argument is the NSInteger tracking mode (3 = ActiveAlways).
                unsafe {
                    let _: () = msg_send![&*owner, setMouseTrackingMode: 3isize];
                }
            }
        }
    }
}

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
        .with_size(PILL_WINDOW_WIDTH, PILL_WINDOW_HEIGHT)
        .with_resizable(false);
    if !cfg.transparent {
        return window.with_background_color(CANVAS_ARGB);
    }

    // Keep the ordinary window path available on desktops without a native overlay layer.
    let presentation = if capabilities.contains(HostCapabilities::OVERLAY) {
        WindowPresentation::Overlay(OverlayConfig {
            anchor: OverlayAnchor::new(cfg.anchor, 0.0, 8.0),
        })
    } else {
        WindowPresentation::Window
    };
    window
        .with_presentation(presentation)
        .with_decorations(false)
        .with_transparent(true)
        .with_focusable(false)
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
                #[cfg(target_os = "macos")]
                configure_macos_activation_policy(ViewMode::Pill);
                let win = pill_window(&cfg, app.capabilities());
                match app.open(win, app_view) {
                    Ok(handle) => {
                        #[cfg(target_os = "macos")]
                        if cfg.transparent {
                            configure_macos_pill_windows();
                        }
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
            let (width, height, min_width, min_height) = if cfg!(target_os = "macos") {
                (440.0, 520.0, 420.0, 480.0)
            } else {
                (440.0, 564.0, 420.0, 520.0)
            };
            let win = WindowConfig::default()
                .with_title("LynxVoice")
                .with_size(width, height)
                .with_min_size(min_width, min_height)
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
        assert!(overlay.transparent && !overlay.focusable && !overlay.decorations);
        assert_eq!(
            overlay.presentation,
            WindowPresentation::Overlay(OverlayConfig {
                anchor: OverlayAnchor::new(lynx_host::ScreenAnchor::Top, 0.0, 8.0),
            })
        );

        let ordinary = pill_window(&cfg, HostCapabilities::WINDOW);
        assert_eq!(ordinary.presentation, WindowPresentation::Window);
        assert!(!ordinary.focusable);

        cfg.transparent = false;
        let preview = pill_window(&cfg, native);
        assert_eq!(preview.presentation, WindowPresentation::Window);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_headless_pill_renders_without_a_visible_window() {
        let app = DioxusApp::new(PillWindow).with_compiled_css(
            include_bytes!(concat!(env!("OUT_DIR"), "/pill.lynx.css")).as_slice(),
        );
        let frame = lynx_host::render_headless(
            PILL_WINDOW_WIDTH as u32,
            PILL_WINDOW_HEIGHT as u32,
            1.0,
            app,
        )
        .expect("macOS headless renderer should produce a frame");
        assert_eq!(frame.width, PILL_WINDOW_WIDTH as u32);
        assert_eq!(frame.height, PILL_WINDOW_HEIGHT as u32);
        assert_eq!(
            frame.rgba.len(),
            PILL_WINDOW_WIDTH as usize * PILL_WINDOW_HEIGHT as usize * 4
        );
    }
}
