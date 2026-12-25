//! Restrained, neutral dark Settings panel (`--mode settings`).
//!
//! Follows LynxVoice design system v2 principles (neutral charcoal surfaces,
//! hairline dividers, single subtle accent, normal body weights, zero nested
//! glowing boxes) while staying minimal and functional rather than copying any
//! single OS's chrome.
//!
//! Settings use the same configuration as the platform input service.

use lynx_dioxus::prelude::*;

use crate::config::{
    HOTKEY_PRESETS, TriggerMode, UserSettings, copy_to_clipboard, display_hotkey, load_settings,
    save_settings,
};
use crate::state::APP_STATE;
use crate::theme::{
    ACCENT_PRIMARY, CANVAS_BG, CONTROL_ACTIVE_BG, CONTROL_ACTIVE_BORDER, CONTROL_WELL_BG,
    FONT_FAMILY, GROUP_BG, GROUP_BORDER, HAIRLINE, KEYCAP_BG, KEYCAP_BORDER, SEMANTIC_ERROR,
    SWITCH_KNOB, SWITCH_KNOB_SHADOW, SWITCH_OFF_BG, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_TERTIARY,
};

#[component]
pub fn SettingsWindow() -> Element {
    let mut settings = use_signal(load_settings);
    let mut error_msg = use_signal(String::new);
    let mut copied_id = use_signal(|| Option::<String>::None);

    let history = APP_STATE.read().history.clone();
    let cur = settings.read().clone();
    let cur_key_label = display_hotkey(&cur.trigger_key);

    let mut apply_update = move |mutate: &dyn Fn(&mut UserSettings)| {
        let mut next = settings.read().clone();
        mutate(&mut next);
        match save_settings(&next) {
            Ok(()) => {
                settings.set(next);
                if !error_msg.read().is_empty() {
                    error_msg.set(String::new());
                }
            }
            Err(err) => {
                error_msg.set(err);
            }
        }
    };

    let save_error = error_msg.read().clone();
    let rec_desc = "内置联网流式识别";

    rsx! {
        div {
            width: "100%",
            height: "100%",
            background_color: "{CANVAS_BG}",
            font_family: "{FONT_FAMILY}",
            padding_left: "20px",
            padding_right: "20px",
            padding_top: "18px",
            padding_bottom: "20px",
            display: "flex",
            flex_direction: "column",

            // Minimal Header: monochrome 3-bar audio mark + title (only show save error)
            div {
                height: "26px",
                margin_bottom: "16px",
                display: "flex",
                flex_direction: "row",
                align_items: "center",
                justify_content: "space-between",

                div {
                    display: "flex",
                    flex_direction: "row",
                    align_items: "center",

                    div {
                        display: "flex",
                        flex_direction: "row",
                        align_items: "center",
                        margin_right: "8px",
                        div {
                            width: "2px",
                            height: "6px",
                            border_radius: "1px",
                            background_color: "{TEXT_SECONDARY}",
                            margin_right: "2px",
                        }
                        div {
                            width: "2px",
                            height: "12px",
                            border_radius: "1px",
                            background_color: "{TEXT_SECONDARY}",
                            margin_right: "2px",
                        }
                        div {
                            width: "2px",
                            height: "8px",
                            border_radius: "1px",
                            background_color: "{TEXT_SECONDARY}",
                        }
                    }

                    span {
                        font_size: "15px",
                        font_weight: "bold",
                        color: "{TEXT_PRIMARY}",
                        "LynxVoice"
                    }
                }

                if !save_error.is_empty() {
                    span {
                        font_size: "11px",
                        color: "{SEMANTIC_ERROR}",
                        "{save_error}"
                    }
                }
            }

            // Section 1: Trigger
            div {
                margin_left: "4px",
                margin_bottom: "6px",
                font_size: "11px",
                font_weight: "bold",
                color: "{TEXT_SECONDARY}",
                "触发"
            }

            div {
                background_color: "{GROUP_BG}",
                border_width: "1px",
                border_style: "solid",
                border_color: "{GROUP_BORDER}",
                border_radius: "10px",
                margin_bottom: "16px",
                display: "flex",
                flex_direction: "column",

                // Row: Hotkey
                div {
                    padding_left: "14px",
                    padding_right: "14px",
                    padding_top: "12px",
                    padding_bottom: "12px",
                    display: "flex",
                    flex_direction: "column",

                    div {
                        display: "flex",
                        flex_direction: "row",
                        align_items: "center",
                        justify_content: "space-between",
                        margin_bottom: "10px",
                        span {
                            font_size: "13px",
                            color: "{TEXT_PRIMARY}",
                            "快捷键"
                        }
                        div {
                            height: "22px",
                            padding_left: "8px",
                            padding_right: "8px",
                            background_color: "{KEYCAP_BG}",
                            border_width: "1px",
                            border_style: "solid",
                            border_color: "{KEYCAP_BORDER}",
                            border_radius: "5px",
                            display: "flex",
                            align_items: "center",
                            justify_content: "center",
                            span {
                                font_size: "11px",
                                font_weight: "bold",
                                color: "{TEXT_PRIMARY}",
                                "{cur_key_label}"
                            }
                        }
                    }

                    // Unified recessed preset strip
                    div {
                        height: "28px",
                        padding_left: "2px",
                        padding_right: "2px",
                        padding_top: "2px",
                        padding_bottom: "2px",
                        background_color: "{CONTROL_WELL_BG}",
                        border_radius: "7px",
                        display: "flex",
                        flex_direction: "row",
                        align_items: "center",

                        for (idx, (key_id, key_label)) in HOTKEY_PRESETS.iter().enumerate() {
                            {
                                let selected = cur.trigger_key.eq_ignore_ascii_case(key_id);
                                let bg = if selected { CONTROL_ACTIVE_BG } else { "transparent" };
                                let bc = if selected { CONTROL_ACTIVE_BORDER } else { "transparent" };
                                let fg = if selected { TEXT_PRIMARY } else { TEXT_SECONDARY };
                                let mr = if idx + 1 < HOTKEY_PRESETS.len() { "2px" } else { "0px" };
                                let kid = (*key_id).to_owned();
                                rsx! {
                                    button {
                                        key: "hk-{key_id}",
                                        flex_grow: "1",
                                        flex_shrink: "1",
                                        height: "24px",
                                        padding_left: "6px",
                                        padding_right: "6px",
                                        margin_right: "{mr}",
                                        background_color: "{bg}",
                                        border_width: "1px",
                                        border_style: "solid",
                                        border_color: "{bc}",
                                        border_radius: "5px",
                                        display: "flex",
                                        align_items: "center",
                                        justify_content: "center",
                                        onclick: move |_| {
                                            let next_key = kid.clone();
                                            apply_update(&move |s| s.trigger_key = next_key.clone());
                                        },
                                        span {
                                            font_size: "12px",
                                            font_weight: if selected { "bold" } else { "normal" },
                                            color: "{fg}",
                                            white_space: "nowrap",
                                            "{key_label}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Hairline divider
                div {
                    height: "1px",
                    margin_left: "14px",
                    margin_right: "14px",
                    background_color: "{HAIRLINE}",
                }

                // Row: Trigger mode
                div {
                    height: "44px",
                    padding_left: "14px",
                    padding_right: "14px",
                    display: "flex",
                    flex_direction: "row",
                    align_items: "center",
                    justify_content: "space-between",

                    span {
                        font_size: "13px",
                        color: "{TEXT_PRIMARY}",
                        "触发方式"
                    }

                    div {
                        height: "28px",
                        padding_left: "2px",
                        padding_right: "2px",
                        padding_top: "2px",
                        padding_bottom: "2px",
                        background_color: "{CONTROL_WELL_BG}",
                        border_radius: "7px",
                        display: "flex",
                        flex_direction: "row",
                        align_items: "center",

                        for (idx, (mode, label)) in [
                            (TriggerMode::Hold, "按住说话"),
                            (TriggerMode::Toggle, "点击切换"),
                        ].iter().copied().enumerate() {
                            {
                                let selected = cur.trigger_mode == mode;
                                let bg = if selected { CONTROL_ACTIVE_BG } else { "transparent" };
                                let bc = if selected { CONTROL_ACTIVE_BORDER } else { "transparent" };
                                let fg = if selected { TEXT_PRIMARY } else { TEXT_SECONDARY };
                                let mr = if idx == 0 { "2px" } else { "0px" };
                                rsx! {
                                    button {
                                        key: "tm-{label}",
                                        height: "24px",
                                        margin_right: "{mr}",
                                        padding_left: "10px",
                                        padding_right: "10px",
                                        background_color: "{bg}",
                                        border_width: "1px",
                                        border_style: "solid",
                                        border_color: "{bc}",
                                        border_radius: "5px",
                                        display: "flex",
                                        align_items: "center",
                                        justify_content: "center",
                                        onclick: move |_| apply_update(&move |s| s.trigger_mode = mode),
                                        span {
                                            font_size: "12px",
                                            font_weight: if selected { "bold" } else { "normal" },
                                            color: "{fg}",
                                            "{label}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Section 2: Recognition
            div {
                margin_left: "4px",
                margin_bottom: "6px",
                font_size: "11px",
                font_weight: "bold",
                color: "{TEXT_SECONDARY}",
                "识别"
            }

            div {
                background_color: "{GROUP_BG}",
                border_width: "1px",
                border_style: "solid",
                border_color: "{GROUP_BORDER}",
                border_radius: "10px",
                margin_bottom: "16px",
                display: "flex",
                flex_direction: "column",

                // Row: Recognition mode
                div {
                    min_height: "54px",
                    padding_left: "14px",
                    padding_right: "14px",
                    padding_top: "10px",
                    padding_bottom: "10px",
                    display: "flex",
                    flex_direction: "row",
                    align_items: "center",
                    justify_content: "space-between",

                    div {
                        display: "flex",
                        flex_direction: "column",
                        flex: "1",
                        margin_right: "12px",
                        span {
                            font_size: "13px",
                            color: "{TEXT_PRIMARY}",
                            margin_bottom: "2px",
                            "识别引擎"
                        }
                        span {
                            font_size: "11px",
                            color: "{TEXT_SECONDARY}",
                            "{rec_desc}"
                        }
                    }

                    div {
                        height: "24px",
                        padding_left: "10px",
                        padding_right: "10px",
                        background_color: "{CONTROL_WELL_BG}",
                        border_radius: "6px",
                        display: "flex",
                        align_items: "center",
                        justify_content: "center",
                        flex_shrink: "0",
                        span {
                            font_size: "12px",
                            color: "{TEXT_SECONDARY}",
                            "豆包"
                        }
                    }
                }

                // Row: Inline preedit toggle switch (Linux/Windows input methods only)
                if cfg!(not(target_os = "macos")) {
                    div {
                        height: "1px",
                        margin_left: "14px",
                        margin_right: "14px",
                        background_color: "{HAIRLINE}",
                    }
                    div {
                        height: "44px",
                        padding_left: "14px",
                        padding_right: "14px",
                        display: "flex",
                        flex_direction: "row",
                        align_items: "center",
                        justify_content: "space-between",

                        span {
                            font_size: "13px",
                            color: "{TEXT_PRIMARY}",
                            "边说边显示文字"
                        }

                        button {
                            width: "38px",
                            height: "22px",
                            border_radius: "11px",
                            padding_left: "2px",
                            padding_right: "2px",
                            padding_top: "2px",
                            padding_bottom: "2px",
                            background_color: if cur.show_live_text { ACCENT_PRIMARY } else { SWITCH_OFF_BG },
                            display: "flex",
                            flex_direction: "row",
                            align_items: "center",
                            justify_content: if cur.show_live_text { "flex-end" } else { "flex-start" },
                            onclick: move |_| {
                                let next_val = !cur.show_live_text;
                                apply_update(&move |s| s.show_live_text = next_val);
                            },

                            div {
                                width: "18px",
                                height: "18px",
                                border_radius: "9px",
                                background_color: "{SWITCH_KNOB}",
                                box_shadow: "{SWITCH_KNOB_SHADOW}",
                            }
                        }
                    }
                }

                // Hairline divider
                div {
                    height: "1px",
                    margin_left: "14px",
                    margin_right: "14px",
                    background_color: "{HAIRLINE}",
                }

                // Row: Floating pill live text toggle switch
                div {
                    height: "44px",
                    padding_left: "14px",
                    padding_right: "14px",
                    display: "flex",
                    flex_direction: "row",
                    align_items: "center",
                    justify_content: "space-between",

                    span {
                        font_size: "13px",
                        color: "{TEXT_PRIMARY}",
                        "悬浮窗显示实时文字"
                    }

                    button {
                        width: "38px",
                        height: "22px",
                        border_radius: "11px",
                        padding_left: "2px",
                        padding_right: "2px",
                        padding_top: "2px",
                        padding_bottom: "2px",
                        background_color: if cur.show_pill_text { ACCENT_PRIMARY } else { SWITCH_OFF_BG },
                        display: "flex",
                        flex_direction: "row",
                        align_items: "center",
                        justify_content: if cur.show_pill_text { "flex-end" } else { "flex-start" },
                        onclick: move |_| {
                            let next_val = !cur.show_pill_text;
                            apply_update(&move |s| s.show_pill_text = next_val);
                        },

                        div {
                            width: "18px",
                            height: "18px",
                            border_radius: "9px",
                            background_color: "{SWITCH_KNOB}",
                            box_shadow: "{SWITCH_KNOB_SHADOW}",
                        }
                    }
                }
            }

            // Section 3: Recent transcriptions (hairline-separated flat list)
            div {
                display: "flex",
                flex_direction: "row",
                align_items: "center",
                justify_content: "space-between",
                margin_left: "4px",
                margin_right: "4px",
                margin_bottom: "6px",
                span {
                    font_size: "11px",
                    font_weight: "bold",
                    color: "{TEXT_SECONDARY}",
                    "最近转写"
                }
                if !history.is_empty() {
                    span {
                        font_size: "11px",
                        color: "{TEXT_TERTIARY}",
                        "点击复制"
                    }
                }
            }

            div {
                flex: "1",
                min_height: "120px",
                background_color: "{GROUP_BG}",
                border_width: "1px",
                border_style: "solid",
                border_color: "{GROUP_BORDER}",
                border_radius: "10px",
                display: "flex",
                flex_direction: "column",
                overflow: "hidden",

                if history.is_empty() {
                    div {
                        flex: "1",
                        display: "flex",
                        align_items: "center",
                        justify_content: "center",
                        span {
                            font_size: "12px",
                            color: "{TEXT_TERTIARY}",
                            "暂无转写记录"
                        }
                    }
                } else {
                    div {
                        flex: "1",
                        overflow_y: "scroll",
                        display: "flex",
                        flex_direction: "column",

                        for (idx, item) in history.iter().enumerate() {
                            {
                                let id_for_click = item.id.clone();
                                let text_for_click = item.text.clone();
                                let is_copied = copied_id.read().as_deref() == Some(item.id.as_str());
                                let show_sep = idx + 1 < history.len();
                                rsx! {
                                    div {
                                        key: "{item.id}",
                                        display: "flex",
                                        flex_direction: "column",
                                        button {
                                            padding_left: "14px",
                                            padding_right: "14px",
                                            padding_top: "10px",
                                            padding_bottom: "10px",
                                            background_color: "transparent",
                                            display: "flex",
                                            flex_direction: "row",
                                            align_items: "center",
                                            justify_content: "space-between",
                                            onclick: move |_| {
                                                if let Ok(()) = copy_to_clipboard(&text_for_click) {
                                                    copied_id.set(Some(id_for_click.clone()));
                                                }
                                            },
                                            span {
                                                flex: "1",
                                                font_size: "12px",
                                                line_height: "18px",
                                                color: "{TEXT_PRIMARY}",
                                                text_align: "left",
                                                "{item.text}"
                                            }
                                            if is_copied {
                                                span {
                                                    font_size: "11px",
                                                    color: "{ACCENT_PRIMARY}",
                                                    margin_left: "10px",
                                                    flex_shrink: "0",
                                                    "已复制"
                                                }
                                            }
                                        }
                                        if show_sep {
                                            div {
                                                height: "1px",
                                                margin_left: "14px",
                                                margin_right: "14px",
                                                background_color: "{HAIRLINE}",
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
}
