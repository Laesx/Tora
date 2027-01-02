//! A field of cards for anime that may not be on the list: the Seasons and Search tabs. Virtualized like the
//! anime list, with the same selection, keys and menu.

mod cards;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    div, point, prelude::*, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    MouseButton, Pixels, Point, Window,
};
use tora_core::trackers::SeasonalAnime;

use crate::app::keymap::*;
use crate::features::anime_menu;
use crate::model::navigation::Tab;
use crate::model::rows::{scroll_into, Kind, Layout, Mode, Rows, PAD};
use crate::model::season_list::{Part, Section, Tags};
use crate::model::selection::{Move, Selection};
use crate::model::status::Status;
use crate::store::{self, list, nav, session, Store};
use crate::ui::covers::{self, optimized_cover_url, CoverCache};
use crate::ui::motion::{Clock, Spring, FADE};
use crate::ui::popup;
use crate::ui::scroller::{self, Scroller, Scrolls};
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::icon;

/// Room for the synopsis and two rows of tags
const EXTENDED_HEIGHT: f32 = 340.;

/// Large cards: two in a row as soon as both have room for their text and buttons, a third only when all
/// three are wide.
fn extended(width: f32) -> Layout {
    let two = Layout::cards(width, 500., EXTENDED_HEIGHT);
    if two.cols <= 2 { two } else { Layout::cards(width, 640., EXTENDED_HEIGHT) }
}

/// The cover of a large card, by the card's width.
fn extended_cover(card_w: f32) -> f32 {
    (card_w * 0.34).clamp(190., 234.)
}

pub enum FieldEvent {
    /// A genre or tag on a card was clicked
    Tag(String),
    /// Put these aside, or bring them back
    NotInterested(Vec<i64>, bool),
    /// An arrow key with nothing selected: the season before or after
    Turn(i32),
}

pub struct Field {
    /// A cover flying back here from its page: its card waits for it
    landing: Option<nav::Landing>,
    tab: Tab,
    focus: FocusHandle,
    covers: Entity<CoverCache>,
    scroller: Scroller,
    items: Rc<Vec<SeasonalAnime>>,
    places: HashMap<i64, usize>,
    sections: Vec<Section>,
    open: HashSet<Part>,
    closed: HashSet<Part>,
    extended: bool,
    rows: Rows,
    layout: Option<Layout>,
    pub selection: Selection,
    hovers: HashMap<i64, Spring>,
    hovered: Option<i64>,
    clock: Clock,
    tags: Tags,
    /// "Not interested" is offered (Seasons)
    triage: bool,
    aside: HashSet<i64>,
    /// The shown ones are about to be replaced
    pub dim: bool,
}

impl EventEmitter<FieldEvent> for Field {}

impl Scrolls for Field {
    fn scroller(&mut self) -> &mut Scroller {
        &mut self.scroller
    }
}

/// What a field shows.
pub struct Shown {
    pub items: Rc<Vec<SeasonalAnime>>,
    pub sections: Vec<Section>,
    pub extended: bool,
    pub tags: Tags,
    pub aside: HashSet<i64>,
}

impl Field {
    pub fn new(tab: Tab, triage: bool, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::List, Store::Session, Store::Prefs], cx);
        cx.observe(&store::nav_entity(cx), |this, nav, cx| {
            let landing = nav.read(cx).landing.clone();
            if this.landing.is_some() || landing.is_some() {
                this.landing = landing;
                cx.notify();
            }
        })
        .detach();
        Self {
            landing: None,
            tab,
            focus: cx.focus_handle(),
            covers: covers::shared(cx),
            scroller: Scroller::default(),
            items: Rc::default(),
            places: HashMap::new(),
            sections: Vec::new(),
            open: HashSet::new(),
            closed: HashSet::new(),
            extended: false,
            rows: Rows::default(),
            layout: None,
            selection: Selection::default(),
            hovers: HashMap::new(),
            hovered: None,
            clock: Clock::default(),
            tags: Tags::default(),
            triage,
            aside: HashSet::new(),
            dim: false,
        }
    }

    /// `fresh`: other anime than before (another season, another search).
    pub fn set(&mut self, shown: Shown, fresh: bool, cx: &mut Context<Self>) {
        let Shown { items, sections, extended, tags, aside } = shown;
        if !Rc::ptr_eq(&items, &self.items) {
            self.places = items.iter().enumerate().map(|(i, a)| (a.entry.id, i)).collect();
            self.items = items;
        }
        (self.sections, self.extended, self.tags, self.aside) = (sections, extended, tags, aside);
        self.layout = None;
        if fresh {
            self.selection.clear();
            self.open.clear();
            self.closed.clear();
            self.scroller.jump(0.);
        }
        let kept: HashSet<i64> = self.shown().into_iter().collect();
        self.selection.retain(|id| kept.contains(&id));
        cx.notify();
    }

    pub fn get(&self, id: i64) -> Option<&SeasonalAnime> {
        self.places.get(&id).map(|i| &self.items[*i])
    }

    fn is_open(&self, part: Part) -> bool {
        if part == Part::NotInterested { self.open.contains(&part) } else { !self.closed.contains(&part) }
    }

    fn toggle(&mut self, part: Part, cx: &mut Context<Self>) {
        let set = if part == Part::NotInterested { &mut self.open } else { &mut self.closed };
        if !set.remove(&part) {
            set.insert(part);
        }
        self.layout = None;
        cx.notify();
    }

    /// The anime that can be seen, in order.
    fn shown(&self) -> Vec<i64> {
        let open = self.sections.iter().filter(|s| self.is_open(s.part));
        open.flat_map(|s| &s.items).map(|i| self.items[*i].entry.id).collect()
    }

    fn card_rows(&self) -> Vec<Vec<i64>> {
        self.rows.cards(|g, i| self.items[self.sections[g].items[i]].entry.id)
    }

    fn bring(&mut self, id: i64) {
        let line = self.rows.line_of(|g, i| self.items[self.sections[g].items[i]].entry.id == id);
        if let Some(to) = line.and_then(|l| scroll_into(l, self.scroller.target(), self.scroller.view())) {
            self.scroller.glide_to(to);
        }
    }

    pub fn arrow(&mut self, to: Move, extend: bool, cx: &mut Context<Self>) {
        if self.selection.is_empty() && !extend {
            let turn = match to {
                Move::Left => -1,
                Move::Right => 1,
                _ => 0,
            };
            if turn != 0 && self.triage {
                return cx.emit(FieldEvent::Turn(turn));
            }
        }
        let rows = self.card_rows();
        if let Some(id) = self.selection.step(&rows, to, extend) {
            self.bring(id);
        }
        cx.notify();
    }

    fn click(&mut self, id: i64, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let m = event.modifiers();
        let toggle = m.secondary(cx);
        if event.click_count() >= 2 && !m.shift {
            self.selection.only(id);
            return self.open_anime(id, toggle, cx);
        }
        let shown = self.shown();
        self.selection.click(&shown, id, toggle, m.shift);
        cx.notify();
    }

    /// Its cover glides from the card into its page.
    fn open_anime(&mut self, id: i64, other: bool, cx: &mut Context<Self>) {
        match self.cover_of(id).zip(self.get(id)) {
            Some((spot, a)) => {
                let image = self.covers.read(cx).ready(&optimized_cover_url(&a.entry.cover_image, true));
                nav::open_anime_from(nav::Glide { id, from: spot.cover, image }, other, cx)
            }
            None => nav::open_anime(id, other, cx),
        }
    }

    /// Where the cover of an anime's card is on screen.
    fn cover_of(&self, id: i64) -> Option<nav::Spot> {
        let (layout, line) = self.layout.zip(self.rows.line_of(|g, i| self.items[self.sections[g].items[i]].entry.id == id))?;
        let Kind::Cards(items) = &line.kind else { return None };
        let col = items.clone().position(|i| self.items[self.sections[line.group].items[i]].entry.id == id)?;
        let (w, h) = if self.extended { (extended_cover(layout.card_w), EXTENDED_HEIGHT - 2.) } else { (layout.card_w - 2., layout.cover_h) };
        let within = self.scroller.handle.bounds();
        let at = within.origin + self.scroller.handle.offset() + point(px(layout.x(col) + 1.), px(line.top + 1.));
        let cover = gpui::Bounds::new(at, gpui::size(px(w), px(h)));
        Some(nav::Spot { cover, corners: cards::corners(self.extended), within })
    }

    fn open_selected(&mut self, other: bool, cx: &mut Context<Self>) {
        if other && nav::close_other(cx) {
            return;
        }
        if let Some(id) = self.selection.cursor() {
            self.open_anime(id, other, cx);
        }
    }

    /// The selected ones that aren't on the list.
    fn new_ones(&self, cx: &App) -> Vec<i64> {
        let list = store::list(cx);
        self.selection.ids().iter().copied().filter(|id| list.get(*id).is_none()).collect()
    }

    /// After a key dealt with the selection: on to the next anime.
    fn advance(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown();
        let last = shown.iter().rposition(|id| self.selection.contains(*id));
        match last.and_then(|i| shown.get(i + 1)) {
            Some(next) => {
                self.selection.only(*next);
                self.bring(*next);
            }
            None => self.selection.clear(),
        }
        cx.notify();
    }

    fn add(&mut self, status: Status, cx: &mut Context<Self>) {
        let ids = self.new_ones(cx);
        if ids.is_empty() {
            return;
        }
        self.advance(cx);
        list::add_many(ids, status, cx);
    }

    fn put_aside(&mut self, cx: &mut Context<Self>) {
        let ids = self.new_ones(cx);
        if ids.is_empty() || !self.triage {
            return;
        }
        // Undo only when there is nothing left to put aside
        let aside = !ids.iter().all(|id| self.aside.contains(id));
        self.advance(cx);
        cx.emit(FieldEvent::NotInterested(ids, aside));
    }

    /// Esc: true when something was selected.
    pub fn deselect(&mut self, cx: &mut Context<Self>) -> bool {
        let some = !self.selection.is_empty();
        self.selection.clear();
        cx.notify();
        some
    }

    fn menu(&mut self, id: i64, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if !self.selection.contains(id) {
            self.selection.only(id);
            cx.notify();
        }
        let titles = session(cx).titles();
        let mut ids = Vec::new();
        for id in self.selection.ids() {
            if let Some(a) = self.get(*id) {
                ids.push((*id, titles.title(&a.entry).to_string()));
            }
        }
        let new = self.new_ones(cx);
        let aside = (self.triage && !new.is_empty()).then(|| !new.iter().all(|id| self.aside.contains(id)));
        let view = cx.entity();
        popup::open(at, window, cx, move |menu, window, cx| {
            let view = view.clone();
            let new = new.clone();
            let put = aside.map(|aside| {
                let act = move |cx: &mut App| {
                    let new = new.clone();
                    view.update(cx, |_, cx| cx.emit(FieldEvent::NotInterested(new, aside)));
                };
                (aside, Rc::new(act) as Rc<dyn Fn(&mut App)>)
            });
            anime_menu::build_mixed(ids.clone(), put, menu, window, cx)
        });
    }

    fn update_rows(&mut self, width: f32, cx: &App) {
        let layout = if self.extended {
            extended(width)
        } else {
            Layout::new(Mode::Grid, width, store::prefs(cx).poster)
        };
        if self.layout != Some(layout) {
            let parts = self.sections.iter().map(|s| (s.part != Part::All, if self.is_open(s.part) { s.items.len() } else { 0 }));
            self.rows = Rows::parts(parts, &layout);
            self.layout = Some(layout);
        }
    }

    fn heading(&self, section: &Section, top: f32, height: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let part = section.part;
        let (name, color) = match part {
            Part::Status(status) => (anime_menu::status_icon(status), status_badge(status.id()).0),
            Part::NotInterested => ("eye-off", c(TEXT_MUTED)),
            _ => ("sparkles", c(ACCENT)),
        };
        let open = self.is_open(part);
        div()
            .id(("part", section.items[0]))
            .role(gpui::Role::Button)
            .aria_label(part.label())
            .aria_expanded(open)
            .absolute()
            .left(px(PAD))
            .right(px(PAD))
            .top(px(top))
            .h(px(height))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .child(icon(if open { "chevron-down" } else { "chevron-right" }).size(px(13.)).text_color(c(TEXT_MUTED)))
            .child(icon(name).size(px(14.)).text_color(color))
            .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).child(part.label()))
            .child(div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child(section.items.len().to_string()))
            .child(div().flex_1().h(px(1.)).bg(c(BORDER_SUBTLE)))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle(part, cx)
            }))
    }

    fn step_hovers(&mut self, cx: &App) -> bool {
        let mut dt = self.clock.tick();
        if cx.reduce_motion() {
            dt = 10.;
        }
        let hovered = self.hovered;
        if let Some(id) = hovered {
            self.hovers.entry(id).or_insert(Spring::at(0.));
        }
        let mut moving = false;
        self.hovers.retain(|id, spring| {
            let on = hovered == Some(*id);
            spring.to(if on { 1. } else { 0. });
            let moves = spring.step(&FADE, dt, 0.004);
            moving |= moves;
            on || moves
        });
        if !moving {
            self.clock.stop();
        }
        moving
    }
}

impl Focusable for Field {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = crate::app::shell::page_width(window, cx);
        self.update_rows(width, cx);
        self.scroller.frame(Some(self.tab), window, cx);
        let mut moving = self.step_hovers(cx);
        let layout = self.layout.unwrap_or_else(|| extended(width));
        let top = self.scroller.top();
        let visible = self.rows.lines[self.rows.visible(top, top + self.scroller.view())].to_vec();

        let style = crate::features::watchlist::cards::Style::now(cx);
        let items = self.items.clone();
        let mut drawn = Vec::new();
        let mut over = None;
        for line in &visible {
            let section = &self.sections[line.group];
            let cards = match &line.kind {
                Kind::Heading => {
                    drawn.push(self.heading(section, line.top, line.height, cx).into_any_element());
                    continue;
                }
                Kind::Cards(cards) => cards.clone(),
            };
            let of_line: Vec<usize> = section.items[cards].to_vec();
            for (col, item) in of_line.into_iter().enumerate() {
                let a = &items[item];
                let url = optimized_cover_url(&a.entry.cover_image, true);
                let mut cover = self.covers.update(cx, |covers, cx| covers.cover(&url, window, cx));
                if let Some(landing) = self.landing.as_ref().filter(|l| l.id == a.entry.id) {
                    landing.to.set(self.cover_of(a.entry.id).filter(nav::Spot::seen));
                    cover.image = None;
                }
                moving |= cover.image.is_some() && cover.alpha < 1.;
                let at = point(layout.x(col), line.top);
                let card = self.card(a, cover, at, &layout, &style, cx).into_any_element();
                // Its shadow lies over the others
                if self.hovered == Some(a.entry.id) { over = Some(card) } else { drawn.push(card) }
            }
        }
        drawn.extend(over);
        if moving {
            window.request_animation_frame();
        }

        let content = div()
            .relative()
            .w_full()
            .h(px(self.rows.height.max(1.)))
            .when(self.dim, |el| el.opacity(0.45))
            .children(drawn);
        let page = scroller::page("field-scroll", &self.scroller.handle, content, cx);
        div()
            .id("field")
            .key_context(if self.triage { "List Browse" } else { "List" })
            .track_focus(&self.focus)
            .size_full()
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.deselect(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| this.open_selected(false, cx)))
            .on_action(cx.listener(|this, _: &OpenOther, _, cx| this.open_selected(true, cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                let shown = this.shown();
                this.selection.all(&shown);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &AddPlanning, _, cx| this.add(Status::Planning, cx)))
            .on_action(cx.listener(|this, _: &AddWatching, _, cx| this.add(Status::Current, cx)))
            .on_action(cx.listener(|this, _: &NotInterested, _, cx| this.put_aside(cx)))
            .on_action(cx.listener(|this, _: &MoveLeft, _, cx| this.arrow(Move::Left, false, cx)))
            .on_action(cx.listener(|this, _: &MoveRight, _, cx| this.arrow(Move::Right, false, cx)))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.arrow(Move::Up, false, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.arrow(Move::Down, false, cx)))
            .on_action(cx.listener(|this, _: &ExtendLeft, _, cx| this.arrow(Move::Left, true, cx)))
            .on_action(cx.listener(|this, _: &ExtendRight, _, cx| this.arrow(Move::Right, true, cx)))
            .on_action(cx.listener(|this, _: &ExtendUp, _, cx| this.arrow(Move::Up, true, cx)))
            .on_action(cx.listener(|this, _: &ExtendDown, _, cx| this.arrow(Move::Down, true, cx)))
            .child(page)
    }
}

/// The shared parts of both card styles.
impl Field {
    /// A card in its place, with what the pointer does to it.
    fn placed(&self, id: i64, at: Point<f32>, layout: &Layout, spoken: String, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id(("anime", id as u64))
            .role(gpui::Role::ListBoxOption)
            .aria_label(spoken)
            .aria_selected(self.selection.contains(id))
            .absolute()
            .left(px(at.x))
            .top(px(at.y))
            .w(px(layout.card_w))
            .h(px(layout.card_h))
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
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.menu(id, event.position, window, cx);
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_cards_are_two_in_a_row_until_three_are_wide() {
        let cols = |width: f32| extended(width).cols;
        assert_eq!((cols(900.), cols(1100.), cols(1496.), cols(1900.)), (1, 2, 2, 2));
        assert_eq!(cols(2300.), 3);
        for width in [1100., 1496., 2300.] {
            assert!(extended(width).card_w >= 500.);
        }
    }
}
