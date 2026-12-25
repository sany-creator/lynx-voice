//! Resident UI runtime: one event loop hosting the pill and settings windows.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use lynx_dioxus::prelude::*;
use lynx_host::{
    HostApp, HostCapabilities, OverlayAnchor, OverlayConfig, WindowConfig, WindowHandle,
    WindowPresentation,
};

use crate::ipc::start_ipc_listener;
use crate::model::{AppState, CliConfig, ViewMode, VoiceState};
use crate::pill::PillWindow;
use crate::settings::SettingsWindow;
use crate::state::{self, init_runtime_state, ipc_socket_path};
use crate::theme::CANVAS_ARGB;

const PILL_WINDOW_WIDTH: f64 = 340.0;
const PILL_WINDOW_HEIGHT: f64 = 176.0;

#[derive(Default)]
struct SettingsState {
    handle: Option<WindowHandle>,
    opening: bool,
    mounted: bool,
    requested_at: Option<Instant>,
    generation: u64,
}

static SETTINGS_WINDOW: OnceLock<Mutex<SettingsState>> = OnceLock::new();

fn settings_slot() -> &'static Mutex<SettingsState> {
    SETTINGS_WINDOW.get_or_init(|| Mutex::new(SettingsState::default()))
}

#[cfg(target_os = "macos")]
fn apply_macos_activation_policy(mode: ViewMode) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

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
}

#[cfg(target_os = "macos")]
fn install_macos_keeper_window() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSViewController, NSWindow, NSWindowStyleMask};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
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
fn PillApp() -> Element {
    let bridge = use_lynx_bridge();
    let mut started = use_signal(|| false);

    use_effect(move || {
        if !started() {
            started.set(true);
            if let Some(socket) = ipc_socket_path() {
                start_ipc_listener(socket, bridge.clone());
            }
        }
    });

    rsx! { PillWindow {} }
}

#[component]
fn SettingsApp() -> Element {
    let generation = use_context::<u64>();
    use_effect(move || {
        mark_settings_mounted(generation);
        #[cfg(target_os = "macos")]
        apply_macos_activation_policy(ViewMode::Dashboard);
    });

    rsx! { SettingsWindow {} }
}

fn mark_settings_mounted(generation: u64) {
    if let Some(slot) = SETTINGS_WINDOW.get()
        && let Ok(mut state) = slot.lock()
        && state.generation == generation
    {
        state.mounted = true;
    }
}

fn clear_settings_window(generation: u64) {
    if let Some(slot) = SETTINGS_WINDOW.get()
        && let Ok(mut state) = slot.lock()
        && state.generation == generation
    {
        state.handle = None;
        state.opening = false;
        state.mounted = false;
        state.requested_at = None;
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

fn settings_window_config() -> WindowConfig {
    let (width, height, min_width, min_height) = if cfg!(target_os = "macos") {
        (440.0, 520.0, 420.0, 480.0)
    } else {
        (440.0, 564.0, 420.0, 520.0)
    };
    WindowConfig::default()
        .with_title("LynxVoice")
        .with_size(width, height)
        .with_min_size(min_width, min_height)
        .with_background_color(CANVAS_ARGB)
}

/// Runs the resident pill UI on the current thread.
///
/// The callback runs on the platform UI thread once the pill window is mounted.
/// Keep it non-blocking: use it to start the voice runtime or hand the
/// [`HostApp`] to another thread so it can open the settings window.
pub fn run_pill_ui(socket: PathBuf, on_ready: impl FnOnce(HostApp) + 'static) -> ! {
    let mut initial = AppState::for_state(ViewMode::Pill, VoiceState::Idle);
    initial.transparent = true;
    initial.soft_shadow = true;
    init_runtime_state(initial, false, Some(socket.clone()));

    let cfg = CliConfig {
        mode: ViewMode::Pill,
        initial_state: VoiceState::Idle,
        simulate_replay: false,
        transparent: true,
        soft_shadow: true,
        anchor: lynx_host::ScreenAnchor::Bottom,
        ipc_socket: Some(socket),
    };

    let app_view = DioxusApp::new(PillApp)
        .with_compiled_css(include_bytes!(concat!(env!("OUT_DIR"), "/pill.lynx.css")).as_slice());
    lynx_host::run(move |app| {
        #[cfg(target_os = "macos")]
        {
            apply_macos_activation_policy(ViewMode::Pill);
            install_macos_keeper_window();
        }
        let win = pill_window(&cfg, app.capabilities());
        match app.open(win, app_view) {
            Ok(handle) => {
                #[cfg(target_os = "macos")]
                configure_macos_pill_windows();
                state::set_window_handle(handle.clone());
                let _ = handle.set_visible(false);
            }
            Err(err) => {
                eprintln!("[lynx-voice] failed to open pill window: {err}");
                std::process::exit(1);
            }
        }
        on_ready(app.clone());
    });
}

/// Opens (or reuses) the settings window inside the resident UI event loop.
pub fn open_settings_window(app: &HostApp) -> Result<(), String> {
    let slot = settings_slot();
    let (generation, stale_handle) = {
        let mut state = slot.lock().map_err(|_| "设置窗口状态不可用".to_owned())?;
        let in_flight = state
            .requested_at
            .is_some_and(|started| started.elapsed() < Duration::from_secs(2));
        if (state.opening || state.handle.is_some()) && (state.mounted || in_flight) {
            return Ok(());
        }
        let stale = state.handle.take();
        state.generation = state.generation.wrapping_add(1);
        state.opening = true;
        state.mounted = false;
        state.requested_at = Some(Instant::now());
        (state.generation, stale)
    };
    if let Some(handle) = stale_handle {
        handle.close();
    }

    let win = settings_window_config().with_on_close(move || {
        clear_settings_window(generation);
        #[cfg(target_os = "macos")]
        apply_macos_activation_policy(ViewMode::Pill);
    });
    let result = app.open(win, DioxusApp::new(SettingsApp).with_context(generation));
    let mut state = slot.lock().map_err(|_| "设置窗口状态不可用".to_owned())?;
    match result {
        Ok(handle) if state.generation == generation && state.opening => {
            state.opening = false;
            state.handle = Some(handle);
            Ok(())
        }
        Ok(handle) => {
            drop(state);
            handle.close();
            Ok(())
        }
        Err(err) => {
            if state.generation == generation {
                state.opening = false;
                state.mounted = false;
                state.requested_at = None;
            }
            Err(format!("无法打开设置窗口：{err}"))
        }
    }
}

/// Closes all UI windows, allowing the host event loop to exit.
pub fn close_all_windows() {
    let settings = SETTINGS_WINDOW.get().and_then(|slot| {
        let mut state = slot.lock().ok()?;
        state.generation = state.generation.wrapping_add(1);
        state.opening = false;
        state.mounted = false;
        state.requested_at = None;
        state.handle.take()
    });
    if let Some(handle) = settings {
        handle.close();
    }
    state::close_pill_window();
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
