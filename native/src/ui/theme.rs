//! The six themes (`src/styles/index.css`) and the kit's theme pointed at the chosen one.
//!
//! Colors are named like the web's variables and looked up when they are drawn: `c(BG_PRIMARY)`,
//! `ca(ACCENT, 0.2)`. Everything is drawn on the main thread, so the palette in use is a thread local;
//! [`apply`] changes it and redraws every window.

use std::cell::Cell;

use gpui::{rgb, App, Hsla, Rgba, WindowAppearance};
use gpui_component::{Theme, ThemeMode};
use crate::ui::scale::px;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Var {
    BgPrimary,
    BgSecondary,
    BgTertiary,
    BgElevated,
    TextPrimary,
    TextSecondary,
    TextMuted,
    BorderSubtle,
    Accent,
    AccentHover,
    /// Text on the accent
    OnAccent,
    /// Episodes on disk in the progress bar
    Strip,
}

pub const BG_PRIMARY: Var = Var::BgPrimary;
pub const BG_SECONDARY: Var = Var::BgSecondary;
pub const BG_TERTIARY: Var = Var::BgTertiary;
pub const BG_ELEVATED: Var = Var::BgElevated;
pub const TEXT_PRIMARY: Var = Var::TextPrimary;
pub const TEXT_SECONDARY: Var = Var::TextSecondary;
pub const TEXT_MUTED: Var = Var::TextMuted;
pub const BORDER_SUBTLE: Var = Var::BorderSubtle;
pub const ACCENT: Var = Var::Accent;
pub const ACCENT_HOVER: Var = Var::AccentHover;
pub const ON_ACCENT: Var = Var::OnAccent;
pub const STRIP: Var = Var::Strip;

// Tailwind colors the web uses for statuses and chips
pub const SKY_400: u32 = 0x38bdf8;
pub const SKY_500: u32 = 0x0ea5e9;
pub const EMERALD_400: u32 = 0x34d399;
pub const EMERALD_500: u32 = 0x10b981;
pub const AMBER_400: u32 = 0xfbbf24;
pub const AMBER_500: u32 = 0xf59e0b;
pub const ROSE_400: u32 = 0xfb7185;
pub const ROSE_500: u32 = 0xf43f5e;
pub const VIOLET_400: u32 = 0xa78bfa;
pub const VIOLET_500: u32 = 0x8b5cf6;
pub const RED_400: u32 = 0xf87171;
pub const RED_500: u32 = 0xef4444;

/// A color to draw with: a fixed one, or one of the theme's.
pub trait Paint {
    fn hex(self) -> u32;
}

impl Paint for u32 {
    fn hex(self) -> u32 {
        self
    }
}

impl Paint for Var {
    fn hex(self) -> u32 {
        let p = PALETTE.with(Cell::get);
        match self {
            Self::BgPrimary => p.bg[0],
            Self::BgSecondary => p.bg[1],
            Self::BgTertiary => p.bg[2],
            Self::BgElevated => p.bg[3],
            Self::TextPrimary => p.text[0],
            Self::TextSecondary => p.text[1],
            Self::TextMuted => p.text[2],
            Self::BorderSubtle => p.border,
            Self::Accent => p.accent,
            Self::AccentHover => p.accent_hover,
            Self::OnAccent => p.on_accent,
            Self::Strip => p.strip,
        }
    }
}

pub fn c(color: impl Paint) -> Hsla {
    rgb(color.hex()).into()
}

/// `rgb(var(--x) / alpha)`
pub fn ca(color: impl Paint, alpha: f32) -> Hsla {
    let mut color: Rgba = rgb(color.hex());
    color.a = alpha;
    color.into()
}

pub fn is_dark() -> bool {
    PALETTE.with(Cell::get).dark
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Palette {
    dark: bool,
    bg: [u32; 4],
    text: [u32; 3],
    border: u32,
    accent: u32,
    accent_hover: u32,
    on_accent: u32,
    strip: u32,
}

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: bool,
    pub bg: [u32; 4],
    pub text: [u32; 3],
    pub border: u32,
    pub accent: u32,
}

pub const PRESETS: [Preset; 6] = [
    Preset {
        id: "tora-midnight",
        name: "Tora Midnight",
        dark: true,
        bg: [0x0c0e14, 0x12151e, 0x1a1e2b, 0x212636],
        text: [0xf3f4f6, 0x9ca3af, 0x6b7280],
        border: 0x272d40,
        accent: 0xf59e0b,
    },
    Preset {
        id: "taiga-classic",
        name: "Taiga Classic",
        dark: false,
        bg: [0xf8fafc, 0xffffff, 0xf1f5f9, 0xe2e8f0],
        text: [0x0f172a, 0x475569, 0x64748b],
        border: 0xcbd5e1,
        accent: 0x2563eb,
    },
    Preset {
        id: "catppuccin-mocha",
        name: "Catppuccin Mocha",
        dark: true,
        bg: [0x181825, 0x1e1e2e, 0x313244, 0x45475a],
        text: [0xcdd6f4, 0xa6adc8, 0x7f849c],
        border: 0x45475a,
        accent: 0xcba6f7,
    },
    Preset {
        id: "tokyo-night",
        name: "Tokyo Night",
        dark: true,
        bg: [0x16161e, 0x1a1b26, 0x24283b, 0x2f354d],
        text: [0xc0caf5, 0x9aa5ce, 0x565f89],
        border: 0x2f354d,
        accent: 0x7aa2f7,
    },
    Preset {
        id: "cyber-sakura",
        name: "Cyber Sakura (OLED)",
        dark: true,
        bg: [0x08070c, 0x0f0c16, 0x1a1426, 0x261d38],
        text: [0xfdf2f8, 0xd8b4e2, 0x9470a4],
        border: 0x36264e,
        accent: 0xec4899,
    },
    Preset {
        id: "nordic-frost",
        name: "Nordic Frost",
        dark: true,
        bg: [0x242933, 0x2e3440, 0x3b4252, 0x434c5e],
        text: [0xeceff4, 0xd8dee9, 0x8f9bb3],
        border: 0x4c566a,
        accent: 0x88c0d0,
    },
];

pub const ACCENTS: [(&str, u32); 7] = [
    ("Tiger Amber", 0xf59e0b),
    ("Taiga Blue", 0x3b82f6),
    ("Sakura Pink", 0xec4899),
    ("Emerald Jade", 0x10b981),
    ("Violet Pulse", 0x8b5cf6),
    ("Crimson Flame", 0xef4444),
    ("Arctic Cyan", 0x06b6d4),
];

/// The preset called `id`, else Tora Midnight.
pub fn preset(id: &str) -> &'static Preset {
    PRESETS.iter().find(|p| p.id == id).unwrap_or(&PRESETS[0])
}

/// `#f59e0b`
pub fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.trim().trim_start_matches('#');
    (digits.len() == 6).then(|| u32::from_str_radix(digits, 16).ok()).flatten()
}

pub fn hex_text(color: u32) -> String {
    format!("#{color:06x}")
}

impl Palette {
    fn of(preset: &Preset, accent: u32) -> Self {
        let [r, g, b] = channels(accent);
        let darker = |v: f32| (v * 255. * 0.86).round() as u32;
        // White as in the web, unless the accent is so light that it can't be read (pastel themes)
        let on_accent = if contrast(accent, 0xffffff) < 1.9 { 0x111118 } else { 0xffffff };
        Self {
            dark: preset.dark,
            bg: preset.bg,
            text: preset.text,
            border: preset.border,
            accent,
            accent_hover: (darker(r) << 16) | (darker(g) << 8) | darker(b),
            on_accent,
            strip: strip_color(accent, preset.bg[2]),
        }
    }
}

thread_local! {
    static PALETTE: Cell<Palette> = Cell::new(Palette::of(&PRESETS[0], PRESETS[0].accent));
}

fn channels(color: u32) -> [f32; 3] {
    [16, 8, 0].map(|shift| ((color >> shift) & 0xff) as f32 / 255.)
}

/// WCAG relative luminance
fn luminance(color: u32) -> f32 {
    let [r, g, b] = channels(color).map(|s| if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The on-disk strip of progress bars: emerald on every theme. Only a green or teal accent too close to it
/// (the strip runs over the watched part) moves it to the lightness that contrasts best with both the
/// watched part and the empty track.
fn strip_color(accent: u32, track: u32) -> u32 {
    let base = if luminance(track) < 0.2 { EMERALD_400 } else { 0x059669 };
    let hsl: Hsla = rgb(accent).into();
    let greenish = hsl.s > 0.2 && (90. ..=200.).contains(&(hsl.h * 360.));
    if !greenish || contrast(base, accent) >= 1.5 {
        return base;
    }
    // Between those the hue still reads (no near-white, no near-black)
    let at = |step: u32| u32::from(Rgba::from(gpui::hsla(145. / 360., 0.75, 0.3 + step as f32 * 0.025, 1.))) >> 8;
    let score = |color: u32| contrast(color, accent).min(contrast(color, track));
    (0..=20).map(at).max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap_or(base)
}

/// Solid badge color of a list status, and the text on it.
pub fn status_badge(status: &str) -> (Hsla, Hsla) {
    let white = c(0xffffff);
    match status {
        "CURRENT" => (c(ACCENT), c(ON_ACCENT)),
        "PLANNING" => (c(SKY_500), white),
        "COMPLETED" => (c(EMERALD_500), white),
        "PAUSED" => (c(AMBER_500), c(0x000000)),
        "DROPPED" => (c(ROSE_500), white),
        "REPEATING" => (c(VIOLET_500), white),
        _ => (c(BG_ELEVATED), c(TEXT_SECONDARY)),
    }
}

/// The color of a list status on its own: icons, text.
pub fn status_color(status: &str) -> Hsla {
    match status {
        "CURRENT" => c(ACCENT),
        "PLANNING" => c(SKY_400),
        "COMPLETED" => c(EMERALD_400),
        "PAUSED" => c(AMBER_400),
        "DROPPED" => c(ROSE_400),
        "REPEATING" => c(VIOLET_400),
        _ => c(TEXT_SECONDARY),
    }
}

/// How to follow the system's light / dark setting, when that is on.
#[derive(Clone, Copy)]
pub struct System {
    pub appearance: WindowAppearance,
    /// The theme used while the system is light
    pub light: &'static str,
}

/// The theme to show: the chosen one, or the light one while the system is light.
pub fn effective(theme: &str, system: Option<System>) -> &'static Preset {
    match system {
        Some(System { appearance: WindowAppearance::Light | WindowAppearance::VibrantLight, light }) => preset(light),
        _ => preset(theme),
    }
}

/// Uses `preset` with `accent` everywhere and redraws.
pub fn apply(preset: &Preset, accent: u32, cx: &mut App) {
    let palette = Palette::of(preset, accent);
    PALETTE.with(|p| p.set(palette));
    Theme::change(if preset.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    Theme::update(cx, |t| {
        let none = ca(0x000000, 0.);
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
        for primary in [&mut colors.primary, &mut colors.button_primary] {
            *primary = c(ACCENT);
        }
        for hover in [
            &mut colors.primary_hover,
            &mut colors.primary_active,
            &mut colors.button_primary_hover,
            &mut colors.button_primary_active,
        ] {
            *hover = c(ACCENT_HOVER);
        }
        colors.primary_foreground = c(ON_ACCENT);
        colors.button_primary_foreground = c(ON_ACCENT);
        for secondary in [&mut colors.secondary, &mut colors.button_secondary, &mut colors.button] {
            *secondary = c(BG_TERTIARY);
        }
        for hover in [
            &mut colors.secondary_hover,
            &mut colors.secondary_active,
            &mut colors.button_secondary_hover,
            &mut colors.button_secondary_active,
            &mut colors.button_hover,
            &mut colors.button_active,
        ] {
            *hover = c(BG_ELEVATED);
        }
        for text in
            [&mut colors.secondary_foreground, &mut colors.button_secondary_foreground, &mut colors.button_foreground]
        {
            *text = c(TEXT_PRIMARY);
        }
        colors.popover = c(BG_SECONDARY);
        colors.popover_foreground = c(TEXT_PRIMARY);
        colors.list = c(BG_SECONDARY);
        colors.list_active = ca(ACCENT, 0.14);
        colors.list_active_border = ca(ACCENT, 0.5);
        colors.list_hover = c(BG_TERTIARY);
        colors.link = c(ACCENT);
        colors.link_hover = c(ACCENT_HOVER);
        colors.link_active = c(ACCENT_HOVER);
        colors.tab_bar = c(BG_SECONDARY);
        colors.tab_bar_segmented = c(BG_SECONDARY);
        colors.tab = none;
        colors.tab_active = c(BG_ELEVATED);
        colors.tab_foreground = c(TEXT_SECONDARY);
        colors.tab_active_foreground = c(TEXT_PRIMARY);
        colors.title_bar = c(BG_SECONDARY);
        colors.title_bar_border = c(BORDER_SUBTLE);
        colors.group_box = c(BG_SECONDARY);
        colors.switch = c(BG_ELEVATED);
        colors.slider_bar = c(ACCENT);
        colors.scrollbar = none;
        colors.scrollbar_thumb = ca(TEXT_MUTED, 0.45);
        colors.scrollbar_thumb_hover = ca(TEXT_SECONDARY, 0.6);
        colors.overlay = ca(0x000000, 0.55);
        colors.progress_bar = c(ACCENT);
        colors.success = c(EMERALD_500);
        colors.info = c(SKY_500);
        colors.warning = c(AMBER_500);
        colors.danger = c(ROSE_500);
        t.radius = px(8.);
        t.radius_lg = px(12.);
        t.font_size = px(15.);
        t.notification.placement = gpui::Anchor::BottomRight;
        t.notification.width = px(320.);
    });
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_green_accent_moves_the_strip() {
        let track = PRESETS[0].bg[2];
        assert_eq!(strip_color(0xf59e0b, track), EMERALD_400);
        let moved = strip_color(EMERALD_500, track);
        assert_ne!(moved, EMERALD_400);
        assert!(contrast(moved, EMERALD_500) > contrast(EMERALD_400, EMERALD_500));
        assert_eq!(strip_color(0x2563eb, PRESETS[1].bg[2]), 0x059669);
    }

    #[test]
    fn hex_colors() {
        assert_eq!(parse_hex("#F59E0B"), Some(0xf59e0b));
        assert_eq!((parse_hex("f59"), parse_hex("#zzzzzz")), (None, None));
        assert_eq!(hex_text(0x06b6d4), "#06b6d4");
    }

    #[test]
    fn text_on_the_accent_can_be_read() {
        assert_eq!(Palette::of(&PRESETS[0], 0xf59e0b).on_accent, 0xffffff);
        assert_eq!(Palette::of(&PRESETS[0], 0xfde68a).on_accent, 0x111118);
    }

    #[test]
    fn the_system_picks_the_light_theme() {
        let at = |appearance| Some(System { appearance, light: "taiga-classic" });
        assert_eq!(effective("tokyo-night", at(WindowAppearance::Dark)).id, "tokyo-night");
        assert_eq!(effective("tokyo-night", at(WindowAppearance::Light)).id, "taiga-classic");
        assert_eq!(effective("tokyo-night", None).id, "tokyo-night");
        assert_eq!(effective("gone", None).id, "tora-midnight");
    }
}
