//! Quiet, graphite floating stadium voice pill (`340×176` transparent canvas).
//!
//! Design system v2: pure neutral graphite surface (`#222225 → #161619`),
//! subtle `1px rgba(255,255,255,0.12)` glass edge, soft breathing system-red
//! indicator dot (`#FF453A`), and delicate `2px` silver-white 7-bar waveform.
//!
//! `font_family` is declared once at the root container rather than repeated on
//! child nodes to avoid redundant Skia font-manager lookups on Linux.

use lynx_dioxus::prelude::*;

use crate::model::{AppState, VoiceState, bar_height_px_f32, dot_opacity, format_elapsed};
use crate::state::{
    APP_STATE, LIVE_CAPTION_MOTION, PILL_MOTION, animate_live_caption, dismiss_pill_error,
};
use crate::theme::{
    CANVAS_BG, FONT_FAMILY, PILL_BORDER_NEUTRAL, PILL_SHADOW, PILL_SURFACE_BOT, PILL_SURFACE_TOP,
    PILL_TIMER_FG, PILL_WAVE_PEAK, PILL_WAVE_QUIET, PILL_WAVE_SIDE, SEMANTIC_ERROR,
    SEMANTIC_ERROR_BG, SEMANTIC_ERROR_BORDER, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_TERTIARY,
};

const CAPTION_WIDTH: f32 = 300.0;
const CAPTION_MAX_LINE_WIDTH: f32 = 258.0;
const CAPTION_LINE_HEIGHT: f32 = 18.0;
const CAPTION_VERTICAL_CHROME: f32 = 16.0; // 1px border + 6px top + 8px bottom
const CAPTION_MAX_LINES: usize = 3;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CaptionLayout {
    lines: Vec<String>,
    truncated: bool,
}

fn caption_char_width(ch: char) -> f32 {
    if ch.is_ascii() {
        if ch.is_whitespace() { 3.4 } else { 6.8 }
    } else {
        12.0
    }
}

fn caption_layout(raw: &str) -> CaptionLayout {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut width = 0.0f32;
    let chars: Vec<char> = raw.chars().collect();
    let mut idx = 0usize;
    let mut pending_space = false;
    let space_width = caption_char_width(' ');

    let flush = |lines: &mut Vec<String>, current: &mut String, width: &mut f32| {
        let line = current.trim_end().to_owned();
        if !line.is_empty() {
            lines.push(line);
        }
        current.clear();
        *width = 0.0;
    };

    while idx < chars.len() {
        let ch = chars[idx];
        if ch.is_whitespace() {
            pending_space = true;
            idx += 1;
            continue;
        }
        if ch.is_ascii() {
            let start = idx;
            while idx < chars.len() && chars[idx].is_ascii() && !chars[idx].is_whitespace() {
                idx += 1;
            }
            let word: String = chars[start..idx].iter().collect();
            let word_width: f32 = word.chars().map(caption_char_width).sum();
            let separator = if pending_space && !current.is_empty() {
                space_width
            } else {
                0.0
            };
            if !current.is_empty() && width + separator + word_width > CAPTION_MAX_LINE_WIDTH {
                flush(&mut lines, &mut current, &mut width);
                pending_space = false;
            }
            if pending_space && !current.is_empty() {
                current.push(' ');
                width += space_width;
            }
            if word_width > CAPTION_MAX_LINE_WIDTH {
                for c in word.chars() {
                    let cw = caption_char_width(c);
                    if !current.is_empty() && width + cw > CAPTION_MAX_LINE_WIDTH {
                        flush(&mut lines, &mut current, &mut width);
                    }
                    current.push(c);
                    width += cw;
                }
            } else {
                current.push_str(&word);
                width += word_width;
            }
            pending_space = false;
        } else {
            let cw = caption_char_width(ch);
            if pending_space && !current.is_empty() {
                if width + space_width + cw > CAPTION_MAX_LINE_WIDTH {
                    flush(&mut lines, &mut current, &mut width);
                } else {
                    current.push(' ');
                    width += space_width;
                }
            }
            pending_space = false;
            if !current.is_empty() && width + cw > CAPTION_MAX_LINE_WIDTH {
                flush(&mut lines, &mut current, &mut width);
            }
            current.push(ch);
            width += cw;
            idx += 1;
        }
    }
    if !current.trim().is_empty() {
        lines.push(current.trim_end().to_owned());
    }
    let truncated = lines.len() > CAPTION_MAX_LINES;
    if truncated {
        let start = lines.len() - CAPTION_MAX_LINES;
        lines.drain(..start);
    }
    CaptionLayout { lines, truncated }
}

fn caption_height(lines: usize) -> f32 {
    if lines == 0 {
        0.0
    } else {
        lines.min(CAPTION_MAX_LINES) as f32 * CAPTION_LINE_HEIGHT + CAPTION_VERTICAL_CHROME
    }
}

/// Standalone Overlay Pill root page for `--mode pill`.
#[component]
pub fn PillWindow() -> Element {
    let bridge = use_lynx_bridge();
    let state = APP_STATE.read().clone();
    let root_bg = if state.transparent {
        "transparent"
    } else {
        CANVAS_BG
    };

    // Keep the transition target mounted and retain the last rendered card during exit.
    let last_card = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(None)));
    let last_caption =
        use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(None::<CaptionLayout>)));
    let motion = *PILL_MOTION.read();
    let opacity = motion.opacity;
    let y = motion.y;
    let scale = 1.0 - y / 80.0;
    let session = match state.voice_state {
        VoiceState::Listening | VoiceState::Streaming => state.active_session_id.clone(),
        _ => None,
    };
    let exiting = state.voice_state == VoiceState::Idle && opacity > 0.0;
    let mut pill_text_enabled = use_signal_sync(|| crate::config::load_settings().show_pill_text);
    use_effect(use_reactive((&session,), move |_| {
        let enabled = crate::config::load_settings().show_pill_text;
        if *pill_text_enabled.peek() != enabled {
            pill_text_enabled.set(enabled);
        }
    }));
    let live_caption = if *pill_text_enabled.read() && state.voice_state != VoiceState::Idle {
        let layout = caption_layout(&state.partial_text);
        if layout.lines.is_empty() {
            None
        } else {
            *last_caption.borrow_mut() = Some(layout.clone());
            Some(layout)
        }
    } else {
        None
    };
    let caption_lines = match &live_caption {
        Some(layout) => layout.lines.clone(),
        None if exiting => last_caption
            .borrow()
            .as_ref()
            .map(|layout| layout.lines.clone())
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let caption_truncated = match &live_caption {
        Some(layout) => layout.truncated,
        None if exiting => last_caption
            .borrow()
            .as_ref()
            .is_some_and(|layout| layout.truncated),
        None => false,
    };
    let caption_height_px = if live_caption.is_some() {
        caption_height(caption_lines.len())
    } else {
        0.0
    };
    use_effect(use_reactive((&caption_height_px,), move |(target,)| {
        animate_live_caption(target, bridge.clone());
    }));
    let caption_motion = *LIVE_CAPTION_MOTION.read();
    let box_shadow = if state.transparent && !state.soft_shadow {
        "none"
    } else {
        PILL_SHADOW
    };
    let surface_bg = format!("linear-gradient(180deg, {PILL_SURFACE_TOP}, {PILL_SURFACE_BOT})");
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
            flex_direction: "column",
            align_items: "center",
            justify_content: "flex-end",
            padding_top: "16px",
            padding_bottom: "33px",
            padding_left: "20px",
            padding_right: "20px",

            div {
                opacity: "{opacity:.3}",
                transform: "translateY({y:.2}px) scale({scale:.4})",
                display: "flex",
                flex_direction: "column",
                align_items: "center",

                div {
                    position: "relative",
                    {card}
                    if cfg!(unix) && crate::state::ipc_socket_path().is_some() {
                        SettingsShortcut { session, exiting }
                    }
                }

                div {
                    width: "{CAPTION_WIDTH}px",
                    margin_top: "8px",
                    overflow: "hidden",
                    flex_shrink: "0",
                    border_radius: "16px",
                    box_shadow: "{box_shadow}",
                    height: "{caption_motion.height:.2}px",
                    opacity: "{caption_motion.opacity:.3}",

                    if !caption_lines.is_empty() {
                        div {
                            width: "100%",
                            height: "100%",
                            position: "relative",
                            overflow: "hidden",
                            border_radius: "16px",
                            background_image: "{surface_bg}",
                            border_width: "1px",
                            border_style: "solid",
                            border_color: "{PILL_BORDER_NEUTRAL}",
                            display: "flex",
                            flex_direction: "column",
                            padding_top: "6px",
                            padding_bottom: "8px",
                            padding_left: "14px",
                            padding_right: "14px",

                            for (idx, line) in caption_lines.iter().enumerate() {
                                div {
                                    key: "caption-line-{idx}",
                                    width: "100%",
                                    height: "{CAPTION_LINE_HEIGHT}px",
                                    line_height: "{CAPTION_LINE_HEIGHT}px",
                                    font_size: "12px",
                                    color: "{TEXT_PRIMARY}",
                                    white_space: "nowrap",
                                    overflow: "hidden",
                                    flex_shrink: "0",
                                    "{line}"
                                }
                            }

                            if caption_truncated {
                                div {
                                    position: "absolute",
                                    left: "0px",
                                    top: "0px",
                                    width: "298px",
                                    height: "14px",
                                    background_image: "linear-gradient(180deg, #222225 0%, rgba(34,34,37,0.78) 55%, rgba(34,34,37,0) 100%)",
                                }
                            }
                        }
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_layout_handles_empty_and_short_text() {
        let empty = caption_layout("");
        assert!(empty.lines.is_empty() && !empty.truncated);
        assert_eq!(caption_height(0), 0.0);

        let short = caption_layout("你好世界");
        assert_eq!(short.lines, ["你好世界"]);
        assert!(!short.truncated);
        assert_eq!(caption_height(short.lines.len()), 34.0);
    }

    #[test]
    fn caption_layout_wraps_and_keeps_latest_three_lines() {
        let raw = "一二三四五六七八九十".repeat(10);
        let layout = caption_layout(&raw);
        assert_eq!(layout.lines.len(), 3);
        assert!(layout.truncated);
        assert!(layout.lines[2].ends_with("九十"));
        assert_eq!(caption_height(layout.lines.len()), 70.0);
        assert_eq!(caption_height(2), 52.0);
    }

    #[test]
    fn caption_layout_preserves_word_boundaries_without_phantom_spaces() {
        let joined = caption_layout("中文abc");
        assert_eq!(joined.lines, ["中文abc"]);

        let spaced = caption_layout("frequently 频繁的");
        assert_eq!(spaced.lines, ["frequently 频繁的"]);
    }
}
