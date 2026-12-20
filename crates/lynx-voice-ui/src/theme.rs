//! Visual design tokens for LynxVoice v2 (neutral dark charcoal, restrained minimalism).
//!
//! Linux Skia in LynxEngine disables Fontconfig and scans `/usr/share/fonts/`
//! directly, so every text-bearing container explicitly sets [`FONT_FAMILY`]
//! to `Noto Sans CJK SC` (verified installed in `/usr/share/fonts/noto-cjk/`).

pub const FONT_FAMILY: &str = "Noto Sans CJK SC";

/// Neutral dark charcoal canvas (zero blue/cyan gamer-navy tint).
pub const CANVAS_BG: &str = "#1C1C1E";
pub const CANVAS_ARGB: u32 = 0xFF1C_1C1E;

/// Grouped inset surfaces & hairline borders.
pub const GROUP_BG: &str = "#262629";
pub const GROUP_BORDER: &str = "rgba(255,255,255,0.07)";
pub const HAIRLINE: &str = "rgba(255,255,255,0.08)";

/// Recessed control wells, active fills, and keycap badge tokens.
pub const CONTROL_WELL_BG: &str = "#1A1A1C";
pub const CONTROL_ACTIVE_BG: &str = "#3A3A3D";
pub const CONTROL_ACTIVE_BORDER: &str = "rgba(255,255,255,0.12)";
pub const KEYCAP_BG: &str = "#323236";
pub const KEYCAP_BORDER: &str = "rgba(255,255,255,0.14)";

/// Typography hierarchy.
pub const TEXT_PRIMARY: &str = "#F5F5F7";
pub const TEXT_SECONDARY: &str = "#98989D";
pub const TEXT_TERTIARY: &str = "#636366";

/// Single restrained interactive accent & switch tokens.
pub const ACCENT_PRIMARY: &str = "#0A84FF";
pub const SWITCH_OFF_BG: &str = "#39393D";
pub const SWITCH_KNOB: &str = "#FFFFFF";
pub const SWITCH_KNOB_SHADOW: &str = "0 1px 3px rgba(0,0,0,0.35)";

/// Semantic error & recording tokens.
pub const SEMANTIC_ERROR: &str = "#FF6961";
pub const SEMANTIC_ERROR_BG: &str = "rgba(255,69,58,0.15)";
pub const SEMANTIC_ERROR_BORDER: &str = "rgba(255,69,58,0.36)";

/// Graphite floating Live Pill palette.
pub const PILL_SURFACE_TOP: &str = "#222225";
pub const PILL_SURFACE_BOT: &str = "#161619";
pub const PILL_BORDER_NEUTRAL: &str = "rgba(255,255,255,0.12)";
pub const PILL_SHADOW: &str = "0 10px 28px rgba(0,0,0,0.48)";
pub const PILL_WAVE_QUIET: &str = "rgba(255,255,255,0.28)";
pub const PILL_WAVE_SIDE: &str = "rgba(255,255,255,0.68)";
pub const PILL_WAVE_PEAK: &str = "#F5F5F7";
pub const PILL_TIMER_FG: &str = "#8E8E93";
