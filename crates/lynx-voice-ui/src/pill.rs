//! Calm, product-grade floating stadium voice pill (`340×104` transparent canvas).
//!
//! `font_family` is declared once at the root container rather than repeated on
//! child nodes to avoid redundant Skia font-manager lookups on Linux.

use lynx_dioxus::prelude::*;

use crate::model::{AppState, VoiceState, bar_height_px, dot_opacity, format_elapsed};
use crate::state::{APP_STATE, dismiss_pill_error};
use crate::theme::{
    ACCENT_AMBER, ACCENT_SLATE, BACKDROP_HEX, FONT_FAMILY, PILL_BORDER_DONE, PILL_BORDER_ERROR,
    PILL_BORDER_IDLE, PILL_BORDER_LISTENING, PILL_BORDER_RECOGNIZING, PILL_DONE_BG,
    PILL_DONE_CHECK, PILL_DONE_FG, PILL_ERROR_BG, PILL_ERROR_FG, PILL_ERROR_RING, PILL_LABEL_CALM,
    PILL_SHADOW, PILL_SURFACE_BOT, PILL_SURFACE_TOP, PILL_TIMER_FG, PILL_WAVE_ACTIVE,
    PILL_WAVE_PEAK, PILL_WAVE_QUIET,
};

/// Standalone Overlay Pill root page for `--mode pill`.
#[component]
pub fn PillWindow() -> Element {
    let state = APP_STATE.read().clone();
    let root_bg = if state.transparent {
        "transparent"
    } else {
        BACKDROP_HEX
    };

    // Zero startup flash: render an empty transparent canvas while Idle.
    if state.voice_state == VoiceState::Idle {
        return rsx! {
            div {
                width: "100%",
                height: "100%",
                background_color: "{root_bg}",
            }
        };
    }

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

            OverlayPillCard { state, embedded: false }
        }
    }
}

/// Reusable stadium capsule rendered standalone in Pill mode or centered in Dashboard preview.
#[component]
pub fn OverlayPillCard(state: AppState, embedded: bool) -> Element {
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
                width: "168px",
                height: "40px",
                border_radius: "20px",
                background_image: "{surface_bg}",
                border_width: "1px",
                border_style: "solid",
                border_color: "{PILL_BORDER_IDLE}",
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
                    background_color: "{ACCENT_SLATE}",
                    margin_right: "8px",
                }
                span {
                    font_size: "12px",
                    color: "{PILL_TIMER_FG}",
                    "待命"
                }
            }
        },
        VoiceState::Listening | VoiceState::Streaming => {
            let timer_text = format_elapsed(state.elapsed_ms);
            rsx! {
                div {
                    width: "168px",
                    height: "40px",
                    border_radius: "20px",
                    background_image: "{surface_bg}",
                    border_width: "1px",
                    border_style: "solid",
                    border_color: "{PILL_BORDER_LISTENING}",
                    box_shadow: "{box_shadow}",
                    padding_left: "14px",
                    padding_right: "14px",
                    display: "flex",
                    flex_direction: "row",
                    align_items: "center",
                    justify_content: "space-between",

                    RecDotHalo { tick: state.breath_tick, vad: state.vad_active }
                    Waveform7 { levels: state.levels, vad: state.vad_active }
                    span {
                        width: "36px",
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
                width: "168px",
                height: "40px",
                border_radius: "20px",
                background_image: "{surface_bg}",
                border_width: "1px",
                border_style: "solid",
                border_color: "{PILL_BORDER_RECOGNIZING}",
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
                    color: "{PILL_LABEL_CALM}",
                    margin_left: "9px",
                    "处理中"
                }
            }
        },
        VoiceState::Done => rsx! {
            div {
                width: "168px",
                height: "40px",
                border_radius: "20px",
                background_image: "{surface_bg}",
                border_width: "1px",
                border_style: "solid",
                border_color: "{PILL_BORDER_DONE}",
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
                    font_weight: "bold",
                    color: "{PILL_DONE_FG}",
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
                    min_width: "196px",
                    max_width: "256px",
                    height: "40px",
                    border_radius: "20px",
                    background_image: "{surface_bg}",
                    border_width: "1px",
                    border_style: "solid",
                    border_color: "{PILL_BORDER_ERROR}",
                    box_shadow: "{box_shadow}",
                    padding_left: "14px",
                    padding_right: "14px",
                    display: "flex",
                    flex_direction: "row",
                    align_items: "center",
                    justify_content: "center",
                    onclick: move |_| {
                        if !embedded {
                            dismiss_pill_error();
                        }
                    },

                    ErrorBadge {}
                    span {
                        font_size: "12px",
                        color: "{PILL_ERROR_FG}",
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
fn RecDotHalo(tick: u32, vad: bool) -> Element {
    let halo_alpha = if vad {
        match tick % 4 {
            0 => "0.18",
            1 => "0.28",
            2 => "0.36",
            _ => "0.24",
        }
    } else {
        match tick % 4 {
            0 => "0.12",
            1 => "0.18",
            2 => "0.22",
            _ => "0.16",
        }
    };
    let halo_bg = format!("rgba(16,185,129,{halo_alpha})");

    rsx! {
        div {
            width: "16px",
            height: "16px",
            border_radius: "8px",
            background_color: "{halo_bg}",
            display: "flex",
            align_items: "center",
            justify_content: "center",
            flex_shrink: "0",

            div {
                width: "8px",
                height: "8px",
                border_radius: "4px",
                background_color: "{PILL_WAVE_ACTIVE}",
            }
        }
    }
}

#[component]
fn Waveform7(levels: [u8; 7], vad: bool) -> Element {
    rsx! {
        div {
            width: "45px",
            height: "20px",
            display: "flex",
            flex_direction: "row",
            align_items: "center",
            justify_content: "center",
            flex_shrink: "0",

            for (idx, level) in levels.iter().enumerate() {
                {
                    let px = bar_height_px(*level);
                    let mr = if idx < 6 { "4px" } else { "0px" };
                    let color = if !vad {
                        PILL_WAVE_QUIET
                    } else if (2..=4).contains(&idx) {
                        PILL_WAVE_PEAK
                    } else {
                        PILL_WAVE_ACTIVE
                    };
                    rsx! {
                        div {
                            key: "wbar-{idx}",
                            width: "3px",
                            height: "{px}px",
                            border_radius: "1.5px",
                            background_color: "{color}",
                            margin_right: "{mr}",
                            transition: "height 90ms ease",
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
                            background_color: "{ACCENT_AMBER}",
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
            width: "20px",
            height: "20px",
            border_radius: "10px",
            background_color: "{PILL_DONE_BG}",
            border_width: "1.5px",
            border_style: "solid",
            border_color: "{PILL_WAVE_ACTIVE}",
            display: "flex",
            align_items: "center",
            justify_content: "center",
            flex_shrink: "0",

            div {
                width: "5px",
                height: "9px",
                border_top_width: "0px",
                border_left_width: "0px",
                border_right_width: "2px",
                border_right_style: "solid",
                border_right_color: "{PILL_DONE_CHECK}",
                border_bottom_width: "2px",
                border_bottom_style: "solid",
                border_bottom_color: "{PILL_DONE_CHECK}",
                transform: "rotate(42deg)",
                margin_bottom: "2px",
            }
        }
    }
}

#[component]
fn ErrorBadge() -> Element {
    rsx! {
        div {
            width: "20px",
            height: "20px",
            border_radius: "10px",
            background_color: "{PILL_ERROR_BG}",
            border_width: "1.5px",
            border_style: "solid",
            border_color: "{PILL_ERROR_RING}",
            display: "flex",
            flex_direction: "column",
            align_items: "center",
            justify_content: "center",
            flex_shrink: "0",

            div {
                width: "2px",
                height: "7px",
                border_radius: "1px",
                background_color: "{PILL_ERROR_FG}",
                margin_bottom: "2px",
            }
            div {
                width: "2px",
                height: "2px",
                border_radius: "1px",
                background_color: "{PILL_ERROR_FG}",
            }
        }
    }
}
