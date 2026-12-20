//! Visual design tokens for LynxVoice.
//!
//! Linux Skia in LynxEngine disables Fontconfig and scans `/usr/share/fonts/`
//! directly, so every text-bearing container explicitly sets [`FONT_FAMILY`]
//! to `Noto Sans CJK SC` (verified installed in `/usr/share/fonts/noto-cjk/`).

pub const FONT_FAMILY: &str = "Noto Sans CJK SC";

/// Deep obsidian backdrop standing in for compositor-transparent surface on
/// current `lynx-host` Linux `softbuffer` (which masks alpha to `0x00RRGGBB`).
pub const BACKDROP_HEX: &str = "#090C11";
pub const BACKDROP_ARGB: u32 = 0xFF09_0C11;

/// Surface elevation tokens (dark slate glass-feel palette).
pub const SURFACE_CARD: &str = "#111620";
pub const SURFACE_ELEVATED: &str = "#171D2A";
pub const SURFACE_SUBTLE: &str = "#0D1119";

/// Hairline borders.
pub const BORDER_SUBTLE: &str = "#212938";
pub const BORDER_STRONG: &str = "#2E394E";

/// Typography colors.
pub const TEXT_PRIMARY: &str = "#F1F5F9";
pub const TEXT_SECONDARY: &str = "#CBD5E1";
pub const TEXT_MUTED: &str = "#8B97AB";
pub const TEXT_DIM: &str = "#5C687D";

/// Semantic state accents.
pub const ACCENT_SLATE: &str = "#64748B";
pub const ACCENT_EMERALD: &str = "#10B981";
pub const ACCENT_EMERALD_SOFT: &str = "#6EE7B7";
pub const ACCENT_EMERALD_BG: &str = "#0C2922";
pub const ACCENT_CYAN: &str = "#22D3EE";
pub const ACCENT_CYAN_SOFT: &str = "#67E8F9";
pub const ACCENT_CYAN_BG: &str = "#0B2530";
pub const ACCENT_AMBER: &str = "#F59E0B";
pub const ACCENT_AMBER_SOFT: &str = "#FCD34D";
pub const ACCENT_AMBER_BG: &str = "#2D210B";
pub const ACCENT_CRIMSON: &str = "#F43F5E";
pub const ACCENT_CRIMSON_SOFT: &str = "#FDA4AF";
pub const ACCENT_CRIMSON_BG: &str = "#2E121B";
pub const ACCENT_BLUE: &str = "#3B82F6";
pub const ACCENT_BLUE_SOFT: &str = "#93C5FD";
pub const ACCENT_BLUE_BG: &str = "#10213A";

/// Chart series colors for latency breakdown bars.
pub const BAR_COLD_START: &str = "#6366F1";
pub const BAR_TTFP: &str = "#22D3EE";
pub const BAR_JITTER: &str = "#F59E0B";
pub const BAR_TAIL: &str = "#10B981";

/// Pill elevation shadow tuned for dark backdrop.
pub const PILL_SHADOW: &str = "0 12px 28px rgba(0,0,0,0.52)";

/// Calm Neon stadium pill palette.
pub const PILL_SURFACE_TOP: &str = "#171B24";
pub const PILL_SURFACE_BOT: &str = "#10131A";
pub const PILL_BORDER_IDLE: &str = "#242C3A";
pub const PILL_BORDER_LISTENING: &str = "#263B36";
pub const PILL_BORDER_RECOGNIZING: &str = "#3F3626";
pub const PILL_BORDER_DONE: &str = "#1F5A47";
pub const PILL_BORDER_ERROR: &str = "#5E2331";
pub const PILL_TIMER_FG: &str = "#7E8B9F";
pub const PILL_LABEL_CALM: &str = "#CBD5E1";
pub const PILL_WAVE_QUIET: &str = "#34D399";
pub const PILL_WAVE_ACTIVE: &str = "#10B981";
pub const PILL_WAVE_PEAK: &str = "#2DD4BF";
pub const PILL_DONE_BG: &str = "#0D2D23";
pub const PILL_DONE_CHECK: &str = "#6EE7B7";
pub const PILL_DONE_FG: &str = "#A7F3D0";
pub const PILL_ERROR_BG: &str = "#2E121B";
pub const PILL_ERROR_FG: &str = "#FDA4AF";
pub const PILL_ERROR_RING: &str = "#F43F5E";
