//! Screen 1: the watchlist poster grid (`src/features/watchlist/VirtualWatchlist.tsx`, grid mode).
//!
//! A `uniform_list` of rows, each row `cols` cards (as the web's row model), so only the rows on screen
//! are built. Status tabs with counts and a title filter (plain substring over every title: the web's
//! fuzzy index is not ported).

use std::sync::Arc;

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, uniform_list, Context, Entity,
    EventEmitter, FontWeight, ObjectFit, Pixels, SharedString, Subscription, UniformListScrollHandle,
    Window,
};
use gpui_component::{
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    tab::{Tab, TabBar},
    v_flex, IconName, Sizable as _,
};
use tora_lib::db::AnimeEntry;

use crate::covers::optimized_cover_url;
use crate::probe;
use crate::theme::*;

/// The web's tabs (`WATCHLIST_TABS`), Watching also holding Rewatching as the web's list does.
const TABS: [(&str, &[&str]); 6] = [
    ("Watching", &["CURRENT", "REPEATING"]),
    ("Plan to Watch", &["PLANNING"]),
    ("Completed", &["COMPLETED"]),
    ("Paused", &["PAUSED"]),
    ("Dropped", &["DROPPED"]),
    ("All Anime", &[]),
];

const GAP: f32 = 16.;
const PAD_X: f32 = 24.;
const MAX_POSTER_WIDTH: f32 = 260.;

pub struct OpenAnime(pub usize);

/// Status tab and filter text chosen in the toolbar.
pub struct FilterChanged {
    pub tab: usize,
    pub query: String,
}

pub const TOOLBAR_HEIGHT: f32 = 57.;

/// The status tabs and the filter: their own view, so the filter's caret blink and the kit controls'
/// hover redraw only this bar (and the shell), never the grid.
pub struct Toolbar {
    counts: [usize; TABS.len()],
    tab: usize,
    filter: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FilterChanged> for Toolbar {}

impl Toolbar {
    pub fn new(entries: &[AnimeEntry], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter titles…"));
        let sub = cx.subscribe_in(&filter, window, |this: &mut Self, _state, event, _window, cx| {
            if matches!(event, InputEvent::Change) {
                this.emit(cx);
            }
        });
        let mut counts = [0; TABS.len()];
        for e in entries {
            for (i, c) in counts.iter_mut().enumerate() {
                if in_tab(i, &e.user_status) {
                    *c += 1;
                }
            }
        }
        Self { counts, tab: 0, filter, _subscriptions: vec![sub] }
    }

    fn emit(&self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        cx.emit(FilterChanged { tab: self.tab, query });
    }
}

impl Render for Toolbar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = TabBar::new("status-tabs")
            .segmented()
            .selected_index(self.tab)
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                if this.tab != *ix {
                    this.tab = *ix;
                    this.emit(cx);
                    cx.notify();
                }
            }))
            .children(TABS.iter().enumerate().map(|(i, (label, _))| {
                Tab::new().label(SharedString::from(format!("{label}  {}", self.counts[i])))
            }));
        h_flex()
            .h(px(TOOLBAR_HEIGHT))
            .w_full()
            .px(px(PAD_X))
            .gap(px(12.))
            .justify_between()
            .bg(c(BG_PRIMARY))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .child(tabs)
            .child(
                div().w(px(280.)).flex_shrink_0().child(
                    Input::new(&self.filter)
                        .prefix(gpui_component::Icon::new(IconName::Search).small().text_color(c(TEXT_MUTED)))
                        .cleanable(true)
                        .small(),
                ),
            )
    }
}

pub struct Watchlist {
    entries: Arc<Vec<AnimeEntry>>,
    /// Lowercased titles + synonyms per entry, built once.
    haystacks: Vec<String>,
    tab: usize,
    query: String,
    /// Indices into `entries` shown, in list order (updated_at desc, as `list_anime_entries` returns).
    shown: Vec<usize>,
    scroll: UniformListScrollHandle,
    now: i64,
}

impl EventEmitter<OpenAnime> for Watchlist {}

fn in_tab(tab: usize, status: &str) -> bool {
    let statuses = TABS[tab].1;
    statuses.is_empty() || statuses.contains(&status)
}

impl Watchlist {
    pub fn new(entries: Arc<Vec<AnimeEntry>>) -> Self {
        let haystacks = entries
            .iter()
            .map(|e| {
                let mut s = e.title_romaji.to_lowercase();
                for t in [&e.title_english, &e.title_native].into_iter().flatten() {
                    s.push('\n');
                    s.push_str(&t.to_lowercase());
                }
                for t in &e.synonyms {
                    s.push('\n');
                    s.push_str(&t.to_lowercase());
                }
                s
            })
            .collect();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let mut this = Self {
            entries,
            haystacks,
            tab: 0,
            query: String::new(),
            shown: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            now,
        };
        this.refilter();
        this
    }

    fn refilter(&mut self) {
        let q = self.query.as_str();
        self.shown = (0..self.entries.len())
            .filter(|&i| in_tab(self.tab, &self.entries[i].user_status))
            .filter(|&i| q.is_empty() || self.haystacks[i].contains(q))
            .collect();
    }

    pub fn scroll_handle(&self) -> UniformListScrollHandle {
        self.scroll.clone()
    }

    /// The entry of the n-th card shown.
    pub fn shown_at(&self, n: usize) -> Option<usize> {
        self.shown.get(n).copied()
    }

    pub fn set_filter(&mut self, f: &FilterChanged, cx: &mut Context<Self>) {
        let tab_changed = self.tab != f.tab;
        self.tab = f.tab;
        self.query = f.query.clone();
        self.refilter();
        if tab_changed {
            self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        }
        cx.notify();
    }
}

/// The web's grid layout: 2–5 columns by width, one more whenever posters would pass 260 px.
struct Layout {
    cols: usize,
    card_w: f32,
    image_h: f32,
    card_h: f32,
}

fn layout_for(width: Pixels) -> Layout {
    let w = (f32::from(width) - PAD_X * 2.).max(200.);
    let base = if w >= 960. {
        5
    } else if w >= 720. {
        4
    } else if w >= 480. {
        3
    } else {
        2
    };
    let cols = base.max(((w + GAP) / (MAX_POSTER_WIDTH + GAP)).ceil() as usize);
    let card_w = ((w - (cols as f32 - 1.) * GAP) / cols as f32).max(140.).floor();
    let image_h = (card_w * 4. / 3.).round();
    Layout { cols, card_w, image_h, card_h: image_h + 70. }
}

/// Vertical center of the cards of row `row` (unscrolled) under the toolbar, for the tour.
pub fn card_row_center_y(window_width: f32, row: usize) -> f32 {
    let l = layout_for(px(window_width));
    GAP + row as f32 * (l.card_h + GAP) + l.card_h / 2.
}

fn relative_time(now: i64, then: i64) -> String {
    let s = (now - then).max(0);
    match s {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86_399 => format!("{}h ago", s / 3600),
        86_400..=2_591_999 => format!("{}d ago", s / 86_400),
        2_592_000..=31_535_999 => format!("{}mo ago", s / 2_592_000),
        _ => format!("{}y ago", s / 31_536_000),
    }
}

fn episodes_label(e: &AnimeEntry) -> String {
    e.episodes.map(|n| n.to_string()).unwrap_or_else(|| "?".into())
}

/// Watched part and on-disk episodes of the progress bar (`episodeBar`, simplified: one strip per
/// episode on disk past the progress).
fn progress_bar(e: &AnimeEntry, total_w: f32) -> impl IntoElement {
    let total = e.episodes.unwrap_or(0).max(e.user_progress).max(1) as f32;
    let watched = (e.user_progress as f32 / total).min(1.);
    let mut bar = div().relative().w_full().h(px(10.)).bg(c(BG_TERTIARY)).overflow_hidden();
    if e.episodes.is_some() {
        let ep_w = total_w / total;
        for &ep in e.available_episodes.iter().filter(|&&ep| ep > e.user_progress && (ep as f32) <= total) {
            let x = (ep as f32 - 1.) * ep_w;
            bar = bar.child(
                div().absolute().top_0().bottom_0().left(px(x)).w(px(ep_w.max(1.))).bg(ca(TEXT_PRIMARY, 0.35)),
            );
        }
    }
    bar.child(div().absolute().top_0().bottom_0().left_0().w(px(total_w * watched)).bg(c(ACCENT)))
}

impl Watchlist {
    fn card(&self, ix: usize, l: &Layout, cx: &mut Context<Self>) -> impl IntoElement {
        let e = &self.entries[ix];
        let cover = optimized_cover_url(&e.cover_image, true);
        let score = (e.average_score.is_some() || e.user_score > 0.).then(|| {
            let mut chip = h_flex()
                .flex_shrink_0()
                .gap(px(6.))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(6.))
                .bg(ca(0x000000, 0.75))
                .text_size(px(10.))
                .font_weight(FontWeight::BOLD);
            if let Some(avg) = e.average_score {
                chip = chip.child(
                    h_flex()
                        .gap(px(3.))
                        .text_color(c(AMBER_400))
                        .child(gpui_component::Icon::new(IconName::Star).xsmall())
                        .child(format!("{avg}%")),
                );
            }
            if e.user_score > 0. {
                chip = chip.child(
                    h_flex()
                        .gap(px(3.))
                        .text_color(c(0xffffff))
                        .child(gpui_component::Icon::new(IconName::User).xsmall().text_color(c(ACCENT)))
                        .child(format!("{}", (e.user_score / 10.).round() as i64)),
                );
            }
            chip
        });
        let meta = e.studios.first().cloned().unwrap_or_else(|| e.format.clone());
        div()
            .id(("card", ix))
            .group("card")
            .w(px(l.card_w))
            .h(px(l.card_h))
            .flex()
            .flex_col()
            .flex_shrink_0()
            .rounded(px(16.))
            .bg(c(BG_SECONDARY))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .overflow_hidden()
            .cursor_pointer()
            // The hover effect: border and title to the accent, as the web's `hover:border-accent/70`
            .hover(|s| s.border_color(ca(ACCENT, 0.7)))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenAnime(ix))))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(l.image_h))
                    .bg(c(BG_TERTIARY))
                    // object_fit(Cover) paints the picture past its box: unlike CSS, only a clip stops it
                    .overflow_hidden()
                    .child(img(SharedString::from(cover)).size_full().rounded_t(px(15.)).object_fit(ObjectFit::Cover))
                    .child(
                        div().absolute().inset_0().bg(linear_gradient(
                            0.,
                            linear_color_stop(ca(0x000000, 0.85), 0.),
                            linear_color_stop(ca(0x000000, 0.), 0.6),
                        )),
                    )
                    .child(
                        h_flex()
                            .absolute()
                            .bottom(px(10.))
                            .left(px(12.))
                            .right(px(12.))
                            .justify_between()
                            .gap(px(6.))
                            .text_color(c(0xffffff))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::BOLD)
                                    .truncate()
                                    .child(format!("Ep {} / {}", e.user_progress, episodes_label(e))),
                            )
                            .children(score),
                    ),
            )
            .child(progress_bar(e, l.card_w - 2.))
            .child(
                v_flex()
                    .h(px(60.))
                    .p(px(12.))
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .group_hover("card", |s| s.text_color(c(ACCENT)))
                            .truncate()
                            .child(e.title_romaji.clone()),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .gap(px(8.))
                            .text_size(px(11.))
                            .text_color(c(TEXT_MUTED))
                            .child(div().truncate().child(meta))
                            .when(e.updated_at > 0, |row| {
                                row.child(div().flex_shrink_0().child(relative_time(self.now, e.updated_at)))
                            }),
                    ),
            )
    }
}

impl Render for Watchlist {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::grid_rendered();
        let l = layout_for(window.viewport_size().width);
        let rows = self.shown.len().div_ceil(l.cols);
        let row_h = l.card_h + GAP;
        let summary = if self.shown.is_empty() {
            Some(
                div()
                    .p(px(48.))
                    .text_color(c(TEXT_MUTED))
                    .child(if self.query.is_empty() { "Nothing here." } else { "No title matches the filter." }),
            )
        } else {
            None
        };
        v_flex()
            .size_full()
            .children(summary)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "grid",
                            rows,
                            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                                let l = layout_for(window.viewport_size().width);
                                range
                                    .map(|row| {
                                        let start = row * l.cols;
                                        let end = (start + l.cols).min(this.shown.len());
                                        let cards: Vec<_> =
                                            (start..end).map(|k| this.card(this.shown[k], &l, cx)).collect();
                                        h_flex()
                                            .id(("row", row))
                                            .h(px(row_h))
                                            .px(px(PAD_X))
                                            .pt(px(GAP))
                                            .items_start()
                                            .gap(px(GAP))
                                            .children(cards)
                                    })
                                    .collect()
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.scroll),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
    }
}
