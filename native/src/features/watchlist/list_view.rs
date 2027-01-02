//! The list itself: posters, compact cards or a table, one scrolled surface for all three.
//!
//! Only the rows on screen are built. Every card is placed on its own (not by a list of rows), so that a
//! tab, a filter, a sort or another number of columns can slide each to its new place, fade the new ones in
//! and the gone ones out. Wheel notches glide, as in a browser.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use gpui::{
    div, point, prelude::*, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, MouseButton,
    Pixels, Point, ScrollDelta, ScrollEvent, ScrollHandle, Window,
};
use gpui_component::scroll::ScrollableElement as _;

use super::board::{self, DragAnime, Ghost};
use super::cards::{self, Face, Style};
use super::table;
use crate::features::anime_menu;
use crate::model::columns::Column;
use crate::model::episodes::EpisodeBar;
use crate::model::navigation::Tab;
use crate::model::rows::{scroll_into, Kind, Layout, Mode, Rows, GAP, PAD};
use crate::model::selection::Move;
use crate::model::watchlist::Scope;
use crate::store::{self, actions, list, nav, session, Store};
use crate::ui::covers::{self, optimized_cover_url, Cover, CoverCache};
use crate::ui::motion::{Clock, Spring, FADE, FOLLOW, REFLOW, SETTLE};
use crate::ui::popup;
use crate::ui::scale::{dp, px};
use crate::ui::theme::*;
use crate::ui::widgets::{empty, icon};

/// One card on screen, in the content's coordinates (scrolling doesn't move it).
struct Card {
    x: Spring,
    y: Spring,
    opacity: Spring,
    hover: Spring,
    watched: Spring,
    /// Seconds before it starts to appear
    delay: f32,
    /// No longer shown: fades out where it is, then goes
    leaving: bool,
}

pub struct ListView {
    focus: FocusHandle,
    covers: Entity<CoverCache>,
    pub scroll: ScrollHandle,
    /// Where the wheel is taking the list (`None`: it stays where the scroll handle says)
    gliding: Option<Spring>,
    max_scroll: f32,
    view_h: f32,
    /// Where Back, another tab or an arrow key wants the list
    jump: Option<f32>,
    layout: Option<Layout>,
    rows: Rows,
    revision: u64,
    cards: HashMap<i64, Card>,
    hovered: Option<i64>,
    /// The list or the columns changed: the next frame's new cards appear, moved ones slide
    rearranged: bool,
    clock: Clock,
    pub dragging: Option<Dragging>,
    /// A cover flying back here from its page: its card waits for it
    landing: Option<nav::Landing>,
}

/// Anime on their way with the pointer.
pub struct Dragging {
    pub ids: Vec<i64>,
    since: Instant,
}

impl Dragging {
    /// A card that was only brushed shows no board: letting it go changes nothing.
    fn held(&self) -> bool {
        self.since.elapsed() >= board::HOLD
    }

    /// The board has been there long enough to be seen; before that it takes no drop.
    pub fn armed(&self) -> bool {
        self.since.elapsed() >= board::HOLD + board::SEEN
    }
}

pub fn mode(cx: &App) -> Mode {
    Mode::parse(&session(cx).settings.view_mode)
}

impl ListView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::List, Store::Session, Store::Prefs], cx);
        let nav = store::nav_entity(cx);
        cx.observe(&nav, |this, nav, cx| {
            let to = nav.update(cx, |nav, _| nav.scroll_to.take_if(|_| nav.tab == Tab::Watchlist));
            if let Some(to) = to {
                this.jump = Some(to);
                cx.notify();
            }
            let landing = nav.read(cx).landing.clone();
            if this.landing.is_some() || landing.is_some() {
                this.landing = landing;
                cx.notify();
            }
        })
        .detach();
        // "3h ago", countdowns
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(60)).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        })
        .detach();
        let jump = nav.update(cx, |nav, _| nav.scroll_to.take_if(|_| nav.tab == Tab::Watchlist));
        Self {
            focus: cx.focus_handle(),
            covers: covers::shared(cx),
            scroll: ScrollHandle::new(),
            gliding: None,
            max_scroll: 0.,
            view_h: 0.,
            jump,
            layout: None,
            rows: Rows::default(),
            revision: u64::MAX,
            cards: HashMap::new(),
            hovered: None,
            rearranged: true,
            clock: Clock::default(),
            dragging: None,
            landing: None,
        }
    }

    fn top(&self) -> f32 {
        -dp(self.scroll.offset().y)
    }

    fn glide_to(&mut self, to: f32) {
        let at = self.top();
        self.gliding.get_or_insert(Spring::at(at)).to(to.clamp(0., self.max_scroll));
    }

    /// Wheel notches glide; a trackpad's exact pixels go straight to the scroll container.
    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let ScrollDelta::Lines(lines) = event.delta else {
            self.gliding = None;
            return;
        };
        cx.stop_propagation();
        // Windows sends 3 lines a notch by default: 100 px, as Chromium scrolls
        let from = self.gliding.map_or(self.top(), |g| g.target());
        self.glide_to(from - lines.y * 100. / 3.);
        cx.notify();
    }

    /// Scrolls until the anime is on screen.
    fn bring(&mut self, id: i64, cx: &App) {
        let groups = &store::list(cx).groups;
        let l = store::list(cx);
        let Some(line) = self.rows.line_of(|g, i| l.at(groups[g].items[i]).id == id) else { return };
        let from = self.gliding.map_or(self.top(), |g| g.target());
        if let Some(to) = scroll_into(line, from, self.view_h) {
            self.glide_to(to);
        }
    }

    /// An arrow key.
    pub fn step(&mut self, to: Move, extend: bool, cx: &mut Context<Self>) {
        let rows = {
            let l = store::list(cx);
            self.rows.cards(|g, i| l.at(l.groups[g].items[i]).id)
        };
        let mut found = None;
        list::select(cx, |s| found = s.step(&rows, to, extend));
        if let Some(id) = found {
            self.bring(id, cx);
            // The details follow the arrows
            if !extend && store::nav(cx).drawer.is_some() {
                nav::open_drawer(id, cx);
            }
        }
        cx.notify();
    }

    /// From the search field into its results.
    pub fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let first = store::list(cx).shown().next().map(|a| a.id);
        if let Some(first) = first {
            list::select(cx, |s| s.only(first));
            self.bring(first, cx);
        }
    }

    fn click(&mut self, id: i64, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let m = event.modifiers();
        let toggle = m.secondary(cx);
        if event.click_count() >= 2 && !m.shift {
            if toggle {
                list::select(cx, |s| s.only(id));
            }
            return self.open(id, toggle, cx);
        }
        let items = store::list(cx).shown_ids();
        list::select(cx, |s| s.click(&items, id, toggle, m.shift));
        // While the details are open they show what is clicked
        if store::nav(cx).drawer.is_some() && !m.modified() {
            nav::open_drawer(id, cx);
        }
    }

    /// Opens an anime the chosen way or the `other`; into its page, the cover glides from its card.
    fn open(&mut self, id: i64, other: bool, cx: &mut Context<Self>) {
        let url = store::list(cx).get(id).map(|a| optimized_cover_url(&a.cover_image, mode(cx) == Mode::Grid));
        match self.cover_of(id).zip(url) {
            Some((spot, url)) => {
                let image = self.covers.read(cx).ready(&url);
                nav::open_anime_from(nav::Glide { id, from: spot.cover, image }, other, cx)
            }
            None => nav::open_anime(id, other, cx),
        }
    }

    /// Where the cover of an anime's card is on screen.
    fn cover_of(&self, id: i64) -> Option<nav::Spot> {
        let card = self.cards.get(&id).filter(|card| !card.leaving)?;
        let layout = self.layout?;
        let (dx, dy, w) = cards::cover_place(&layout);
        let within = self.scroll.bounds();
        let at = within.origin + self.scroll.offset() + point(px(card.x.get() + dx), px(card.y.get() + dy));
        let cover = gpui::Bounds::new(at, gpui::size(px(w), px(layout.cover_h)));
        Some(nav::Spot { cover, corners: cards::corners(layout.mode), within })
    }

    pub fn open_selected(&mut self, other: bool, cx: &mut Context<Self>) {
        if let Some(id) = store::list(cx).selection.cursor() {
            self.open(id, other, cx);
        }
    }

    fn menu(&mut self, id: i64, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if !store::list(cx).selection.contains(id) {
            list::select(cx, |s| s.only(id));
        }
        let ids = store::list(cx).selection.ids().to_vec();
        popup::open(at, window, cx, move |menu, window, cx| anime_menu::build(ids.clone(), menu, window, cx));
    }

    /// Dragging a selected card takes the whole selection; any other card becomes the selection.
    pub fn drag(&mut self, id: i64, cx: &mut Context<Self>) -> Vec<i64> {
        if !store::list(cx).selection.contains(id) {
            list::select(cx, |s| s.only(id));
        }
        let ids = store::list(cx).selection.ids().to_vec();
        self.dragging = Some(Dragging { ids: ids.clone(), since: Instant::now() });
        cx.spawn(async move |this, cx| {
            for wait in [board::HOLD, board::SEEN] {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
        self.hovered = None;
        cx.notify();
        ids
    }

    /// Takes in what changed since the last frame.
    fn update_rows(&mut self, width: f32, cx: &mut Context<Self>) {
        let layout = Layout::new(mode(cx), width, store::prefs(cx).poster);
        let old = self.layout.replace(layout);
        let l = store::list(cx);
        let changed = self.revision != l.revision;
        if old != Some(layout) || changed {
            self.rows = Rows::new(&l.groups, &layout);
            // More or fewer columns: the cards slide to their new places. A wider card alone just grows.
            self.rearranged |= changed || old.is_none_or(|o| o.cols != layout.cols || o.mode != layout.mode);
            self.revision = l.revision;
        }
        if old.is_some_and(|o| o.mode != layout.mode) {
            // Nothing in common between a poster and a row
            self.cards.clear();
        }
        self.max_scroll = (self.rows.height - self.view_h).max(0.);
        if let Some(to) = self.jump.take_if(|_| l.loaded && self.view_h > 1.) {
            // The cards stay where they are on screen while the list goes elsewhere
            let to = to.clamp(0., self.max_scroll);
            let by = to - self.top();
            for card in self.cards.values_mut() {
                card.y.shift(by);
            }
            self.gliding = None;
            self.scroll.set_offset(point(px(0.), px(-to)));
        }
        let reveal = l.reveal;
        if let Some(id) = reveal {
            store::list_entity(cx).update(cx, |l, _| l.reveal = None);
            self.bring(id, cx);
        }
    }

    /// Places, starts and steps the cards of this frame. Returns them in drawing order, and whether anything
    /// still moves.
    fn arrange(&mut self, style: &Style, dt: f32, cx: &App) -> (Vec<(i64, usize)>, bool) {
        let layout = self.layout.unwrap_or(Layout::new(Mode::Grid, 800., 220.));
        let l = store::list(cx);
        let mut moving = false;
        if let Some(mut glide) = self.gliding.take() {
            // Something else scrolled (the scrollbar, a trackpad): let it
            if (self.top() - glide.get().clamp(0., self.max_scroll)).abs() <= 1. {
                let on = glide.step(&FOLLOW, dt, 0.3);
                self.scroll.set_offset(point(px(0.), px(-glide.get().clamp(0., self.max_scroll))));
                if on {
                    moving = true;
                    self.gliding = Some(glide);
                }
            }
        }
        let top = self.top().clamp(0., self.max_scroll);
        let rearranged = std::mem::take(&mut self.rearranged);
        let rise = if layout.mode == Mode::Table { 6. } else { 18. };
        let mut order: Vec<(i64, usize)> = Vec::new();
        for line in &self.rows.lines[self.rows.visible(top, top + self.view_h)] {
            let Kind::Cards(items) = &line.kind else { continue };
            for (col, item) in items.clone().enumerate() {
                let index = l.groups[line.group].items[item];
                let a = l.at(index);
                let (x, y) = (layout.x(col), line.top);
                let watched = EpisodeBar::new(a, style.now).watched;
                let card = self.cards.entry(a.id).or_insert_with(|| {
                    let appear = Card {
                        x: Spring::at(x),
                        y: Spring::at(y),
                        opacity: Spring::at(1.),
                        hover: Spring::at(0.),
                        watched: Spring::at(watched),
                        delay: 0.,
                        leaving: false,
                    };
                    if !rearranged {
                        return appear;
                    }
                    // A wave from the top left
                    let down = (y + layout.card_h - top).max(0.) / (layout.card_h + layout.gap);
                    Card {
                        y: Spring::from_to(y + rise, y),
                        opacity: Spring::from_to(0., 1.),
                        delay: (0.02 * (down.floor() + col as f32)).min(0.16),
                        ..appear
                    }
                });
                if std::mem::take(&mut card.leaving) {
                    card.opacity.to(1.);
                }
                if rearranged || !card.x.resting() || !card.y.resting() {
                    card.x.to(x);
                    card.y.to(y);
                } else {
                    card.x.snap(x);
                    card.y.snap(y);
                }
                card.watched.to(watched);
                card.hover.to(if self.hovered == Some(a.id) { 1. } else { 0. });
                order.push((a.id, index));
            }
        }

        let kept: HashSet<i64> = order.iter().map(|(id, _)| *id).collect();
        self.cards.retain(|id, card| {
            if !kept.contains(id) && !card.leaving {
                // Scrolled away, or gone from the list
                if !rearranged || l.get(*id).is_none() {
                    return false;
                }
                card.leaving = true;
                card.delay = 0.;
                card.opacity.to(0.);
                card.hover.to(0.);
                // Stops where it is
                let (x, y) = (card.x.get(), card.y.get());
                card.x.to(x);
                card.y.to(y);
            }
            if card.delay > 0. {
                card.delay -= dt;
                moving = true;
                return true;
            }
            let x = card.x.step(&REFLOW, dt, 0.1);
            let y = card.y.step(&REFLOW, dt, 0.1);
            let opacity = card.opacity.step(&FADE, dt, 0.004);
            let hover = card.hover.step(&FADE, dt, 0.004);
            let watched = card.watched.step(&SETTLE, dt, 0.001);
            moving |= x | y | opacity | hover | watched;
            !(card.leaving && !opacity)
        });

        // Under the others: the cards leaving; over them: the one under the pointer
        let mut drawn: Vec<(i64, usize)> = self
            .cards
            .iter()
            .filter(|(_, card)| card.leaving)
            .filter_map(|(id, _)| Some((*id, l.index_of(*id)?)))
            .collect();
        drawn.sort_unstable();
        if let Some(at) = self.hovered.and_then(|h| order.iter().position(|(id, _)| *id == h)) {
            let over = order.remove(at);
            order.push(over);
        }
        drawn.extend(order);
        (drawn, moving)
    }

    fn headings(&self, cx: &App) -> Vec<gpui::Div> {
        let l = store::list(cx);
        let top = self.top();
        let visible = self.rows.visible(top, top + self.view_h);
        self.rows.lines[visible]
            .iter()
            .filter(|line| line.kind == Kind::Heading)
            .filter_map(|line| {
                let group = &l.groups[line.group];
                let status = group.status?;
                Some(
                    div()
                        .absolute()
                        .left(px(PAD))
                        .right(px(PAD))
                        .top(px(line.top))
                        .h(px(line.height))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon(anime_menu::status_icon(status)).size(px(14.)).text_color(status_badge(status.id()).0))
                        .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).child(status.label()))
                        .child(
                            div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child(group.items.len().to_string()),
                        )
                        .child(div().flex_1().h(px(1.)).bg(c(BORDER_SUBTLE))),
                )
            })
            .collect()
    }

    fn card(
        &self,
        id: i64,
        index: usize,
        cover: Cover,
        style: &Style,
        columns: &[(Column, f32)],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = self.layout.unwrap_or(Layout::new(Mode::Grid, 800., 220.));
        let l = store::list(cx);
        let a = l.at(index);
        let m = &self.cards[&id];
        let selected = l.selection.contains(id);
        let hover = m.hover.get().clamp(0., 1.);
        let face = Face { a, cover, selected, hover, watched: m.watched.get(), style };
        let odd = ((m.y.target() / layout.card_h) as usize) % 2 == 1;
        let lift = if layout.mode == Mode::Grid { -3. * hover } else { 0. };
        let spoken = cards::spoken(a, style);
        let face = match layout.mode {
            Mode::Grid => cards::poster(face, &layout),
            Mode::Compact => cards::compact(face, &layout),
            Mode::Table => cards::row(face, columns, odd, move |event, window, cx| {
                popup::open(event.position + point(px(-8.), px(14.)), window, cx, move |menu, _, cx| {
                    anime_menu::scores(&[id], menu, cx)
                });
            }),
        };
        let view = cx.entity();
        // The lift moves the face only: the box the pointer is tested against stays, or a pointer on the
        // bottom edge would make it flicker
        div()
            .id(("card", id as u64))
            .role(gpui::Role::ListBoxOption)
            .aria_label(spoken)
            .aria_selected(selected)
            .absolute()
            .left(px(m.x.get()))
            .top(px(m.y.get()))
            .w(px(layout.card_w))
            .h(px(layout.card_h))
            .opacity(m.opacity.get().clamp(0., 1.))
            .cursor_pointer()
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over {
                    this.hovered = Some(id);
                } else if this.hovered == Some(id) {
                    this.hovered = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, event, window, cx| {
                cx.stop_propagation();
                this.click(id, event, window, cx)
            }))
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_aux_click(cx.listener(move |_, event: &ClickEvent, _, cx| {
                if event.is_middle_click() {
                    actions::play_next(id, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.menu(id, event.position, window, cx);
                }),
            )
            .on_drag(DragAnime, move |_, grabbed, _, cx| {
                let ids = view.update(cx, |this, cx| this.drag(id, cx));
                let covers = view.read(cx).covers.clone();
                cx.new(|_| Ghost::new(ids, grabbed, covers))
            })
            .child(div().absolute().top(px(lift)).left_0().size_full().child(face))
    }

    /// What is said when nothing is shown.
    fn nothing(&self, cx: &App) -> Option<gpui::AnyElement> {
        let l = store::list(cx);
        if l.shown_count() > 0 {
            return None;
        }
        if !l.loaded {
            return Some(div().into_any_element());
        }
        let view = &l.view;
        let el = if l.all().is_empty() {
            let s = session(cx);
            if s.signed_in() {
                empty("library", "Your list is empty", "Anime you add on your tracker show up here after a sync.")
            } else {
                empty("library", "No list yet", "Sign in to load your list.")
            }
        } else if !view.search.trim().is_empty() {
            let hint = if view.filters.is_empty() {
                "No match on any of your lists."
            } else {
                "Your filters also apply to searches."
            };
            empty("search-x", format!("Nothing found for “{}”", view.search.trim()), hint)
        } else if !view.filters.is_empty() {
            empty("list-filter", "Nothing matches the filters", "Remove a filter to see more.")
        } else {
            let name = match &view.scope {
                Scope::Status(status) => status.label().to_string(),
                Scope::All => "this list".into(),
                Scope::Custom(name) => name.clone(),
            };
            empty("inbox", format!("Nothing in {name}"), "Drag anime here or use the right-click menu.")
        };
        Some(el.into_any_element())
    }
}

impl Focusable for ListView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ListView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::dev::probe::grid_rendered();
        let width = crate::app::shell::page_width(window, cx);
        let measured = dp(self.scroll.bounds().size.height);
        self.view_h = if measured > 1. { measured } else { dp(window.viewport_size().height) - 140. };
        self.update_rows(width, cx);
        let mut dt = self.clock.tick();
        if cx.reduce_motion() {
            dt = 10.;
        }
        if self.dragging.is_some() && !cx.has_active_drag() {
            self.dragging = None;
        }
        let style = Style::now(cx);
        let (order, mut moving) = self.arrange(&style, dt, cx);
        let top = self.top().max(0.);
        if store::nav(cx).scroll != top {
            store::nav_entity(cx).update(cx, |nav, _| nav.scroll = top);
        }

        let layout = self.layout.unwrap_or(Layout::new(Mode::Grid, width, 220.));
        let columns =
            if layout.mode == Mode::Table { store::prefs(cx).columns.layout(layout.card_w) } else { Vec::new() };
        let large = layout.mode == Mode::Grid;
        let mut drawn = Vec::with_capacity(order.len());
        for (id, index) in order {
            let url = optimized_cover_url(&store::list(cx).at(index).cover_image, large);
            let mut cover = self.covers.update(cx, |covers, cx| covers.cover(&url, window, cx));
            if let Some(landing) = self.landing.as_ref().filter(|l| l.id == id) {
                landing.to.set(self.cover_of(id).filter(nav::Spot::seen));
                cover.image = None;
            }
            moving |= cover.image.is_some() && cover.alpha < 1.;
            drawn.push(self.card(id, index, cover, &style, &columns, cx).into_any_element());
        }
        if moving {
            window.request_animation_frame();
        } else {
            self.clock.stop();
        }
        let count = store::list(cx).shown_count();
        div()
            .id("list")
            .key_context("List")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            // Beside the cards: nothing selected
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
                if !store::list(cx).selection.is_empty() {
                    list::select(cx, |s| s.clear());
                }
            }))
            .when(layout.mode == Mode::Table && count > 0, |el| el.child(table::header(&columns, cx)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .children(self.nothing(cx).map(|el| div().absolute().inset_0().child(el)))
                    .child(
                        div()
                            .id("list-scroll")
                            .role(gpui::Role::ListBox)
                            .aria_label("Anime")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                div()
                                    .id("list-content")
                                    .relative()
                                    .w_full()
                                    .h(px(self.rows.height.max(1.)))
                                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| this.wheel(e, cx)))
                                    .children(self.headings(cx))
                                    .children(drawn),
                            ),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
            .children(selection_bar(cx))
            .children(self.dragging.as_ref().filter(|d| d.held()).map(|d| (d.ids.clone(), d.armed())).map(|(ids, armed)| board::board(ids, armed, cx)))
    }
}

/// With several selected: how many, and what can be done with them.
fn selection_bar(cx: &mut Context<ListView>) -> Option<impl IntoElement> {
    let ids = store::list(cx).selection.ids().to_vec();
    if ids.len() < 2 {
        return None;
    }
    let text = list::selection_summary(&ids, cx);
    Some(
        div().absolute().bottom(px(GAP)).left_0().right_0().flex().justify_center().child(
            div()
                .id("selection-bar")
                .occlude()
                .flex()
                .items_center()
                .gap(px(10.))
                .pl(px(16.))
                .pr(px(6.))
                .h(px(40.))
                .rounded(px(20.))
                .bg(c(BG_ELEVATED))
                .border_1()
                .border_color(ca(ACCENT, 0.5))
                .shadow_lg()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
                .child(
                    pill("selection-actions", "Actions", true)
                        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                            cx.stop_propagation();
                            let ids = ids.clone();
                            popup::open(event.position, window, cx, move |menu, window, cx| {
                                anime_menu::build(ids.clone(), menu, window, cx)
                            });
                        }),
                )
                .child(pill("selection-clear", "Deselect", false).on_click(|_, _, cx| {
                    cx.stop_propagation();
                    list::select(cx, |s| s.clear())
                })),
        ),
    )
}

fn pill(id: &'static str, label: &'static str, strong: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .px(px(12.))
        .h(px(28.))
        .flex()
        .items_center()
        .rounded(px(14.))
        .cursor_pointer()
        .map(|el| {
            if strong {
                el.bg(c(ACCENT)).text_color(c(ON_ACCENT)).hover(|s| s.bg(c(ACCENT_HOVER)))
            } else {
                el.text_color(c(TEXT_SECONDARY)).hover(|s| s.bg(c(BG_TERTIARY)).text_color(c(TEXT_PRIMARY)))
            }
        })
        .child(label)
}

/// Changes how the list looks, as the toolbar's buttons and Alt+Q / W / E do.
pub fn set_mode(mode: Mode, cx: &mut App) {
    if self::mode(cx) != mode {
        session::change_settings(cx, move |s| s.view_mode = mode.id().into());
    }
}

/// Sorts again after the sort's preferences changed.
pub fn refresh(cx: &mut App) {
    store::list_entity(cx).update(cx, |l, cx| l.refresh(cx));
    store::nav_entity(cx).update(cx, |nav, cx| {
        nav.scroll_to = Some(0.);
        cx.notify();
    });
}
