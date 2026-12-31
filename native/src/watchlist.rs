//! Screen 1: the watchlist poster grid (`src/features/watchlist/VirtualWatchlist.tsx`, grid mode).
//!
//! Only the rows on screen are built. The cards are placed one by one (not by a `uniform_list` of rows), so
//! that a tab, filter, sort or column change can slide every card to its new place, fade the new ones in and
//! the gone ones out; wheel notches scroll smoothly, as in a browser. Status tabs with counts and a title
//! filter (plain substring over every title: the web's fuzzy index is not ported).

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, BoxShadow, Context, Corners, Entity,
    EventEmitter, FontWeight, Pixels, ScrollDelta, ScrollEvent, ScrollHandle, SharedString, Subscription, Window,
};
use gpui_component::{
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    tab::{Tab, TabBar},
    v_flex, IconName, Sizable as _,
};
use tora_core::db::AnimeEntry;

use crate::covers::{optimized_cover_url, paint_cover, Cover, CoverCache};
use crate::motion::{mix, Clock, Spring, FADE, FOLLOW, REFLOW};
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
#[derive(Clone)]
pub struct FilterChanged {
    pub tab: usize,
    pub sort: usize,
    pub query: String,
}

const SORTS: [&str; 3] = ["Updated", "Title", "Score"];

pub const TOOLBAR_HEIGHT: f32 = 57.;

/// The status tabs and the filter: their own view, so the filter's caret blink and the kit controls'
/// hover redraw only this bar (and the shell), never the grid.
pub struct Toolbar {
    counts: [usize; TABS.len()],
    tab: usize,
    sort: usize,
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
        Self { counts, tab: 0, sort: 0, filter, _subscriptions: vec![sub] }
    }

    fn emit(&self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        cx.emit(FilterChanged { tab: self.tab, sort: self.sort, query });
    }

    /// Picks a tab and a sort as a click would (the tour).
    pub fn choose(&mut self, tab: usize, sort: usize, cx: &mut Context<Self>) {
        self.tab = tab;
        self.sort = sort;
        self.emit(cx);
        cx.notify();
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
        let sorts = TabBar::new("sort-tabs")
            .segmented()
            .selected_index(self.sort)
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                if this.sort != *ix {
                    this.sort = *ix;
                    this.emit(cx);
                    cx.notify();
                }
            }))
            .children(SORTS.iter().map(|label| Tab::new().label(*label)));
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
            .child(div().flex_1())
            .child(sorts)
            .child(
                div().w(px(220.)).flex_shrink_0().child(
                    Input::new(&self.filter)
                        .prefix(gpui_component::Icon::new(IconName::Search).small().text_color(c(TEXT_MUTED)))
                        .cleanable(true)
                        .small(),
                ),
            )
    }
}

/// One card on screen, in content coordinates (scrolling doesn't move it).
struct CardMotion {
    x: Spring,
    y: Spring,
    opacity: Spring,
    hover: Spring,
    /// Seconds before it starts to appear
    delay: f32,
    /// No longer shown: fades out where it is, then goes
    leaving: bool,
}

pub struct Watchlist {
    entries: Arc<Vec<AnimeEntry>>,
    covers: Entity<CoverCache>,
    /// Lowercased titles + synonyms per entry, built once.
    haystacks: Vec<String>,
    tab: usize,
    sort: usize,
    query: String,
    /// Indices into `entries` shown, in the sort's order.
    shown: Vec<usize>,
    scroll: ScrollHandle,
    /// Where the wheel is taking the list (`None`: it stays where the scroll handle says)
    gliding: Option<Spring>,
    max_scroll: f32,
    /// The cards on screen, by entry
    cards: HashMap<usize, CardMotion>,
    hovered: Option<usize>,
    cols: usize,
    /// The list or the columns changed: the next frame's new cards appear, moved ones slide
    rearranged: bool,
    clock: Clock,
    now: i64,
}

impl EventEmitter<OpenAnime> for Watchlist {}

fn in_tab(tab: usize, status: &str) -> bool {
    let statuses = TABS[tab].1;
    statuses.is_empty() || statuses.contains(&status)
}

impl Watchlist {
    pub fn new(entries: Arc<Vec<AnimeEntry>>, covers: Entity<CoverCache>) -> Self {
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
            covers,
            haystacks,
            tab: 0,
            sort: 0,
            query: String::new(),
            shown: Vec::new(),
            scroll: ScrollHandle::new(),
            gliding: None,
            max_scroll: 0.,
            cards: HashMap::new(),
            hovered: None,
            cols: 0,
            rearranged: true,
            clock: Clock::default(),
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
        let entries = &self.entries;
        match self.sort {
            1 => self.shown.sort_by_cached_key(|&i| entries[i].title_romaji.to_lowercase()),
            2 => self.shown.sort_by(|&a, &b| {
                let key = |i: usize| (entries[i].user_score, entries[i].average_score.unwrap_or(0) as f64);
                key(b).partial_cmp(&key(a)).unwrap_or(std::cmp::Ordering::Equal)
            }),
            _ => {}
        }
        self.rearranged = true;
    }

    pub fn scroll_handle(&self) -> ScrollHandle {
        self.scroll.clone()
    }

    /// The entry of the n-th card shown.
    pub fn shown_at(&self, n: usize) -> Option<usize> {
        self.shown.get(n).copied()
    }

    pub fn set_filter(&mut self, f: &FilterChanged, cx: &mut Context<Self>) {
        let to_top = self.tab != f.tab || self.sort != f.sort;
        self.tab = f.tab;
        self.sort = f.sort;
        self.query = f.query.clone();
        self.refilter();
        if to_top {
            // The cards stay where they are on screen while the list goes back to its start
            let old = -f32::from(self.scroll.offset().y);
            for card in self.cards.values_mut() {
                card.y.shift(-old);
            }
            self.gliding = None;
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    /// Wheel notches glide; a trackpad's exact pixels go straight to the scroll container.
    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let ScrollDelta::Lines(lines) = event.delta else {
            self.gliding = None;
            return;
        };
        cx.stop_propagation();
        // Windows sends 3 lines a notch by default: 100 px, as Chromium scrolls
        let by = -lines.y * 100. / 3.;
        let at = -f32::from(self.scroll.offset().y);
        let glide = self.gliding.get_or_insert(Spring::at(at));
        let to = (glide.target() + by).clamp(0., self.max_scroll);
        glide.to(to);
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
/// run of episodes on disk past the progress. A box per episode would leave hairlines between them, as each
/// rounds to whole pixels on its own).
fn progress_bar(e: &AnimeEntry, total_w: f32) -> impl IntoElement {
    let total = e.episodes.unwrap_or(0).max(e.user_progress).max(1) as f32;
    let watched = (e.user_progress as f32 / total).min(1.);
    let mut bar = div().relative().w_full().h(px(10.)).bg(c(BG_TERTIARY)).overflow_hidden();
    if e.episodes.is_some() {
        let ep_w = total_w / total;
        let mut on_disk: Vec<u32> = e.available_episodes.clone();
        on_disk.retain(|&ep| ep > e.user_progress && (ep as f32) <= total);
        on_disk.sort_unstable();
        on_disk.dedup();
        for run in on_disk.chunk_by(|a, b| a + 1 == *b) {
            let x = (run[0] as f32 - 1.) * ep_w;
            let w = (run.len() as f32 * ep_w).max(1.);
            bar = bar.child(div().absolute().top_0().bottom_0().left(px(x)).w(px(w)).bg(ca(TEXT_PRIMARY, 0.35)));
        }
    }
    bar.child(div().absolute().top_0().bottom_0().left_0().w(px(total_w * watched)).bg(c(ACCENT)))
}

impl Watchlist {
    fn card(&self, ix: usize, m: &CardMotion, cover: Cover, l: &Layout, cx: &mut Context<Self>) -> impl IntoElement {
        let e = &self.entries[ix];
        let h = m.hover.get().clamp(0., 1.);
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
        let face = div()
            .absolute()
            .top(px(-3. * h))
            .left_0()
            .w(px(l.card_w))
            .h(px(l.card_h))
            .flex()
            .flex_col()
            .rounded(px(16.))
            .bg(c(BG_SECONDARY))
            .border_1()
            .overflow_hidden()
            // Hover: border and title to the accent as in the web, faded, plus a lift, a shadow and a slow
            // zoom of the cover
            .border_color(mix(c(BORDER_SUBTLE), ca(ACCENT, 0.7), h))
            .when(h > 0.01, |el| {
                el.shadow(vec![BoxShadow {
                    color: ca(0x000000, 0.45 * h),
                    offset: point(px(0.), px(10. * h)),
                    blur_radius: px(22.),
                    spread_radius: px(-4.),
                    inset: false,
                }])
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(l.image_h))
                    .bg(c(BG_TERTIARY))
                    .rounded_t(px(15.))
                    .children(cover.image.map(|image| {
                        let zoom = 1. + 0.045 * h;
                        let corners =
                            Corners { top_left: px(15.), top_right: px(15.), bottom_left: px(0.), bottom_right: px(0.) };
                        div().absolute().inset_0().opacity(cover.alpha).child(
                            canvas(|_, _, _| (), move |b, _, window, _| paint_cover(b, &image, corners, zoom, window))
                                .size_full(),
                        )
                    }))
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
                            .text_color(mix(c(TEXT_PRIMARY), c(ACCENT), h))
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
            );
        // The lift moves the face only: the box the pointer is tested against stays, or a pointer on the
        // bottom edge would make it flicker
        div()
            .id(("card", ix))
            .absolute()
            .left(px(m.x.get()))
            .top(px(m.y.get()))
            .w(px(l.card_w))
            .h(px(l.card_h))
            .opacity(m.opacity.get().clamp(0., 1.))
            .cursor_pointer()
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over {
                    this.hovered = Some(ix);
                } else if this.hovered == Some(ix) {
                    this.hovered = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenAnime(ix))))
            .child(face)
    }
}

impl Watchlist {
    /// Places, starts and steps the cards for this frame: `(entry, drawn under the others)`, and whether
    /// anything still moves.
    fn arrange(&mut self, l: &Layout, view_h: f32, dt: f32) -> (Vec<usize>, bool) {
        let row_h = l.card_h + GAP;
        let rows = self.shown.len().div_ceil(l.cols);
        self.max_scroll = (rows as f32 * row_h + GAP - view_h).max(0.);
        let mut moving = false;

        if let Some(glide) = &mut self.gliding {
            // Something else scrolled (the scrollbar, a trackpad): let it
            let seen = -f32::from(self.scroll.offset().y);
            if (seen - glide.get().clamp(0., self.max_scroll)).abs() > 1. {
                self.gliding = None;
            } else {
                let on = glide.step(&FOLLOW, dt, 0.3);
                self.scroll.set_offset(point(px(0.), px(-glide.get().clamp(0., self.max_scroll))));
                if on {
                    moving = true;
                } else {
                    self.gliding = None;
                }
            }
        }
        let top = (-f32::from(self.scroll.offset().y)).clamp(0., self.max_scroll);

        // One row more on each side than is on screen
        let first = (((top - GAP) / row_h).floor() as i64 - 1).max(0) as usize;
        let last = (((top + view_h) / row_h).ceil() as usize + 1).min(rows);
        let rearranged = std::mem::take(&mut self.rearranged);
        let mut order: Vec<usize> = Vec::with_capacity((last.saturating_sub(first)) * l.cols);
        for k in first * l.cols..(last * l.cols).min(self.shown.len()) {
            let ix = self.shown[k];
            let (row, col) = (k / l.cols, k % l.cols);
            let (x, y) = (PAD_X + col as f32 * (l.card_w + GAP), GAP + row as f32 * row_h);
            let card = self.cards.entry(ix).or_insert_with(|| {
                if rearranged {
                    // Appears: a wave from the top left
                    let on_screen = (y + row_h - top).max(0.) / row_h;
                    CardMotion {
                        x: Spring::at(x),
                        y: Spring::from_to(y + 18., y),
                        opacity: Spring::from_to(0., 1.),
                        hover: Spring::at(0.),
                        delay: (0.02 * (on_screen.floor() + col as f32)).min(0.16),
                        leaving: false,
                    }
                } else {
                    CardMotion {
                        x: Spring::at(x),
                        y: Spring::at(y),
                        opacity: Spring::at(1.),
                        hover: Spring::at(0.),
                        delay: 0.,
                        leaving: false,
                    }
                }
            });
            if card.leaving {
                card.leaving = false;
                card.opacity.to(1.);
            }
            if rearranged || !card.x.resting() || !card.y.resting() {
                card.x.to(x);
                card.y.to(y);
            } else {
                card.x.snap(x);
                card.y.snap(y);
            }
            card.hover.to(if self.hovered == Some(ix) { 1. } else { 0. });
            order.push(ix);
        }

        let kept: std::collections::HashSet<usize> = order.iter().copied().collect();
        self.cards.retain(|ix, card| {
            if !kept.contains(ix) {
                if rearranged && !card.leaving {
                    card.leaving = true;
                    card.delay = 0.;
                    card.opacity.to(0.);
                    card.hover.to(0.);
                    // Stops where it is
                    let (x, y) = (card.x.get(), card.y.get());
                    card.x.to(x);
                    card.y.to(y);
                } else if !card.leaving {
                    return false;
                }
            }
            if card.delay > 0. {
                card.delay -= dt;
                moving = true;
                return true;
            }
            let a = card.x.step(&REFLOW, dt, 0.1);
            let b = card.y.step(&REFLOW, dt, 0.1);
            let c = card.opacity.step(&FADE, dt, 0.004);
            let d = card.hover.step(&FADE, dt, 0.004);
            moving |= a | b | c | d;
            !(card.leaving && !c)
        });

        // Under the others: the cards leaving; over them: the one under the pointer
        let mut under: Vec<usize> = self.cards.iter().filter(|(_, m)| m.leaving).map(|(ix, _)| *ix).collect();
        under.sort_unstable();
        if let Some(pos) = self.hovered.and_then(|h| order.iter().position(|ix| *ix == h)) {
            let h = order.remove(pos);
            order.push(h);
        }
        under.extend(order);
        (under, moving)
    }
}

impl Render for Watchlist {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::grid_rendered();
        let l = layout_for(window.viewport_size().width);
        // More or fewer columns: the cards slide to their new places. A wider card alone just grows.
        if self.cols != l.cols {
            self.rearranged |= self.cols != 0;
            self.cols = l.cols;
        }
        let measured = f32::from(self.scroll.bounds().size.height);
        let view_h = if measured > 0. { measured } else { f32::from(window.viewport_size().height) - TOOLBAR_HEIGHT };
        let mut dt = self.clock.tick();
        if cx.reduce_motion() {
            dt = 10.;
        }
        let (order, mut moving) = self.arrange(&l, view_h, dt);
        let rows = self.shown.len().div_ceil(l.cols);
        let height = rows as f32 * (l.card_h + GAP) + GAP;

        let mut cards = Vec::with_capacity(order.len());
        for ix in order {
            let url = optimized_cover_url(&self.entries[ix].cover_image, true);
            let cover = self.covers.update(cx, |covers, cx| covers.cover(&url, window, cx));
            moving |= cover.image.is_some() && cover.alpha < 1.;
            cards.push(self.card(ix, &self.cards[&ix], cover, &l, cx));
        }
        if moving {
            window.request_animation_frame();
        } else {
            self.clock.stop();
        }
        let summary = self.shown.is_empty().then(|| {
            div()
                .absolute()
                .p(px(48.))
                .text_color(c(TEXT_MUTED))
                .child(if self.query.is_empty() { "Nothing here." } else { "No title matches the filter." })
        });
        v_flex().size_full().child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .children(summary)
                .child(
                    div().id("grid").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(
                        div()
                            .id("grid-content")
                            .relative()
                            .w_full()
                            .h(px(height))
                            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| this.wheel(e, cx)))
                            .children(cards),
                    ),
                )
                .vertical_scrollbar(&self.scroll),
        )
    }
}
