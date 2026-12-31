//! Tora Midnight (`src/styles/index.css`) as GPUI colors, and the kit's theme pointed at them.

use gpui::{rgb, rgba, App, Hsla, Rgba};
use gpui_component::{Theme, ThemeMode};

pub fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// `rgb(var(--x) / alpha)`
pub fn ca(hex: u32, alpha: f32) -> Hsla {
    let mut color: Rgba = rgb(hex);
    color.a = alpha;
    color.into()
}

pub const BG_PRIMARY: u32 = 0x0c0e14; // 12 14 20
pub const BG_SECONDARY: u32 = 0x12151e; // 18 21 30
pub const BG_TERTIARY: u32 = 0x1a1e2b; // 26 30 43
pub const BG_ELEVATED: u32 = 0x212636; // 33 38 54
pub const TEXT_PRIMARY: u32 = 0xf3f4f6;
pub const TEXT_SECONDARY: u32 = 0x9ca3af;
pub const TEXT_MUTED: u32 = 0x6b7280;
pub const BORDER_SUBTLE: u32 = 0x272d40; // 39 45 64
pub const ACCENT: u32 = 0xf59e0b; // 245 158 11
pub const ACCENT_HOVER: u32 = 0xd97706;

// Tailwind colors the web uses for statuses and chips
pub const SKY_500: u32 = 0x0ea5e9;
pub const EMERALD_400: u32 = 0x34d399;
pub const EMERALD_500: u32 = 0x10b981;
pub const AMBER_400: u32 = 0xfbbf24;
pub const AMBER_500: u32 = 0xf59e0b;
pub const ROSE_500: u32 = 0xf43f5e;
pub const VIOLET_500: u32 = 0x8b5cf6;

/// Solid badge color of a list status (`STATUS_INFO[...].badge` in `src/lib/status.ts`).
pub fn status_badge(status: &str) -> (Hsla, Hsla) {
    let white = c(0xffffff);
    match status {
        "CURRENT" => (c(ACCENT), white),
        "PLANNING" => (c(SKY_500), white),
        "COMPLETED" => (c(EMERALD_500), white),
        "PAUSED" => (c(AMBER_500), c(0x000000)),
        "DROPPED" => (c(ROSE_500), white),
        "REPEATING" => (c(VIOLET_500), white),
        _ => (c(BG_ELEVATED), c(TEXT_SECONDARY)),
    }
}

pub fn status_label(status: &str) -> &'static str {
    match status {
        "CURRENT" => "Watching",
        "PLANNING" => "Plan to Watch",
        "COMPLETED" => "Completed",
        "PAUSED" => "Paused",
        "DROPPED" => "Dropped",
        "REPEATING" => "Rewatching",
        _ => "Not in list",
    }
}

/// Dark mode, then the kit's palette replaced by Tora's (in a second update, as `Theme::update` asks).
pub fn install(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |t| {
        let colors = &mut t.colors;
        colors.background = c(BG_PRIMARY);
        colors.foreground = c(TEXT_PRIMARY);
        colors.border = c(BORDER_SUBTLE);
        colors.input = c(BORDER_SUBTLE);
        colors.ring = ca(ACCENT, 0.6);
        colors.caret = c(ACCENT);
        colors.selection = ca(ACCENT, 0.3);
        colors.muted = c(BG_TERTIARY);
        colors.muted_foreground = c(TEXT_MUTED);
        colors.accent = c(BG_TERTIARY);
        colors.accent_foreground = c(TEXT_PRIMARY);
        colors.primary = c(ACCENT);
        colors.primary_hover = c(ACCENT_HOVER);
        colors.primary_active = c(ACCENT_HOVER);
        colors.primary_foreground = c(0xffffff);
        colors.secondary = c(BG_TERTIARY);
        colors.secondary_hover = c(BG_ELEVATED);
        colors.secondary_active = c(BG_ELEVATED);
        colors.secondary_foreground = c(TEXT_SECONDARY);
        colors.popover = c(BG_SECONDARY);
        colors.popover_foreground = c(TEXT_PRIMARY);
        colors.tab_bar = c(BG_SECONDARY);
        colors.tab_bar_segmented = c(BG_SECONDARY);
        colors.tab = rgba(0x00000000).into();
        colors.tab_active = c(BG_ELEVATED);
        colors.tab_foreground = c(TEXT_SECONDARY);
        colors.tab_active_foreground = c(TEXT_PRIMARY);
        colors.scrollbar = rgba(0x00000000).into();
        colors.scrollbar_thumb = ca(TEXT_MUTED, 0.45);
        colors.scrollbar_thumb_hover = ca(TEXT_SECONDARY, 0.6);
        colors.overlay = ca(0x000000, 0.55);
        colors.progress_bar = c(ACCENT);
        t.radius = gpui::px(8.);
        t.radius_lg = gpui::px(12.);
        t.font_size = gpui::px(14.);
    });
}
