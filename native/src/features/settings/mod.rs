//! Settings: a sheet over the window with its sections, and one search over all of them.

mod about;
mod appearance;
mod diagnostics;
mod fields;
mod files;
mod library;
mod memory;
mod playback;
mod shortcuts;
mod system;
mod torrents;
mod tracker;

use std::collections::HashMap;

use gpui::{
    div, prelude::*, AnyElement, App, BoxShadow, Context, Div, Entity, FocusHandle, FontWeight,
    ScrollHandle, SharedString, Stateful, Subscription, Window,
};
use gpui_component::color_picker::{ColorPickerEvent, ColorPickerState};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::slider::SliderState;
use gpui_component::tooltip::Tooltip;

use crate::model::fuzzy::{Query, Record};
use crate::store::{self, nav, session, Store};
use crate::ui::covers::{self, CoverCache};
use crate::ui::glide::Glide;
use crate::ui::scale::{dp, px};
use crate::ui::theme::*;
use crate::ui::widgets::icon;

pub use appearance::use_theme;

/// Index of the Tracker section
pub const TRACKER: usize = Section::Tracker as usize;
/// Index of the Library section
pub const LIBRARY: usize = Section::Library as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Tracker,
    Library,
    Playback,
    Torrents,
    System,
    Shortcuts,
    Diagnostics,
    About,
}

impl Section {
    pub const ALL: [Self; 9] = [
        Self::Appearance,
        Self::Tracker,
        Self::Library,
        Self::Playback,
        Self::Torrents,
        Self::System,
        Self::Shortcuts,
        Self::Diagnostics,
        Self::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Tracker => "Tracker",
            Self::Library => "Library",
            Self::Playback => "Playback",
            Self::Torrents => "Torrents",
            Self::System => "System",
            Self::Shortcuts => "Shortcuts",
            Self::Diagnostics => "Diagnostics",
            Self::About => "About",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Appearance => "palette",
            Self::Tracker => "user",
            Self::Library => "hard-drive",
            Self::Playback => "circle-play",
            Self::Torrents => "magnet",
            Self::System => "monitor",
            Self::Shortcuts => "keyboard",
            Self::Diagnostics => "flask-conical",
            Self::About => "info",
        }
    }
}

/// An option the search and the palette find by its name and these words.
pub struct Opt {
    pub section: Section,
    pub label: &'static str,
    pub words: &'static [&'static str],
}

const fn opt(section: Section, label: &'static str, words: &'static [&'static str]) -> Opt {
    Opt { section, label, words }
}

pub const OPTIONS: &[Opt] = &[
    opt(Section::Appearance, "Theme", &["color", "dark", "light", "appearance"]),
    opt(Section::Appearance, "Accent color", &["theme", "highlight"]),
    opt(Section::Appearance, "Follow system theme", &["automatic", "dark mode", "light mode", "night"]),
    opt(Section::Appearance, "Light theme", &["automatic", "day"]),
    opt(Section::Appearance, "Zoom", &["size", "scale", "text", "font", "larger", "smaller", "ui"]),
    opt(Section::Appearance, "Title language", &["romaji", "english", "native", "japanese"]),
    opt(Section::Appearance, "Date format", &["day", "month", "year", "region"]),
    opt(Section::Appearance, "Clock", &["time", "24h", "12h", "hours"]),
    opt(Section::Appearance, "Leave openings and endings out of time left", &["duration", "op", "ed", "minutes"]),
    opt(Section::Appearance, "Reopen where I left off", &["start", "launch", "last page"]),
    opt(Section::Appearance, "Dock details", &["drawer", "side panel", "wide"]),
    opt(Section::Tracker, "Accounts", &["sign in", "sign out", "login", "logout", "anilist", "myanimelist", "mal"]),
    opt(Section::Tracker, "Add an account", &["sign in", "login", "anilist", "myanimelist", "mal"]),
    opt(Section::Tracker, "Score format", &["rating", "stars", "points"]),
    opt(Section::Tracker, "Imported history", &["activity", "import", "anilist", "episodes"]),
    opt(Section::Tracker, "Keep it updated", &["history", "activity", "import"]),
    opt(Section::Tracker, "What each tracker supports", &["features", "anilist", "myanimelist"]),
    opt(Section::Library, "Local library", &["library", "turn off", "hide", "files"]),
    opt(Section::Library, "Files", &["episodes", "unmatched", "link", "match", "table"]),
    opt(Section::Library, "Folders", &["library", "files", "episodes", "add", "remove", "drive", "offline"]),
    opt(Section::Library, "Scan network folders", &["nas", "share", "rclone", "interval", "mount"]),
    opt(Section::Library, "Rescan", &["scan", "refresh", "files"]),
    opt(Section::Playback, "Update mode", &["automatic", "manual", "scrobble", "progress"]),
    opt(Section::Playback, "Update after", &["delay", "countdown", "seconds", "scrobble"]),
    opt(Section::Playback, "Wait for the player to close", &["scrobble", "end", "delay"]),
    opt(Section::Playback, "Only count while the player is in front", &["focus", "foreground", "countdown"]),
    opt(Section::Playback, "Detect media players", &["detection", "recognition", "mpv", "vlc", "scrobble"]),
    opt(Section::Playback, "Only files in my library", &["detection", "streams", "browser"]),
    opt(Section::Playback, "Open Now Playing for known episodes", &["detection", "focus", "tab"]),
    opt(Section::Playback, "Open Now Playing for unknown files", &["detection", "focus", "tab", "link"]),
    opt(Section::Playback, "Players", &["detection", "mpv", "vlc", "mpc", "potplayer", "iina"]),
    opt(Section::Playback, "Show it on Discord", &["rich presence", "status"]),
    opt(Section::Playback, "Open episodes with", &["player", "mpv", "vlc", "app", "path"]),
    opt(Section::Playback, "Notify when the next episode is on disk", &["notification", "ready", "new episode"]),
    opt(Section::Torrents, "Torrents", &["turn off", "hide", "tab"]),
    opt(Section::Torrents, "Send torrents to", &["qbittorrent", "remote", "server", "seedbox", "web ui", "app"]),
    opt(Section::Torrents, "Torrent app", &["qbittorrent", "utorrent", "deluge", "transmission", "client"]),
    opt(Section::Torrents, "Address", &["qbittorrent", "web ui", "url", "server", "qui"]),
    opt(Section::Torrents, "Sign in with", &["qbittorrent", "password", "api key", "username"]),
    opt(Section::Torrents, "Connection", &["qbittorrent", "test"]),
    opt(Section::Torrents, "Category", &["qbittorrent", "label"]),
    opt(Section::Torrents, "Download folder", &["save", "path", "directory"]),
    opt(Section::Torrents, "A folder for each anime", &["subfolder", "path", "directory"]),
    opt(Section::Torrents, "Folder mappings", &["path", "mapping", "qbittorrent", "remote"]),
    opt(Section::Torrents, "Refresh feeds", &["rss", "interval", "automatic"]),
    opt(Section::Torrents, "Download new episodes automatically", &["automatic", "auto", "rss"]),
    opt(Section::System, if cfg!(target_os = "macos") { "Menu bar icon" } else { "Tray icon" }, &["tray", "menu bar", "background"]),
    opt(Section::System, "Close to the tray", &["hide", "background", "close button"]),
    opt(Section::System, "Minimize to the tray", &["hide", "background"]),
    opt(Section::System, "Start at login", &["autostart", "login", "boot", "startup", "windows"]),
    opt(Section::System, "Start hidden", &["hidden", "tray", "startup", "login"]),
    opt(Section::Diagnostics, "Test a file name", &["parser", "anitomy", "episode", "match", "test"]),
    opt(Section::Diagnostics, "Log", &["bug", "report", "errors", "file"]),
    opt(Section::Diagnostics, "Memory", &["ram", "usage", "performance", "graph", "fps", "covers"]),
    opt(Section::About, "Version", &["update", "github", "release"]),
    opt(Section::About, "Your data", &["folder", "database", "location"]),
    opt(Section::About, "Anime relations", &["season rules", "episodes", "update"]),
    opt(Section::About, "Update relations at startup", &["anime relations", "rules", "update", "check"]),
    opt(Section::About, "Settings backups", &["restore", "snapshot"]),
];

/// One option: its name on the left, its control on the right, or below when it is `wide`. What isn't clear from
/// the name goes behind an icon next to it; only what is so right now (a path, a count) is always there.
struct Row {
    label: SharedString,
    /// Shown when the icon next to the label is pointed at
    info: SharedString,
    /// Shown under the label
    note: SharedString,
    control: AnyElement,
    wide: bool,
    /// Belongs to the option above it; `false`: that one is off, so this one does nothing
    under: Option<bool>,
}

impl Row {
    fn new(label: impl Into<SharedString>, control: impl IntoElement) -> Self {
        Self {
            label: label.into(),
            info: SharedString::default(),
            note: SharedString::default(),
            control: control.into_any_element(),
            wide: false,
            under: None,
        }
    }

    fn wide(label: impl Into<SharedString>, control: impl IntoElement) -> Self {
        Self { wide: true, ..Self::new(label, control) }
    }

    fn info(mut self, text: impl Into<SharedString>) -> Self {
        self.info = text.into();
        self
    }

    fn note(mut self, text: impl Into<SharedString>) -> Self {
        self.note = text.into();
        self
    }

    fn under(mut self, on: bool) -> Self {
        self.under = Some(on);
        self
    }

    fn matches(&self, q: &Query) -> bool {
        let words = OPTIONS.iter().find(|o| o.label == self.label.as_ref()).map_or(&[][..], |o| o.words);
        Record::new([self.label.as_ref()], words.iter().copied()).score(q).is_some()
    }
}

struct Group {
    title: &'static str,
    rows: Vec<Row>,
}

pub struct Settings {
    open: bool,
    section: Section,
    search: Entity<InputState>,
    focus: FocusHandle,
    before: Option<FocusHandle>,
    scroll: ScrollHandle,
    covers: Entity<CoverCache>,
    accent: Entity<ColorPickerState>,
    zoom: Entity<SliderState>,
    /// The zoom the slider was last set to
    zoom_shown: u16,
    /// The highlight of the sections
    glide: Glide,
    fields: HashMap<&'static str, fields::Field>,
    /// The shortcut waiting for its new keys
    recording: Option<shortcuts::Recording>,
    /// A shortcut that just lost its keys to another one
    notice: Option<SharedString>,
    /// The table of files, once it was asked for
    files: Option<Entity<files::Files>>,
    parser: Entity<diagnostics::Parser>,
    facts: about::Facts,
    _subscriptions: Vec<Subscription>,
}

fn switch(id: &'static str, label: &'static str, on: bool, set: impl Fn(bool, &mut App) + 'static) -> impl IntoElement {
    gpui_component::switch::Switch::new(id)
        .checked(on)
        .accessibility_label(label)
        .on_change(move |on, _, cx| set(*on, cx))
}

fn button(id: impl Into<gpui::ElementId>, name: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(11.))
        .rounded(px(8.))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .bg(c(BG_TERTIARY))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.border_color(ca(ACCENT, 0.5)))
        .child(icon(name).size(px(13.)))
        .child(label)
}

impl Settings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Session, Store::Prefs, Store::Activity, Store::Records, Store::Torrents], cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
        let accent = cx.new(|cx| ColorPickerState::new(window, cx));
        let zoom = appearance::zoom_slider(cx);
        let subscriptions = vec![
            cx.observe_in(&store::nav_entity(cx), window, |this, _, window, cx| this.follow(window, cx)),
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.scroll.set_offset(gpui::Point::default());
                    cx.notify();
                }
            }),
            cx.subscribe(&accent, |_, _, event, cx| {
                if let ColorPickerEvent::Change(Some(color)) = event {
                    appearance::set_accent(hex_of(*color), cx);
                }
            }),
            cx.subscribe(&zoom, |_, _, event, cx| appearance::zoom_moved(event, cx)),
        ];
        Self {
            open: false,
            section: Section::Appearance,
            search,
            focus: cx.focus_handle(),
            before: None,
            scroll: ScrollHandle::new(),
            covers: covers::shared(cx),
            accent,
            zoom,
            zoom_shown: store::prefs(cx).zoom,
            glide: Glide::default(),
            fields: HashMap::new(),
            recording: None,
            notice: None,
            files: None,
            parser: cx.new(|cx| diagnostics::Parser::new(window, cx)),
            facts: about::Facts::default(),
            _subscriptions: subscriptions,
        }
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let nav = store::nav(cx);
        let (open, section, setting) = (nav.settings, nav.settings_section, nav.setting);
        if open && (!self.open || setting.is_some()) {
            self.section = Section::ALL[section.min(Section::ALL.len() - 1)];
            let text = setting.unwrap_or_default();
            self.search.update(cx, |input, cx| input.set_value(text, window, cx));
            store::nav_entity(cx).update(cx, |nav, _| nav.setting = None);
            self.scroll.set_offset(gpui::Point::default());
        }
        if open == self.open {
            return;
        }
        self.open = open;
        self.recording = None;
        self.notice = None;
        cx.notify();
        if open {
            self.before = window.focused(cx);
            window.focus(&self.focus, cx);
            session::reload_accounts(cx);
            session::reload_folders(cx);
            crate::store::torrents::load_client(cx);
            self.refresh_facts(cx);
        } else {
            let ours = self.focus.contains_focused(window, cx) || window.focused(cx).is_none();
            if let Some(before) = self.before.take().filter(|_| ours) {
                window.focus(&before, cx);
            }
        }
    }

    /// Esc: out of a recording or a search first. Returns whether there was one.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.recording.take().is_some() {
            cx.notify();
            return true;
        }
        if self.search.read(cx).value().is_empty() {
            return false;
        }
        self.search.update(cx, |input, cx| input.set_value("", window, cx));
        window.focus(&self.focus, cx);
        cx.notify();
        true
    }

    fn groups(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        match section {
            Section::Appearance => self.appearance(window, cx),
            Section::Tracker => self.tracker(cx),
            Section::Library => self.library(window, cx),
            Section::Playback => self.playback(window, cx),
            Section::Torrents => self.torrents(window, cx),
            Section::System => self.system(cx),
            Section::Shortcuts => self.shortcuts(cx),
            Section::Diagnostics => self.diagnostics(window, cx),
            Section::About => self.about(cx),
        }
    }

    fn group(&self, group: Group) -> Div {
        let last = group.rows.len().saturating_sub(1);
        let rows = group.rows.into_iter().enumerate().map(|(i, row)| {
            let text = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(div().min_w_0().child(row.label.clone()))
                        .when(!row.info.is_empty(), |el| el.child(info(&row.label, row.info))),
                )
                .when(!row.note.is_empty(), |el| {
                    el.child(div().text_size(px(12.5)).text_color(c(TEXT_MUTED)).child(row.note))
                });
            let el = div()
                .relative()
                .px(px(16.))
                .py(px(12.))
                .when(row.under.is_some(), |el| el.pl(px(34.)))
                .when(row.under == Some(false), |el| el.opacity(0.45))
                .when(i < last, |el| el.border_b_1().border_color(c(BORDER_SUBTLE)));
            let el = if row.wide {
                el.flex().flex_col().gap(px(10.)).child(text).child(row.control)
            } else {
                // A wide control goes under the text when there is no room
                el.flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_x(px(20.))
                    .gap_y(px(10.))
                    .child(text.min_w(px(200.))).child(row.control)
            };
            // Over the control: it can't be changed now
            el.when(row.under == Some(false), |el| el.child(div().absolute().inset_0().block_mouse_except_scroll()))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().px(px(4.)).text_size(px(13.)).font_weight(FontWeight::BOLD).text_color(c(TEXT_SECONDARY)).child(group.title))
            .child(
                div()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(ca(BG_TERTIARY, 0.4))
                    .children(rows),
            )
    }
}

/// The icon that explains an option.
fn info(label: &SharedString, text: SharedString) -> impl IntoElement {
    let shown = text.clone();
    div()
        .id(SharedString::from(format!("info-{label}")))
        .aria_label(text)
        .flex_none()
        .text_color(c(TEXT_MUTED))
        .hover(|s| s.text_color(c(ACCENT)))
        .tooltip(move |window, cx| Tooltip::new(shown.clone()).build(window, cx))
        .child(icon("info").size(px(14.)))
}

/// `#rrggbb` of a color.
fn hex_of(color: gpui::Hsla) -> u32 {
    let rgb = color.to_rgb();
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
    byte(rgb.r) << 16 | byte(rgb.g) << 8 | byte(rgb.b)
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            self.glide.reset();
            return div().into_any_element();
        }
        let q = Query::new(&self.search.read(cx).value());
        let mut groups = Vec::new();
        if q.is_empty() {
            groups = self.groups(self.section, window, cx);
        } else {
            for section in Section::ALL {
                for mut group in self.groups(section, window, cx) {
                    group.rows.retain(|r| r.matches(&q));
                    if !group.rows.is_empty() {
                        groups.push(group);
                    }
                }
            }
        }
        let nothing = groups.is_empty();
        let groups: Vec<_> = groups.into_iter().map(|g| self.group(g)).collect();
        let sections = Section::ALL.into_iter().map(|section| {
            let on = q.is_empty() && section == self.section;
            let key = section as usize;
            div()
                .id(section.label())
                .relative()
                .role(gpui::Role::Tab)
                .aria_label(section.label())
                .aria_selected(on)
                .flex()
                .items_center()
                .gap(px(9.))
                .h(px(36.))
                .px(px(10.))
                .rounded(px(9.))
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .text_color(self.glide.ink(key, on, c(TEXT_SECONDARY), c(ACCENT)))
                .when(!on, |el| el.hover(|s| s.bg(c(BG_TERTIARY)).text_color(c(TEXT_PRIMARY))))
                .child(self.glide.spot(key))
                .child(icon(section.icon()).size(px(16.)))
                .child(section.label())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.section = section;
                    this.recording = None;
                    this.notice = None;
                    this.search.update(cx, |input, cx| input.set_value("", window, cx));
                    this.scroll.set_offset(gpui::Point::default());
                    cx.notify();
                }))
        });
        let sections: Vec<_> = sections.collect();
        let highlight = self.glide.back(q.is_empty().then_some(self.section as usize), ca(ACCENT, 0.16), px(9.));
        let size = window.viewport_size();
        let height = (dp(size.height) - 60.).clamp(320., 860.);
        let panel = div()
            .track_focus(&self.focus)
            .id("settings")
            .role(gpui::Role::Dialog)
            .aria_label("Settings")
            .key_context("Settings")
            .w(px(1080.))
            .max_w_full()
            .h(px(height))
            .flex()
            .rounded(px(18.))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .bg(c(BG_SECONDARY))
            .shadow(vec![BoxShadow {
                color: ca(0x000000, 0.5),
                offset: gpui::point(px(0.), px(12.)),
                blur_radius: px(40.),
                spread_radius: px(0.),
                inset: false,
            }])
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(216.))
                    .flex_none()
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(14.))
                    .border_r_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(ca(BG_PRIMARY, 0.5))
                    .relative()
                    .child(highlight)
                    .child(div().px(px(4.)).pb(px(8.)).text_size(px(18.)).font_weight(FontWeight::BOLD).child("Settings"))
                    .child(
                        div().pb(px(8.)).child(
                            Input::new(&self.search)
                                .cleanable(true)
                                .prefix(icon("search").size(px(13.)).text_color(c(TEXT_MUTED)))
                                .aria_label("Search settings"),
                        ),
                    )
                    .children(sections),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        div()
                            .id("settings-body")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(22.))
                                    .p(px(22.))
                                    .children(groups)
                                    .when(nothing, |el| {
                                        el.child(div().text_size(px(13.)).text_color(c(TEXT_MUTED)).child("No setting is called that"))
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("close-settings")
                            .role(gpui::Role::Button)
                            .aria_label("Close")
                            .absolute()
                            .top(px(12.))
                            .right(px(14.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.))
                            .rounded(px(8.))
                            .bg(c(BG_SECONDARY))
                            .text_color(c(TEXT_SECONDARY))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_TERTIARY)).text_color(c(TEXT_PRIMARY)))
                            .child(icon("x").size(px(16.)))
                            .on_click(|_, _, cx| nav::close_settings(cx)),
                    )
                    .vertical_scrollbar(&self.scroll),
            );
        div()
            .image_cache(self.covers.clone())
            .id("settings-back")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .bg(ca(0x000000, 0.45))
            .occlude()
            .on_click(|_, _, cx| nav::close_settings(cx))
            .child(panel)
            .into_any_element()
    }
}
