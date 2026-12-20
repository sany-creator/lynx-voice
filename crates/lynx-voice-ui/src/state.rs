//! Shared reactive state, resident pill visibility controller, and animation tickers.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use lynx_dioxus::prelude::*;
use lynx_host::WindowHandle;

use crate::model::{AppState, PillAction, REPLAY_2WAV_STEPS, VoiceState};

const WAVE_TICK_MS: u64 = 180;
const PILL_ANIM_TICK_MS: u64 = 16;

static INITIAL_STATE: OnceLock<AppState> = OnceLock::new();
static AUTO_REPLAY: OnceLock<bool> = OnceLock::new();
static IPC_SOCKET: OnceLock<Option<PathBuf>> = OnceLock::new();
static WINDOW_HANDLE: OnceLock<WindowHandle> = OnceLock::new();

pub static APP_STATE: GlobalSignal<AppState> =
    GlobalSignal::new(|| INITIAL_STATE.get().cloned().unwrap_or_default());

pub fn init_runtime_state(initial: AppState, auto_replay: bool, ipc_socket: Option<PathBuf>) {
    let _ = INITIAL_STATE.set(initial);
    let _ = AUTO_REPLAY.set(auto_replay);
    let _ = IPC_SOCKET.set(ipc_socket);
}

pub fn set_window_handle(handle: WindowHandle) {
    let _ = WINDOW_HANDLE.set(handle);
}

pub fn set_pill_visible(visible: bool) {
    if let Some(handle) = WINDOW_HANDLE.get() {
        let _ = handle.set_visible(visible);
    }
}

pub fn auto_replay_requested() -> bool {
    AUTO_REPLAY.get().copied().unwrap_or(false)
}

pub fn ipc_socket_path() -> Option<PathBuf> {
    IPC_SOCKET.get().cloned().flatten()
}

/// Applies the window-visibility side effect requested by a live state transition.
///
/// Auto-hide timers are guarded by `hide_gen` so any new recording or dismissal
/// immediately cancels older scheduled hides.
pub fn handle_pill_action(action: PillAction, bridge: LynxBridge) {
    if WINDOW_HANDLE.get().is_none() {
        return;
    }

    match action {
        PillAction::None => {}
        PillAction::Show => {
            let mut s = APP_STATE.write();
            s.hide_gen = s.hide_gen.wrapping_add(1);
            drop(s);
            set_pill_visible(true);
            ensure_pill_anim_ticker(bridge);
        }
        PillAction::HideNow => {
            let mut s = APP_STATE.write();
            s.hide_gen = s.hide_gen.wrapping_add(1);
            s.wave_gen = s.wave_gen.wrapping_add(1);
            drop(s);
            set_pill_visible(false);
        }
        PillAction::HideAfter(delay_ms) => {
            let my_gen = {
                let mut s = APP_STATE.write();
                s.hide_gen = s.hide_gen.wrapping_add(1);
                s.hide_gen
            };
            set_pill_visible(true);

            let _ = std::thread::Builder::new()
                .name("lynx-voice-autohide".to_owned())
                .spawn(move || {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    let _ = bridge.post_with_context(move |_ctx, handler| {
                        handler.in_root_scope(move || {
                            let should_hide = {
                                let mut s = APP_STATE.write();
                                if s.hide_gen == my_gen {
                                    s.voice_state = VoiceState::Idle;
                                    s.error_message.clear();
                                    s.vad_active = false;
                                    s.wave_gen = s.wave_gen.wrapping_add(1);
                                    true
                                } else {
                                    false
                                }
                            };
                            if should_hide {
                                set_pill_visible(false);
                            }
                        });
                        Ok(())
                    });
                });
        }
    }
}

/// Dismisses the error pill immediately when clicked.
pub fn dismiss_pill_error() {
    {
        let mut s = APP_STATE.write();
        s.hide_gen = s.hide_gen.wrapping_add(1);
        s.wave_gen = s.wave_gen.wrapping_add(1);
        s.voice_state = VoiceState::Idle;
        s.error_message.clear();
        s.vad_active = false;
    }
    set_pill_visible(false);
}

/// Drives smooth 60fps breathing-dot and waveform interpolation while actively listening.
/// Stops automatically (0% CPU) as soon as the pill hides or leaves Listening/Streaming.
///
/// Both `ensure_pill_anim_ticker` and the posted tick closure execute on LynxEngine's
/// single TASM thread, so `APP_STATE.anim_running` is completely race-free.
pub fn ensure_pill_anim_ticker(bridge: LynxBridge) {
    {
        let mut s = APP_STATE.write();
        if s.anim_running
            || !matches!(s.voice_state, VoiceState::Listening | VoiceState::Streaming)
        {
            return;
        }
        s.anim_running = true;
    }

    let spawn_res = std::thread::Builder::new()
        .name("lynx-voice-anim".to_owned())
        .spawn(move || {
            let started = Instant::now();
            let mut last = started;
            loop {
                std::thread::sleep(Duration::from_millis(PILL_ANIM_TICK_MS));
                let now = Instant::now();
                let elapsed_secs = now.duration_since(started).as_secs_f32();
                let dt_secs = now.duration_since(last).as_secs_f32();
                last = now;

                let (tx, rx) = std::sync::mpsc::channel();
                let posted = bridge.post_with_context(move |_ctx, handler| {
                    handler.in_root_scope(move || {
                        let mut s = APP_STATE.write();
                        let alive = matches!(
                            s.voice_state,
                            VoiceState::Listening | VoiceState::Streaming
                        );
                        if alive {
                            s.step_pill_animation(elapsed_secs, dt_secs);
                        } else {
                            s.anim_running = false;
                        }
                        let _ = tx.send(alive);
                    });
                    Ok(())
                });
                if posted.is_err() || !matches!(rx.recv(), Ok(true)) {
                    break;
                }
            }
        });
    if spawn_res.is_err() {
        APP_STATE.write().anim_running = false;
    }
}

/// Cycles the 3-dot wave loader every `180ms` while in `Correcting` (`Recognizing`).
pub fn ensure_wave_ticker(bridge: LynxBridge) {
    let my_gen = {
        let mut s = APP_STATE.write();
        s.wave_gen = s.wave_gen.wrapping_add(1);
        s.wave_gen
    };

    let _ = std::thread::Builder::new()
        .name("lynx-voice-wave".to_owned())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(WAVE_TICK_MS));
                let (tx, rx) = std::sync::mpsc::channel();
                let posted = bridge.post_with_context(move |_ctx, handler| {
                    handler.in_root_scope(move || {
                        let mut s = APP_STATE.write();
                        let alive = s.wave_gen == my_gen && s.voice_state == VoiceState::Correcting;
                        if alive {
                            s.wave_phase = (s.wave_phase + 1) % 3;
                        }
                        let _ = tx.send(alive);
                    });
                    Ok(())
                });
                if posted.is_err() || !matches!(rx.recv(), Ok(true)) {
                    break;
                }
            }
        });
}

/// Spawns a plain OS thread that steps through [`REPLAY_2WAV_STEPS`] and hops
/// back onto LynxEngine's TASM thread via [`LynxBridge::post_with_context`].
pub fn start_replay(bridge: LynxBridge) {
    let my_gen = {
        let mut s = APP_STATE.write();
        s.replay_gen = s.replay_gen.wrapping_add(1);
        s.hide_gen = s.hide_gen.wrapping_add(1);
        s.replay_active = true;
        s.replay_gen
    };

    let _ = std::thread::Builder::new()
        .name("lynx-voice-replay".to_owned())
        .spawn(move || {
            for step in REPLAY_2WAV_STEPS {
                if step.delay_ms > 0 {
                    std::thread::sleep(Duration::from_millis(step.delay_ms));
                }
                let step_ref = step;
                let step_bridge = bridge.clone();
                let res = bridge.post_with_context(move |_ctx, handler| {
                    handler.in_root_scope(move || {
                        let (action, entered_recognizing) = {
                            let mut s = APP_STATE.write();
                            if s.replay_gen != my_gen {
                                return;
                            }
                            let prev = s.voice_state;
                            let act = s.apply_replay_step(step_ref);
                            let entered = prev != VoiceState::Correcting
                                && s.voice_state == VoiceState::Correcting;
                            (act, entered)
                        };
                        handle_pill_action(action, step_bridge.clone());
                        if entered_recognizing {
                            ensure_wave_ticker(step_bridge);
                        }
                    });
                    Ok(())
                });
                if res.is_err() {
                    break;
                }
            }
        });
}
