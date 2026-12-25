//! Shared reactive state, resident pill visibility controller, and animation tickers.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use lynx_dioxus::prelude::*;
use lynx_host::WindowHandle;

use crate::model::{AppState, PillAction, REPLAY_2WAV_STEPS, VoiceState};

const WAVE_TICK_MS: u64 = 180;
const DOT_PULSE_MS: u64 = 1200;

static INITIAL_STATE: OnceLock<AppState> = OnceLock::new();
static AUTO_REPLAY: OnceLock<bool> = OnceLock::new();
static IPC_SOCKET: OnceLock<Option<PathBuf>> = OnceLock::new();
static WINDOW_HANDLE: OnceLock<WindowHandle> = OnceLock::new();
static DISPLAY_FPS: AtomicU32 = AtomicU32::new(60);

/// Stores the active display's maximum refresh rate (ProMotion reports 120Hz).
pub fn set_display_refresh_rate(fps: u32) {
    DISPLAY_FPS.store(fps.clamp(30, 240), Ordering::Relaxed);
}

/// Frame interval for pill animations, matching the display's native cadence.
pub fn frame_interval() -> Duration {
    Duration::from_secs_f64(1.0 / f64::from(DISPLAY_FPS.load(Ordering::Relaxed)))
}

/// Deadline-based frame pacer so rendering work does not stretch the frame
/// period beyond the display's refresh interval.
pub struct FramePacer {
    interval: Duration,
    next: Instant,
}

impl Default for FramePacer {
    fn default() -> Self {
        Self::new()
    }
}

impl FramePacer {
    pub fn new() -> Self {
        Self {
            interval: frame_interval(),
            next: Instant::now(),
        }
    }

    pub fn wait(&mut self) {
        self.next += self.interval;
        let now = Instant::now();
        if self.next > now {
            std::thread::sleep(self.next - now);
        } else {
            self.next = now;
        }
    }
}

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

pub fn close_pill_window() {
    if let Some(handle) = WINDOW_HANDLE.get() {
        handle.close();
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
            animate_pill(true, bridge.clone());
            ensure_dot_pulse_ticker(bridge);
        }
        PillAction::HideNow => {
            animate_pill(false, bridge);
        }
        PillAction::HideAfter(delay_ms) => {
            let my_gen = {
                let mut s = APP_STATE.write();
                s.hide_gen = s.hide_gen.wrapping_add(1);
                s.hide_gen
            };
            animate_pill(true, bridge.clone());

            let _ = std::thread::Builder::new()
                .name("lynx-voice-autohide".to_owned())
                .spawn(move || {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    let exit_bridge = bridge.clone();
                    let _ = bridge.post_with_context(move |_ctx, handler| {
                        handler.in_root_scope(move || {
                            if APP_STATE.peek().hide_gen == my_gen {
                                dismiss_pill_error(exit_bridge);
                            }
                        });
                        Ok(())
                    });
                });
        }
    }
}

pub fn dismiss_pill_error(bridge: LynxBridge) {
    {
        let mut s = APP_STATE.write();
        if s.voice_state != VoiceState::Error {
            return;
        }
        s.voice_state = VoiceState::Idle;
        s.error_message.clear();
        s.vad_active = false;
    }
    animate_pill(false, bridge);
}

#[derive(Clone, Copy)]
pub struct PillMotion {
    pub opacity: f32,
    pub y: f32,
    visible: bool,
    generation: u64,
}

pub static PILL_MOTION: GlobalSignal<PillMotion> = GlobalSignal::new(|| {
    let visible = INITIAL_STATE
        .get()
        .is_some_and(|s| s.voice_state != VoiceState::Idle);
    PillMotion {
        opacity: if visible { 1.0 } else { 0.0 },
        y: if visible { 0.0 } else { 8.0 },
        visible,
        generation: 0,
    }
});

#[derive(Clone, Copy)]
pub struct CaptionMotion {
    pub height: f32,
    pub opacity: f32,
    target_height: f32,
    generation: u64,
}

pub static LIVE_CAPTION_MOTION: GlobalSignal<CaptionMotion> = GlobalSignal::new(|| CaptionMotion {
    height: 0.0,
    opacity: 0.0,
    target_height: 0.0,
    generation: 0,
});

/// Animates the floating live-caption slot. Height drives the capsule's
/// bottom-anchored upward shift; opacity fades the bubble in and out.
pub fn animate_live_caption(target_height: f32, bridge: LynxBridge) {
    let from = *LIVE_CAPTION_MOTION.peek();
    if (from.target_height - target_height).abs() < 0.01 {
        return;
    }
    let generation = from.generation.wrapping_add(1);
    *LIVE_CAPTION_MOTION.write() = CaptionMotion {
        target_height,
        generation,
        ..from
    };
    let from_height = from.height;
    let from_opacity = from.opacity;
    let target_opacity = if target_height > 0.0 { 1.0 } else { 0.0 };
    let collapsing = target_height <= 0.0;
    let height_duration = if collapsing {
        0.12
    } else if from_height <= 0.01 {
        0.19
    } else if (target_height - from_height).abs() > 0.01 {
        0.17
    } else {
        0.14
    };
    let opacity_duration = if collapsing { 0.12 } else { 0.14 };
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let mut pacer = FramePacer::new();
        loop {
            pacer.wait();
            let elapsed = start.elapsed().as_secs_f32();
            let height_t = (elapsed / height_duration).min(1.0);
            let opacity_t = (elapsed / opacity_duration).min(1.0);
            let result = bridge.post_with_context(move |_ctx, handler| {
                handler.in_root_scope(move || {
                    if LIVE_CAPTION_MOTION.peek().generation != generation {
                        return;
                    }
                    let height_ease = if collapsing {
                        height_t * height_t
                    } else {
                        1.0 - (1.0 - height_t).powi(3)
                    };
                    let opacity_ease = if collapsing {
                        opacity_t * opacity_t
                    } else {
                        1.0 - (1.0 - opacity_t).powi(3)
                    };
                    let mut frame = LIVE_CAPTION_MOTION.write();
                    frame.height = from_height + (target_height - from_height) * height_ease;
                    frame.opacity = from_opacity + (target_opacity - from_opacity) * opacity_ease;
                    if height_t >= 1.0 && opacity_t >= 1.0 {
                        frame.height = target_height;
                        frame.opacity = target_opacity;
                    }
                });
                Ok(())
            });
            if result.is_err() || (height_t >= 1.0 && opacity_t >= 1.0) {
                break;
            }
        }
    });
}

fn animate_pill(show: bool, bridge: LynxBridge) {
    if !show {
        let mut s = APP_STATE.write();
        s.hide_gen = s.hide_gen.wrapping_add(1);
        s.wave_gen = s.wave_gen.wrapping_add(1);
    }
    let from = *PILL_MOTION.peek();
    if from.visible == show {
        return;
    }
    let generation = from.generation.wrapping_add(1);
    *PILL_MOTION.write() = PillMotion {
        visible: show,
        generation,
        ..from
    };
    if show {
        set_pill_visible(true);
    }
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let mut pacer = FramePacer::new();
        let duration = if show { 0.2 } else { 0.15 };
        loop {
            pacer.wait();
            let t = (start.elapsed().as_secs_f32() / duration).min(1.0);
            let result = bridge.post_with_context(move |_ctx, handler| {
                handler.in_root_scope(move || {
                    if PILL_MOTION.peek().generation != generation {
                        return;
                    }
                    let mut frame = PILL_MOTION.write();
                    if show {
                        let u = 1.0 - t;
                        frame.opacity = 1.0 - (1.0 - from.opacity) * u * u;
                        frame.y = from.y * u * u * (1.9 * u - 0.9);
                    } else if t < 1.0 {
                        frame.opacity = from.opacity * (1.0 - t * t);
                        frame.y = from.y + (4.0 - from.y) * t * t;
                    } else {
                        frame.opacity = 0.0;
                        frame.y = 8.0;
                        set_pill_visible(false);
                    }
                });
                Ok(())
            });
            if result.is_err() || t >= 1.0 {
                break;
            }
        }
    });
}

/// Flips the recording indicator dot's target state every `1200ms` so the CSS
/// `transition` animation runs on Lynx's display VSync. Stops automatically
/// once the pill hides or leaves Listening/Streaming.
pub fn ensure_dot_pulse_ticker(bridge: LynxBridge) {
    {
        let mut s = APP_STATE.write();
        if s.pulse_running
            || !matches!(s.voice_state, VoiceState::Listening | VoiceState::Streaming)
        {
            return;
        }
        s.pulse_running = true;
    }

    let spawn_res = std::thread::Builder::new()
        .name("lynx-voice-pulse".to_owned())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(DOT_PULSE_MS));
                let (tx, rx) = std::sync::mpsc::channel();
                let posted = bridge.post_with_context(move |_ctx, handler| {
                    handler.in_root_scope(move || {
                        let mut s = APP_STATE.write();
                        let alive =
                            matches!(s.voice_state, VoiceState::Listening | VoiceState::Streaming);
                        if alive {
                            s.dot_bright = !s.dot_bright;
                        } else {
                            s.pulse_running = false;
                            s.dot_bright = true;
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
        APP_STATE.write().pulse_running = false;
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
    ensure_dot_pulse_ticker(bridge.clone());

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
