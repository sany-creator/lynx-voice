//! Quiet, graphite floating stadium voice pill (`340×104` transparent canvas).
//!
//! Design system v2: pure neutral graphite surface (`#222225 → #161619`),
//! subtle `1px rgba(255,255,255,0.12)` glass edge, soft breathing system-red
//! indicator dot (`#FF453A`), and delicate `2px` silver-white 7-bar waveform.
//!
//! `font_family` is declared once at the root container rather than repeated on
//! child nodes to avoid redundant Skia font-manager lookups on Linux.

use lynx_dioxus::prelude::*;

use crate::model::{AppState, VoiceState, bar_height_px_f32, dot_opacity, format_elapsed};
use crate::state::{APP_STATE, PILL_MOTION, dismiss_pill_error};
use crate::theme::{
    CANVAS_BG, FONT_FAMILY, PILL_BORDER_NEUTRAL, PILL_SHADOW, PILL_SURFACE_BOT, PILL_SURFACE_TOP,
    PILL_TIMER_FG, PILL_WAVE_PEAK, PILL_WAVE_QUIET, PILL_WAVE_SIDE, SEMANTIC_ERROR,
    SEMANTIC_ERROR_BG, SEMANTIC_ERROR_BORDER, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_TERTIARY,
};

/// Standalone Overlay Pill root page for `--mode pill`.
#[component]
pub fn PillWindow() -> Element {
    let state = APP_STATE.read().clone();
    let root_bg = if state.transparent {
        "transparent"
    } else {
        CANVAS_BG
    };

    // Keep the transition target mounted and retain the last rendered card during exit.
    let last_card = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(None)));
    let motion = *PILL_MOTION.read();
    let opacity = motion.opacity;
    let y = motion.y;
    let scale = 1.0 - y / 80.0;
    let session = match state.voice_state {
        VoiceState::Listening | VoiceState::Streaming => state.active_session_id.clone(),
        _ => None,
    };
    let exiting = state.voice_state == VoiceState::Idle && opacity > 0.0;
    let card = if state.voice_state != VoiceState::Idle {
        let card = rsx! { OverlayPillCard { state, embedded: false } };
        *last_card.borrow_mut() = Some(card.clone());
        Some(card)
    } else if opacity > 0.0 {
        last_card.borrow().clone()
    } else {
        last_card.borrow_mut().take();
        None
    };

    rsx! {
        div {
            width: "100%",
            height: "100%",
            background_color: "{root_bg}",
            font_family: "{FONT_FAMILY}",
            display: "flex",
            align_items: "center",
            justify_content: "center",
            padding_top: "24px",
            padding_bottom: "40px",
            padding_left: "36px",
            padding_right: "36px",

            div {
                opacity: "{opacity:.3}",
                transform: "translateY({y:.2}px) scale({scale:.4})",
                {card}
                if cfg!(unix) && crate::state::ipc_socket_path().is_some() {
                    SettingsShortcut { session, exiting }
                }
            }
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Hover {
    inside: bool,
    generation: u64,
    progress: f32,
}

fn hover(mut hover: Signal<Hover, SyncStorage>, inside: bool, bridge: LynxBridge) {
    let from = *hover.peek();
    if from.inside == inside {
        return;
    }
    let generation = from.generation.wrapping_add(1);
    hover.set(Hover {
        inside,
        generation,
        ..from
    });
    let target = if inside { 1.0 } else { 0.0 };
    if from.progress == target {
        return;
    }
    std::thread::spawn(move || {
        use std::time::Duration;
        if from.progress == 0.0 || !inside {
            std::thread::sleep(Duration::from_millis(if inside { 1000 } else { 300 }));
        }
        for step in 1..=9 {
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = bridge.post_with_context(move |_ctx, handler| {
                handler.in_root_scope(move || {
                    if let Ok(mut h) = hover.try_write()
                        && h.generation == generation
                    {
                        let t = step as f32 / 9.0;
                        h.progress = target + (from.progress - target) * (1.0 - t).powi(2);
                        let _ = tx.send(());
                    }
                });
                Ok(())
            });
            if rx.recv_timeout(Duration::from_secs(1)).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(16));
        }
    });
}

#[component]
fn SettingsShortcut(session: Option<String>, exiting: bool) -> Element {
    let bridge = use_lynx_bridge();
    let enter = bridge.clone();
    let mut h = use_signal_sync(Hover::default);
    // Keep pointer targets mounted across unmap/remap. Invalidate pending hover
    // callbacks when the recording changes, including interrupted exits.
    use_effect(use_reactive((&session, &exiting), move |(_, exiting)| {
        if !exiting {
            let generation = h.peek().generation.wrapping_add(1);
            h.set(Hover { generation, ..Hover::default() });
        }
    }));
    let enabled = session.is_some();
    let p = if enabled || exiting { h.read().progress } else { 0.0 };
    let left = if enabled || exiting { 0 } else { -500 };
    let button_left = if p > 0.0 { 172 } else { -500 };
    let width = if p > 0.0 { 208 } else { 164 };
    let x = 8.0 * (p - 1.0);
    rsx! {
        div {
            position: "absolute", left: "{left}px", top: "0px",
            width: "{width}px", height: "38px",
            background_color: "transparent",
            onmouseenter: move |_| if enabled { hover(h, true, enter.clone()); },
            onmouseleave: move |_| hover(h, false, bridge.clone()),
            div {
                position: "absolute", left: "{button_left}px", top: "1px",
                width: "36px", height: "36px", border_radius: "18px",
                background_image: "linear-gradient(180deg, {PILL_SURFACE_TOP}, {PILL_SURFACE_BOT})",
                border_width: "1px", border_style: "solid", border_color: "{PILL_BORDER_NEUTRAL}",
                display: "flex", align_items: "center", justify_content: "center",
                opacity: "{p:.3}", transform: "translateX({x:.2}px)",
                onclick: move |_| {
                    #[cfg(unix)]
                    if p > 0.0 && let (Some(path), Some(id)) = (crate::state::ipc_socket_path(), session.clone()) {
                        let state = APP_STATE.peek();
                        if !matches!(state.voice_state, VoiceState::Listening | VoiceState::Streaming)
                            || state.active_session_id.as_ref() != Some(&id) {
                            return;
                        }
                        std::thread::spawn(move || {
                            if crate::ipc::open_settings(path, id).is_err() {
                                eprintln!("无法打开设置");
                            }
                        });
                    }
                },
                div {
                    width: "16px", height: "12px",
                    for (top, knob) in [(0, 3), (7, 8)] {
                        div {
                            position: "absolute", top: "{top}px", left: "0px",
                            width: "16px", height: "5px",
                            div {
                                position: "absolute", top: "2px", left: "0px",
                                width: "16px", height: "1px", border_radius: "0.5px",
                                background_color: "{PILL_WAVE_SIDE}",
                            }
                            div {
                                position: "absolute", top: "0px", left: "{knob}px",
                                width: "5px", height: "5px", border_radius: "2.5px",
                                background_color: "{PILL_SURFACE_TOP}",
                                border_width: "1px", border_style: "solid", border_color: "{PILL_WAVE_SIDE}",
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Reusable stadium capsule rendered standalone in Pill mode.
#[component]
pub fn OverlayPillCard(state: AppState, embedded: bool) -> Element {
    let bridge = use_lynx_bridge();
    let vs = state.voice_state;
    let box_shadow = if state.transparent && !state.soft_shadow {
        "none"
    } else {
        PILL_SHADOW
    };
    let surface_bg = format!("linear-gradient(180deg, {PILL_SURFACE_TOP}, {PILL_SURFACE_BOT})");

    match vs {
        VoiceState::Idle => rsx! {
            div {
                width: "164px",
                height: "38px",
                border_radius: "19px",
                background_image: "{surface_bg}",
                border_width: "1px",
                border_style: "solid",
                border_color: "{PILL_BORDER_NEUTRAL}",
                box_shadow: "{box_shadow}",
                padding_left: "14px",
                padding_right: "14px",
                display: "flex",
                flex_direction: "row",
                align_items: "center",
                justify_content: "center",

                div {
                    width: "7px",
                    height: "7px",
                    border_radius: "3.5px",
                    background_color: "{TEXT_TERTIARY}",
                    margin_right: "8px",
                }
                span {
                    font_size: "12px",
                    color: "{TEXT_SECONDARY}",
                    "待命"
                }
            }
        },
        VoiceState::Listening | VoiceState::Streaming => {
            let timer_text = format_elapsed(state.elapsed_ms);
            rsx! {
                div {
                    class: "lynx-pill",
                    width: "164px",
                    height: "38px",
                    border_radius: "19px",
                    background_image: "{surface_bg}",
                    border_width: "1px",
                    border_style: "solid",
                    border_color: "{PILL_BORDER_NEUTRAL}",
                    box_shadow: "{box_shadow}",
                    padding_left: "14px",
                    padding_right: "14px",
                    display: "flex",
                    flex_direction: "row",
                    align_items: "center",
                    justify_content: "space-between",

                    RecDotHalo { vad: state.vad_active, bright: state.dot_bright }
                    Waveform7 { levels: state.levels, vad: state.vad_active }
                    span {
                        width: "34px",
                        text_align: "right",
                        font_size: "11px",
                        color: "{PILL_TIMER_FG}",
                        flex_shrink: "0",
                        "{timer_text}"
                    }
                }
            }
        }
        VoiceState::Correcting => rsx! {
            div {
                width: "164px",
                height: "38px",
                border_radius: "19px",
                background_image: "{surface_bg}",
                border_width: "1px",
                border_style: "solid",
                border_color: "{PILL_BORDER_NEUTRAL}",
                box_shadow: "{box_shadow}",
                padding_left: "14px",
                padding_right: "14px",
                display: "flex",
                flex_direction: "row",
                align_items: "center",
                justify_content: "center",

                WaveDotsLoader { phase: state.wave_phase }
                span {
                    font_size: "12px",
                    color: "{TEXT_SECONDARY}",
                    margin_left: "9px",
                    "处理中"
                }
            }
        },
        VoiceState::Done => rsx! {
            div {
                width: "164px",
                height: "38px",
                border_radius: "19px",
                background_image: "{surface_bg}",
                border_width: "1px",
                border_style: "solid",
                border_color: "{PILL_BORDER_NEUTRAL}",
                box_shadow: "{box_shadow}",
                padding_left: "14px",
                padding_right: "14px",
                display: "flex",
                flex_direction: "row",
                align_items: "center",
                justify_content: "center",

                CheckBadge {}
                span {
                    font_size: "12px",
                    color: "{TEXT_PRIMARY}",
                    margin_left: "8px",
                    "已输入"
                }
            }
        },
        VoiceState::Error => {
            let err_label = if state.error_message.is_empty() {
                "识别失败，请重试".to_owned()
            } else {
                state.error_message.clone()
            };
            rsx! {
                div {
                    min_width: "188px",
                    max_width: "260px",
                    height: "38px",
                    border_radius: "19px",
                    background_image: "{surface_bg}",
                    border_width: "1px",
                    border_style: "solid",
                    border_color: "{SEMANTIC_ERROR_BORDER}",
                    box_shadow: "{box_shadow}",
                    padding_left: "14px",
                    padding_right: "14px",
                    display: "flex",
                    flex_direction: "row",
                    align_items: "center",
                    justify_content: "center",
                    onclick: move |_| {
                        if !embedded {
                            dismiss_pill_error(bridge.clone());
                        }
                    },

                    ErrorBadge {}
                    span {
                        font_size: "12px",
                        color: "{TEXT_PRIMARY}",
                        margin_left: "8px",
                        white_space: "nowrap",
                        overflow: "hidden",
                        "{err_label}"
                    }
                }
            }
        }
    }
}

#[component]
fn RecDotHalo(vad: bool, bright: bool) -> Element {
    let halo_class = match (vad, bright) {
        (true, true) => "rec-halo-vad-hi",
        (true, false) => "rec-halo-vad",
        (false, true) => "rec-halo-hi",
        (false, false) => "rec-halo",
    };
    let dot_class = match (vad, bright) {
        (true, true) => "rec-dot-vad-hi",
        (true, false) => "rec-dot-vad",
        (false, true) => "rec-dot-hi",
        (false, false) => "rec-dot",
    };

    rsx! {
        div {
            width: "16px",
            height: "16px",
            position: "relative",
            display: "flex",
            align_items: "center",
            justify_content: "center",
            flex_shrink: "0",

            // Keep halo and dot as siblings so halo opacity never multiplies the dot!
            div {
                class: "{halo_class}",
                position: "absolute",
                left: "0px",
                top: "0px",
                width: "16px",
                height: "16px",
                border_radius: "8px",
            }
            div {
                class: "{dot_class}",
                width: "7px",
                height: "7px",
                border_radius: "3.5px",
            }
        }
    }
}

#[component]
fn Waveform7(levels: [u8; 7], vad: bool) -> Element {
    rsx! {
        div {
            width: "38px",
            height: "20px",
            display: "flex",
            flex_direction: "row",
            align_items: "center",
            justify_content: "center",
            flex_shrink: "0",

            for (idx, level) in levels.iter().enumerate() {
                {
                    let px = bar_height_px_f32(*level as f32).min(18.0);
                    let mr = if idx < 6 { "4px" } else { "0px" };
                    let color = if !vad {
                        PILL_WAVE_QUIET
                    } else if (2..=4).contains(&idx) {
                        PILL_WAVE_PEAK
                    } else {
                        PILL_WAVE_SIDE
                    };
                    rsx! {
                        div {
                            key: "wbar-{idx}",
                            class: "wave-bar",
                            width: "2px",
                            height: "{px:.2}px",
                            border_radius: "1px",
                            background_color: "{color}",
                            margin_right: "{mr}",
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn WaveDotsLoader(phase: u8) -> Element {
    rsx! {
        div {
            display: "flex",
            flex_direction: "row",
            align_items: "center",
            justify_content: "center",
            flex_shrink: "0",

            for idx in 0..3usize {
                {
                    let op = dot_opacity(phase, idx);
                    let mr = if idx < 2 { "4px" } else { "0px" };
                    rsx! {
                        div {
                            key: "wdot-{idx}",
                            width: "5px",
                            height: "5px",
                            border_radius: "2.5px",
                            background_color: "{TEXT_PRIMARY}",
                            opacity: "{op:.2}",
                            margin_right: "{mr}",
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn CheckBadge() -> Element {
    rsx! {
        div {
            width: "18px",
            height: "18px",
            border_radius: "9px",
            background_color: "rgba(255,255,255,0.12)",
            display: "flex",
            align_items: "center",
            justify_content: "center",
            flex_shrink: "0",

            div {
                width: "8px",
                height: "4.5px",
                border_left_width: "2px",
                border_left_style: "solid",
                border_left_color: "{TEXT_PRIMARY}",
                border_bottom_width: "2px",
                border_bottom_style: "solid",
                border_bottom_color: "{TEXT_PRIMARY}",
                transform: "rotate(-45deg)",
                margin_top: "-2px",
            }
        }
    }
}

#[component]
fn ErrorBadge() -> Element {
    rsx! {
        div {
            width: "18px",
            height: "18px",
            border_radius: "9px",
            background_color: "{SEMANTIC_ERROR_BG}",
            display: "flex",
            flex_direction: "column",
            align_items: "center",
            justify_content: "center",
            flex_shrink: "0",

            div {
                width: "2px",
                height: "6px",
                border_radius: "1px",
                background_color: "{SEMANTIC_ERROR}",
                margin_bottom: "2px",
            }
            div {
                width: "2px",
                height: "2px",
                border_radius: "1px",
                background_color: "{SEMANTIC_ERROR}",
            }
        }
    }
}
