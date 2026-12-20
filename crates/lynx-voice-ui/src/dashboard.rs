//! Dashboard / Settings & Bench view (~720×560).
//!
//! Note: `font_family` is intentionally declared once at the root container
//! rather than repeated on every child `span`/`button`, avoiding repeated
//! Skia font-manager lookups on Linux where Fontconfig is disabled.

use lynx_dioxus::prelude::*;

use crate::model::{AsrEngine, CommitStrategy, VoiceState};
use crate::pill::OverlayPillCard;
use crate::state::{APP_STATE, start_replay};
use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_BLUE_SOFT, ACCENT_CYAN, ACCENT_EMERALD,
    ACCENT_EMERALD_SOFT, BACKDROP_HEX, BAR_COLD_START, BAR_JITTER, BAR_TAIL, BAR_TTFP,
    BORDER_STRONG, BORDER_SUBTLE, FONT_FAMILY, SURFACE_CARD, SURFACE_ELEVATED, SURFACE_SUBTLE,
    TEXT_DIM, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};

#[component]
pub fn DashboardWindow() -> Element {
    let state = APP_STATE.read().clone();
    let bridge = use_lynx_bridge();
    let budget = state.engine.budget();
    let total_ms = budget.total_ms();

    rsx! {
        div {
            width: "100%",
            height: "100%",
            background_color: "{BACKDROP_HEX}",
            font_family: "{FONT_FAMILY}",
            padding_left: "18px",
            padding_right: "18px",
            padding_top: "14px",
            padding_bottom: "14px",
            display: "flex",
            flex_direction: "column",

            // Header bar (height 40px)
            div {
                height: "40px",
                margin_bottom: "8px",
                display: "flex",
                flex_direction: "row",
                align_items: "center",
                justify_content: "space-between",

                div {
                    display: "flex",
                    flex_direction: "row",
                    align_items: "center",

                    div {
                        width: "30px",
                        height: "30px",
                        border_radius: "9px",
                        background_image: "linear-gradient(135deg, #10B981, #0EA5E9)",
                        margin_right: "10px",
                        display: "flex",
                        align_items: "center",
                        justify_content: "center",
                        span {
                            font_size: "13px",
                            font_weight: "bold",
                            color: "#061318",
                            "LV"
                        }
                    }

                    div {
                        display: "flex",
                        flex_direction: "column",
                        span {
                            font_size: "16px",
                            font_weight: "bold",
                            color: "{TEXT_PRIMARY}",
                            "LynxVoice 控制台"
                        }
                        span {
                            font_size: "11px",
                            color: "{TEXT_MUTED}",
                            "Ryzen 7 5800X · Wayland + niri 低延迟语音输入基准"
                        }
                    }
                }

                div {
                    display: "flex",
                    flex_direction: "row",
                    align_items: "center",

                    div {
                        background_color: "{SURFACE_ELEVATED}",
                        border_width: "1px",
                        border_style: "solid",
                        border_color: "{BORDER_SUBTLE}",
                        border_radius: "8px",
                        padding_left: "9px",
                        padding_right: "9px",
                        padding_top: "5px",
                        padding_bottom: "5px",
                        margin_right: "8px",
                        display: "flex",
                        flex_direction: "row",
                        align_items: "center",
                        div {
                            width: "6px",
                            height: "6px",
                            border_radius: "3px",
                            background_color: "{state.voice_state.accent()}",
                            margin_right: "6px",
                        }
                        span {
                            font_size: "11px",
                            color: "{TEXT_SECONDARY}",
                            "当前: {state.voice_state.label()}"
                        }
                    }

                    button {
                        height: "30px",
                        padding_left: "12px",
                        padding_right: "12px",
                        background_color: "{ACCENT_BLUE}",
                        border_radius: "8px",
                        display: "flex",
                        align_items: "center",
                        justify_content: "center",
                        onclick: move |_| start_replay(bridge.clone()),
                        span {
                            font_size: "11px",
                            font_weight: "bold",
                            color: "#FFFFFF",
                            if state.replay_active { "回放中…" } else { "模拟回放 2.wav" }
                        }
                    }
                }
            }

            // Live Pill Preview Strip (height 120px)
            div {
                height: "120px",
                margin_bottom: "8px",
                background_color: "{SURFACE_CARD}",
                border_width: "1px",
                border_style: "solid",
                border_color: "{BORDER_SUBTLE}",
                border_radius: "14px",
                padding_left: "14px",
                padding_right: "14px",
                padding_top: "10px",
                padding_bottom: "10px",
                display: "flex",
                flex_direction: "column",
                justify_content: "space-between",

                div {
                    display: "flex",
                    flex_direction: "row",
                    align_items: "center",
                    justify_content: "space-between",
                    margin_bottom: "6px",

                    span {
                        font_size: "11px",
                        font_weight: "bold",
                        color: "{TEXT_MUTED}",
                        "悬浮胶囊实时预览 (Overlay Pill)"
                    }

                    div {
                        display: "flex",
                        flex_direction: "row",
                        align_items: "center",

                        for (idx, preset) in VoiceState::ALL.iter().copied().enumerate() {
                            {
                                let active = state.voice_state == preset;
                                let bg = if active { preset.badge_bg() } else { SURFACE_SUBTLE };
                                let fg = if active { preset.badge_fg() } else { TEXT_DIM };
                                let bc = if active { preset.accent() } else { BORDER_SUBTLE };
                                let mr = if idx < VoiceState::ALL.len() - 1 { "4px" } else { "0px" };
                                rsx! {
                                    button {
                                        key: "{preset.as_arg()}",
                                        height: "20px",
                                        padding_left: "7px",
                                        padding_right: "7px",
                                        margin_right: "{mr}",
                                        background_color: "{bg}",
                                        border_width: "1px",
                                        border_style: "solid",
                                        border_color: "{bc}",
                                        border_radius: "6px",
                                        display: "flex",
                                        align_items: "center",
                                        justify_content: "center",
                                        onclick: move |_| {
                                            let mut s = APP_STATE.write();
                                            s.replay_gen = s.replay_gen.wrapping_add(1);
                                            s.apply_static_preset(preset);
                                        },
                                        span {
                                            font_size: "10px",
                                            font_weight: if active { "bold" } else { "normal" },
                                            color: "{fg}",
                                            "{preset.short_label()}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                div {
                    flex: "1",
                    display: "flex",
                    align_items: "center",
                    justify_content: "center",
                    OverlayPillCard { state: state.clone(), embedded: true }
                }
            }

            // Middle row: Engine selector + Commit strategy (height 150px)
            div {
                height: "150px",
                margin_bottom: "8px",
                display: "flex",
                flex_direction: "row",

                // Engine selector card
                div {
                    flex: "1",
                    margin_right: "10px",
                    background_color: "{SURFACE_CARD}",
                    border_width: "1px",
                    border_style: "solid",
                    border_color: "{BORDER_SUBTLE}",
                    border_radius: "14px",
                    padding_left: "10px",
                    padding_right: "10px",
                    padding_top: "9px",
                    padding_bottom: "9px",
                    display: "flex",
                    flex_direction: "column",

                    SectionHeader { title: "ASR 识别引擎", tag: state.engine.short_tag().to_owned() }

                    for (idx, engine) in AsrEngine::ALL.iter().copied().enumerate() {
                        {
                            let selected = state.engine == engine;
                            let bg = if selected { ACCENT_BLUE_BG } else { SURFACE_SUBTLE };
                            let bc = if selected { ACCENT_BLUE } else { BORDER_SUBTLE };
                            let fg = if selected { TEXT_PRIMARY } else { TEXT_SECONDARY };
                            let mb = if idx < 2 { "4px" } else { "0px" };
                            let b = engine.budget();
                            rsx! {
                                button {
                                    key: "{engine.short_tag()}",
                                    height: "34px",
                                    margin_bottom: "{mb}",
                                    padding_left: "9px",
                                    padding_right: "9px",
                                    background_color: "{bg}",
                                    border_width: "1px",
                                    border_style: "solid",
                                    border_color: "{bc}",
                                    border_radius: "9px",
                                    display: "flex",
                                    flex_direction: "row",
                                    align_items: "center",
                                    justify_content: "space-between",
                                    onclick: move |_| APP_STATE.write().engine = engine,

                                    div {
                                        display: "flex",
                                        flex_direction: "row",
                                        align_items: "center",
                                        div {
                                            width: "8px",
                                            height: "8px",
                                            border_radius: "4px",
                                            background_color: if selected { ACCENT_CYAN } else { BORDER_STRONG },
                                            margin_right: "8px",
                                        }
                                        div {
                                            display: "flex",
                                            flex_direction: "column",
                                            span {
                                                font_size: "11px",
                                                font_weight: "bold",
                                                color: "{fg}",
                                                "{engine.label()}"
                                            }
                                            span {
                                                font_size: "9px",
                                                color: "{TEXT_MUTED}",
                                                "{engine.subtitle()}"
                                            }
                                        }
                                    }
                                    span {
                                        font_size: "10px",
                                        font_weight: "bold",
                                        color: if selected { ACCENT_BLUE_SOFT } else { TEXT_DIM },
                                        "{b.total_ms()}ms"
                                    }
                                }
                            }
                        }
                    }
                }

                // Commit strategy card
                div {
                    flex: "1",
                    background_color: "{SURFACE_CARD}",
                    border_width: "1px",
                    border_style: "solid",
                    border_color: "{BORDER_SUBTLE}",
                    border_radius: "14px",
                    padding_left: "10px",
                    padding_right: "10px",
                    padding_top: "9px",
                    padding_bottom: "9px",
                    display: "flex",
                    flex_direction: "column",

                    SectionHeader { title: "上屏提交策略", tag: "Wayland".to_owned() }

                    for (idx, strategy) in CommitStrategy::ALL.iter().copied().enumerate() {
                        {
                            let selected = state.commit_strategy == strategy;
                            let bg = if selected { "#0C2922" } else { SURFACE_SUBTLE };
                            let bc = if selected { ACCENT_EMERALD } else { BORDER_SUBTLE };
                            let fg = if selected { TEXT_PRIMARY } else { TEXT_SECONDARY };
                            let mb = if idx < 2 { "4px" } else { "0px" };
                            let pill_text = if strategy == CommitStrategy::Fcitx5Bridge {
                                "规划"
                            } else if selected {
                                "当前"
                            } else {
                                "可用"
                            };
                            rsx! {
                                button {
                                    key: "{strategy.label()}",
                                    height: "34px",
                                    margin_bottom: "{mb}",
                                    padding_left: "9px",
                                    padding_right: "9px",
                                    background_color: "{bg}",
                                    border_width: "1px",
                                    border_style: "solid",
                                    border_color: "{bc}",
                                    border_radius: "9px",
                                    display: "flex",
                                    flex_direction: "row",
                                    align_items: "center",
                                    justify_content: "space-between",
                                    onclick: move |_| APP_STATE.write().commit_strategy = strategy,

                                    div {
                                        display: "flex",
                                        flex_direction: "row",
                                        align_items: "center",
                                        div {
                                            width: "8px",
                                            height: "8px",
                                            border_radius: "4px",
                                            background_color: if selected { ACCENT_EMERALD } else { BORDER_STRONG },
                                            margin_right: "8px",
                                        }
                                        div {
                                            display: "flex",
                                            flex_direction: "column",
                                            span {
                                                font_size: "11px",
                                                font_weight: "bold",
                                                color: "{fg}",
                                                "{strategy.label()}"
                                            }
                                            span {
                                                font_size: "9px",
                                                color: "{TEXT_MUTED}",
                                                "{strategy.subtitle()}"
                                            }
                                        }
                                    }
                                    span {
                                        font_size: "10px",
                                        font_weight: "bold",
                                        color: if selected { ACCENT_EMERALD_SOFT } else { TEXT_DIM },
                                        "{pill_text}"
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Bottom row: Latency Budget Chart + Recent Utterance History
            div {
                flex: "1",
                display: "flex",
                flex_direction: "row",
                min_height: "182px",

                // Latency Budget Bar Chart
                div {
                    width: "306px",
                    margin_right: "10px",
                    background_color: "{SURFACE_CARD}",
                    border_width: "1px",
                    border_style: "solid",
                    border_color: "{BORDER_SUBTLE}",
                    border_radius: "14px",
                    padding: "11px",
                    display: "flex",
                    flex_direction: "column",
                    justify_content: "space-between",

                    div {
                        display: "flex",
                        flex_direction: "column",

                        SectionHeader { title: "实测延迟预算拆解", tag: format!("合计 {total_ms}ms") }

                        // Stacked overview bar
                        div {
                            width: "100%",
                            height: "10px",
                            border_radius: "5px",
                            background_color: "{SURFACE_SUBTLE}",
                            overflow: "hidden",
                            display: "flex",
                            flex_direction: "row",
                            margin_bottom: "10px",
                            div { width: "{budget.bar_width_pct(budget.cold_start_ms)}%", height: "10px", background_color: "{BAR_COLD_START}" }
                            div { width: "{budget.bar_width_pct(budget.ttfp_ms)}%", height: "10px", background_color: "{BAR_TTFP}" }
                            div { width: "{budget.bar_width_pct(budget.jitter_ms)}%", height: "10px", background_color: "{BAR_JITTER}" }
                            div { width: "{budget.bar_width_pct(budget.tail_ms)}%", height: "10px", background_color: "{BAR_TAIL}" }
                        }

                        LatencyRow { label: budget.cold_label, ms: budget.cold_start_ms, pct: budget.bar_width_pct(budget.cold_start_ms), color: BAR_COLD_START }
                        LatencyRow { label: budget.ttfp_label, ms: budget.ttfp_ms, pct: budget.bar_width_pct(budget.ttfp_ms), color: BAR_TTFP }
                        LatencyRow { label: budget.jitter_label, ms: budget.jitter_ms, pct: budget.bar_width_pct(budget.jitter_ms), color: BAR_JITTER }
                        LatencyRow { label: budget.tail_label, ms: budget.tail_ms, pct: budget.bar_width_pct(budget.tail_ms), color: BAR_TAIL }
                    }

                    span {
                        font_size: "10px",
                        line_height: "14px",
                        color: "{TEXT_DIM}",
                        "{budget.note}"
                    }
                }

                // Recent Utterance History
                div {
                    flex: "1",
                    background_color: "{SURFACE_CARD}",
                    border_width: "1px",
                    border_style: "solid",
                    border_color: "{BORDER_SUBTLE}",
                    border_radius: "14px",
                    padding_left: "10px",
                    padding_right: "10px",
                    padding_top: "8px",
                    padding_bottom: "8px",
                    display: "flex",
                    flex_direction: "column",
                    overflow: "hidden",

                    SectionHeader { title: "实测转写记录 (test_wavs)", tag: format!("{} 条", state.history.len()) }

                    div {
                        flex: "1",
                        overflow_y: "scroll",
                        display: "flex",
                        flex_direction: "column",

                        for (idx, item) in state.history.iter().enumerate() {
                            {
                                let mb = if idx + 1 < state.history.len() { "3px" } else { "0px" };
                                rsx! {
                                    div {
                                        key: "{item.id}",
                                        background_color: "{SURFACE_SUBTLE}",
                                        border_width: "1px",
                                        border_style: "solid",
                                        border_color: "{BORDER_SUBTLE}",
                                        border_radius: "8px",
                                        padding_left: "7px",
                                        padding_right: "7px",
                                        padding_top: "3px",
                                        padding_bottom: "3px",
                                        margin_bottom: "{mb}",
                                        display: "flex",
                                        flex_direction: "column",

                                        div {
                                            display: "flex",
                                            flex_direction: "row",
                                            align_items: "center",
                                            justify_content: "space-between",
                                            margin_bottom: "1px",

                                            div {
                                                display: "flex",
                                                flex_direction: "row",
                                                align_items: "center",
                                                span {
                                                    font_size: "9px",
                                                    color: "{TEXT_DIM}",
                                                    margin_right: "6px",
                                                    "{item.time_label}"
                                                }
                                                span {
                                                    font_size: "9px",
                                                    font_weight: "bold",
                                                    color: "{ACCENT_BLUE_SOFT}",
                                                    margin_right: "6px",
                                                    "{item.engine.short_tag()}"
                                                }
                                                span {
                                                    font_size: "8.5px",
                                                    color: "{TEXT_MUTED}",
                                                    "{item.pass_label}"
                                                }
                                            }
                                            span {
                                                font_size: "9px",
                                                color: "{ACCENT_EMERALD_SOFT}",
                                                "TTFP {item.ttfp_ms}ms · 尾 {item.tail_ms}ms"
                                            }
                                        }

                                        span {
                                            font_size: "10px",
                                            line_height: "13px",
                                            color: "{TEXT_PRIMARY}",
                                            "{item.text}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn SectionHeader(title: &'static str, tag: String) -> Element {
    rsx! {
        div {
            display: "flex",
            flex_direction: "row",
            align_items: "center",
            justify_content: "space-between",
            margin_bottom: "5px",
            span {
                font_size: "11px",
                font_weight: "bold",
                color: "{TEXT_MUTED}",
                "{title}"
            }
            span {
                font_size: "10px",
                font_weight: "bold",
                color: "{TEXT_SECONDARY}",
                "{tag}"
            }
        }
    }
}

#[component]
fn LatencyRow(label: &'static str, ms: u32, pct: u32, color: &'static str) -> Element {
    rsx! {
        div {
            display: "flex",
            flex_direction: "row",
            align_items: "center",
            margin_bottom: "8px",

            span {
                width: "66px",
                font_size: "10px",
                color: "{TEXT_SECONDARY}",
                "{label}"
            }
            div {
                flex: "1",
                height: "8px",
                border_radius: "4px",
                background_color: "{SURFACE_SUBTLE}",
                margin_right: "8px",
                overflow: "hidden",
                div {
                    width: "{pct}%",
                    height: "8px",
                    border_radius: "4px",
                    background_color: "{color}",
                    transition: "width 0.25s ease",
                }
            }
            span {
                width: "46px",
                text_align: "right",
                font_size: "10px",
                font_weight: "bold",
                color: "{TEXT_PRIMARY}",
                "{ms}ms"
            }
        }
    }
}
