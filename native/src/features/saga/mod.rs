//! The saga: an anime's franchise as a board that pans and zooms, in story or release order.
//!
//! GPUI can't scale a group of elements the way CSS `transform: scale()` does. Laying every card out again
//! as elements at each zoom step would work, but shaping the text at every font size is the slow part. So
//! the board is one `canvas` that paints everything itself (`paint.rs`): text is shaped once, at 100 %, and
//! its glyphs are placed at scaled positions with a scaled font size.
//!
//! Glyph pictures are made per font size and GPUI keeps them until the window's scale changes, so font
//! sizes are rounded: to 7 % steps while the zoom moves (14 % while it moves fast), to a quarter pixel once it
//! rests. Text too small to read is drawn as bars, or not at all.

mod layout;
mod paint;
mod words;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    canvas, div, prelude::*, px, App, Bounds, Context, CursorStyle, Entity, FocusHandle, Focusable, FontWeight,
    Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, Stateful, Window,
};
use gpui_component::spinner::Spinner;
use tora_core::sync::{SagaGraph, SagaLinkKind, SagaRequest};
use tora_core::trackers::MediaRelation;

pub use layout::Order;

use self::layout::{edge_key, layout, Layout, Role, Seg, CARD_H, CARD_W, MORE_H};
use self::paint::{links_pill, CardPicture, Line, PathPicture, Picture, Shaper, FONT_STEP};
use crate::features::anime_menu;
use crate::features::detail::related::source_chips;
use crate::features::media_card::title_of;
use crate::model::anime::enum_label;
use crate::model::status::{status_label, Status};
use crate::store::{self, nav, prefs, session, Store};
use crate::ui::covers::{self, optimized_cover_url, CoverCache};
use crate::ui::motion::{Clock, Spring, FADE, FOLLOW, REFLOW, SHEET};
use crate::ui::popup;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, icon_button, segmented, text_button, tip};

const MIN_SCALE: f32 = 0.2;
const MAX_SCALE: f32 = 2.;
/// Below this the board opens at 100 % on the anime instead of fitting the window
const FIT_THRESHOLD: f32 = 0.75;
/// Walks that stopped at the engine's request limit go on by themselves this often, then on request
const AUTO_CONTINUE: u32 = 2;

/// What a card shows, shaped once.
struct Face {
    label: Option<Line>,
    title: Vec<Line>,
    /// Status chip: text, background, text color
    chip: Option<(Line, Hsla, Hsla)>,
    facts: Line,
    cover: String,
    on_list: bool,
    /// Its own links weren't read
    end: bool,
}

struct CardState {
    x: Spring,
    y: Spring,
    /// 0 not there yet, 1 there
    shown: Spring,
    delay: f32,
    hover: Spring,
    /// 1: faded because another anime is hovered
    dim: Spring,
}

struct Board {
    graph: Rc<SagaGraph>,
    layout: Layout,
    /// The columns shown in full
    expanded: HashSet<i64>,
    /// The window's shape the layout was made for; 0: lay it out again
    aspect: f32,
    /// Empty: shape them again
    faces: HashMap<i64, Face>,
    cards: HashMap<i64, CardState>,
    /// Opacity of each of `layout.paths`
    lines: Vec<Spring>,
    linked: HashMap<i64, HashSet<i64>>,
    badges: HashMap<usize, Line>,
    headings: Vec<(f32, Line)>,
    years: Vec<(f32, f32, Line)>,
    more: Vec<Line>,
    here: Option<Line>,
    links: Option<Line>,
    /// The view was placed on the board
    placed: bool,
}

struct Drag {
    from: Point<Pixels>,
    view: (f32, f32),
    moved: bool,
    last: (Point<Pixels>, Instant),
    speed: (f32, f32),
}

pub struct SagaView {
    /// The anime it was opened from
    root: i64,
    shown: bool,
    /// The account the graph belongs to
    epoch: u64,
    board: Option<Board>,
    loading: bool,
    error: Option<String>,
    /// End boxes whose links were asked for
    expand: Vec<i64>,
    /// Stays under the pointer when the next graph arrives
    anchor: Option<i64>,
    continued: u32,
    /// The newest request: older answers are dropped
    ticket: u64,
    /// The user moved the board: it isn't placed again
    touched: bool,
    /// The order and the hidden formats the board was laid out with
    arranged: (Order, Vec<String>),
    legend: bool,
    x: Spring,
    y: Spring,
    scale: Spring,
    hovered: Option<i64>,
    drag: Option<Drag>,
    /// Where the board was last painted
    bounds: Rc<Cell<Bounds<Pixels>>>,
    clock: Clock,
    covers: Entity<CoverCache>,
    focus: FocusHandle,
}

impl SagaView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Another status, title language or theme: the cards' words are shaped again
        store::follow(&[Store::List, Store::Session], cx);
        cx.observe(&store::list_entity(cx), |this, _, _| this.reshape()).detach();
        cx.observe(&store::session_entity(cx), |this, _, _| this.reshape()).detach();
        cx.observe(&store::prefs_entity(cx), |this, _, cx| {
            this.reshape();
            cx.notify();
        })
        .detach();
        Self {
            root: 0,
            shown: false,
            epoch: 0,
            board: None,
            loading: false,
            error: None,
            expand: Vec::new(),
            anchor: None,
            continued: 0,
            ticket: 0,
            touched: false,
            arranged: Default::default(),
            legend: false,
            x: Spring::at(0.),
            y: Spring::at(0.),
            scale: Spring::at(1.),
            hovered: None,
            drag: None,
            bounds: Rc::default(),
            clock: Clock::default(),
            covers: covers::shared(cx),
            focus: cx.focus_handle(),
        }
    }

    pub fn show(&mut self, root: i64, cx: &mut Context<Self>) {
        let epoch = store::core(cx).db.account_epoch();
        if self.shown && self.root == root && self.epoch == epoch {
            return;
        }
        // The last saga, seen from another of its anime, shows at once
        let known = self.board.take().map(|b| b.graph).filter(|g| {
            self.epoch == epoch && g.nodes.iter().any(|n| n.walked && n.media.id == root)
        });
        (self.root, self.epoch, self.shown) = (root, epoch, true);
        self.expand.clear();
        self.continued = 0;
        self.touched = false;
        self.hovered = None;
        self.drag = None;
        self.legend = false;
        if let Some(graph) = known {
            self.take(graph, cx);
        }
        self.load(false, cx);
    }

    pub fn leave(&mut self) {
        self.shown = false;
        self.ticket += 1;
        self.loading = false;
    }

    /// Asks the engine, which reads what is stored and fetches only what is missing or old.
    fn load(&mut self, refresh: bool, cx: &mut Context<Self>) {
        self.ticket += 1;
        self.loading = true;
        self.error = None;
        let (root, ticket) = (self.root, self.ticket);
        let request = SagaRequest { expand: self.expand.clone(), refresh };
        let this = cx.weak_entity();
        store::run(cx, move |core| async move { core.sync.saga(root, request).await }, move |result, cx| {
            let _ = this.update(cx, |this, cx| {
                if this.ticket != ticket {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(graph) => {
                        let more = graph.more;
                        this.take(Rc::new(graph), cx);
                        if more && this.continued < AUTO_CONTINUE {
                            this.continued += 1;
                            this.load(false, cx);
                        }
                    }
                    Err(e) => {
                        log::warn!(target: "app", "saga of {root}: {e}");
                        this.error = Some(e);
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn again(&mut self, refresh: bool, cx: &mut Context<Self>) {
        self.continued = 0;
        self.load(refresh, cx);
    }

    /// Shows a graph; cards that were there already slide to their new places.
    fn take(&mut self, graph: Rc<SagaGraph>, cx: &mut Context<Self>) {
        let mut linked: HashMap<i64, HashSet<i64>> = HashMap::new();
        for e in &graph.edges {
            linked.entry(e.a).or_default().insert(e.b);
            linked.entry(e.b).or_default().insert(e.a);
        }
        let before = self.board.take();
        let (expanded, cards, placed) =
            before.map_or_else(Default::default, |b| (b.expanded, b.cards, b.placed && self.touched));
        self.board = Some(Board {
            graph,
            layout: Layout { cards: vec![], more: vec![], paths: vec![], blocks: vec![], years: vec![], width: 1., height: 1. },
            expanded,
            aspect: 0.,
            faces: HashMap::new(),
            cards,
            lines: vec![],
            linked,
            badges: HashMap::new(),
            headings: vec![],
            years: vec![],
            more: vec![],
            here: None,
            links: None,
            placed,
        });
        cx.notify();
    }

    fn reshape(&mut self) {
        if let Some(b) = &mut self.board {
            b.faces.clear();
            b.aspect = 0.;
        }
    }

    fn graph(&self) -> Option<&Rc<SagaGraph>> {
        self.board.as_ref().map(|b| &b.graph)
    }

    fn media(&self, id: i64) -> Option<&MediaRelation> {
        self.graph()?.nodes.iter().find(|n| n.media.id == id).map(|n| &n.media)
    }

    // ---------------------------------------------------------------------------------------------
    // View: pan and zoom, kept near the board

    fn window_size(&self) -> (f32, f32) {
        let s = self.bounds.get().size;
        (f32::from(s.width).max(1.), f32::from(s.height).max(1.))
    }

    fn min_scale(&self) -> f32 {
        let (w, h) = self.window_size();
        self.board.as_ref().map_or(MIN_SCALE, |b| {
            ((w / b.layout.width).min(h / b.layout.height) * 0.8).max(MIN_SCALE).min(1.)
        })
    }

    fn go(&mut self, x: f32, y: f32, scale: f32) {
        let Some(b) = &self.board else { return };
        let (w, h) = self.window_size();
        let axis = |pos: f32, board: f32, window: f32| {
            let slack = (window * 0.25).min(board * 0.5);
            let low = (window - board).min(0.) - slack;
            let high = (window - board).max(0.) + slack;
            pos.max(low).min(high)
        };
        self.x.to(axis(x, b.layout.width * scale, w));
        self.y.to(axis(y, b.layout.height * scale, h));
        self.scale.to(scale);
    }

    fn jump(&mut self) {
        for s in [&mut self.x, &mut self.y, &mut self.scale] {
            s.snap(s.target());
        }
    }

    /// Zooms by `factor` around a point of the board's area.
    fn zoom_at(&mut self, factor: f32, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let (w, h) = self.window_size();
        let (cx0, cy0) = at.unwrap_or((w / 2., h / 2.));
        let from = self.scale.target();
        let scale = (from * factor).clamp(self.min_scale(), MAX_SCALE);
        let k = scale / from;
        self.go(cx0 - (cx0 - self.x.target()) * k, cy0 - (cy0 - self.y.target()) * k, scale);
        cx.notify();
    }

    fn pan_by(&mut self, dx: f32, dy: f32) {
        self.go(self.x.target() + dx, self.y.target() + dy, self.scale.target());
    }

    fn fit(&mut self, cx: &mut Context<Self>) {
        let Some(b) = &self.board else { return };
        let (w, h) = self.window_size();
        let scale = (w / b.layout.width).min(h / b.layout.height).clamp(MIN_SCALE, 1.);
        let (x, y) = ((w - b.layout.width * scale) / 2., ((h - b.layout.height * scale) / 2.).max(0.));
        self.go(x, y, scale);
        cx.notify();
    }

    fn center(&mut self, scale: f32, cx: &mut Context<Self>) {
        let Some(b) = &self.board else { return };
        let Some(card) = b.layout.cards.iter().find(|c| c.id == self.root) else { return };
        let (w, h) = self.window_size();
        let (x, y) = (w / 2. - (card.x + CARD_W / 2.) * scale, h / 2. - (card.y + CARD_H / 2.) * scale);
        self.go(x, y, scale);
        cx.notify();
    }

    fn local(&self, p: Point<Pixels>) -> (f32, f32) {
        let o = self.bounds.get().origin;
        (f32::from(p.x - o.x), f32::from(p.y - o.y))
    }

    fn board_point(&self, p: Point<Pixels>) -> (f32, f32) {
        let (x, y) = self.local(p);
        ((x - self.x.get()) / self.scale.get(), (y - self.y.get()) / self.scale.get())
    }

    fn card_at(&self, p: Point<Pixels>) -> Option<i64> {
        let (x, y) = self.board_point(p);
        let b = self.board.as_ref()?;
        b.layout.cards.iter().map(|c| c.id).find(|id| {
            b.cards.get(id).is_some_and(|c| {
                let (cx, cy) = (c.x.get(), c.y.get());
                x >= cx && x < cx + CARD_W && y >= cy && y < cy + CARD_H
            })
        })
    }

    /// The end box whose "Links" button is at `p`.
    fn links_at(&self, p: Point<Pixels>) -> Option<i64> {
        let (x, y) = self.board_point(p);
        let b = self.board.as_ref()?;
        let (left, top, w, h) = links_pill();
        b.layout.cards.iter().map(|c| c.id).find(|id| {
            let end = b.faces.get(id).is_some_and(|f| f.end);
            end && b.cards.get(id).is_some_and(|c| {
                let (x0, y0) = (c.x.get() + left, c.y.get() + top);
                x >= x0 && x < x0 + w && y >= y0 && y < y0 + h
            })
        })
    }

    /// A wheel zooms at the pointer, with Shift it pans sideways; two fingers on a trackpad pan both ways
    /// and zoom with Cmd / Ctrl (or a pinch).
    fn wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.touched = true;
        let zoom = e.modifiers.secondary(cx) || e.modifiers.control;
        let (dx, dy) = match e.delta {
            ScrollDelta::Lines(l) if e.modifiers.shift => ((if l.x == 0. { l.y } else { l.x }) * 100. / 3., 0.),
            ScrollDelta::Lines(l) if l.x.abs() > l.y.abs() => (l.x * 100. / 3., 0.),
            ScrollDelta::Lines(l) => return self.zoom_at((l.y * 0.05).exp(), Some(self.local(e.position)), cx),
            ScrollDelta::Pixels(p) if zoom => {
                return self.zoom_at((f32::from(p.y) * 0.004).exp(), Some(self.local(e.position)), cx)
            }
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
        };
        self.pan_by(dx, dy);
        if let ScrollDelta::Pixels(_) = e.delta {
            // The fingers glide by themselves
            self.jump();
        }
        cx.notify();
    }

    fn pinch(&mut self, e: &PinchEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.touched = true;
        self.zoom_at((1. + e.delta).max(0.2), Some(self.local(e.position)), cx);
        self.jump();
    }

    fn press(&mut self, e: &MouseDownEvent) {
        self.touched = true;
        self.x.snap(self.x.get());
        self.y.snap(self.y.get());
        self.scale.snap(self.scale.get());
        self.drag = Some(Drag {
            from: e.position,
            view: (self.x.get(), self.y.get()),
            moved: false,
            last: (e.position, Instant::now()),
            speed: (0., 0.),
        });
    }

    fn moved(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.drag {
            let (dx, dy) = (f32::from(e.position.x - d.from.x), f32::from(e.position.y - d.from.y));
            d.moved |= dx.abs() + dy.abs() > 4.;
            if d.moved {
                let now = Instant::now();
                let dt = (now - d.last.1).as_secs_f32();
                if dt > 0.004 {
                    let v = (f32::from(e.position.x - d.last.0.x) / dt, f32::from(e.position.y - d.last.0.y) / dt);
                    d.speed = (d.speed.0 * 0.6 + v.0 * 0.4, d.speed.1 * 0.6 + v.1 * 0.4);
                    d.last = (e.position, now);
                }
                let (x, y) = (d.view.0 + dx, d.view.1 + dy);
                self.go(x, y, self.scale.target());
                self.jump();
                cx.notify();
            }
            return;
        }
        let over = self.links_at(e.position).or_else(|| self.card_at(e.position));
        if over != self.hovered {
            self.hovered = over;
            cx.notify();
        }
    }

    fn release(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(d) = self.drag.take() else { return };
        if d.moved {
            // Thrown: glides on for a moment, unless the pointer had stopped
            if d.last.1.elapsed().as_secs_f32() < 0.06 {
                self.pan_by(d.speed.0 * 0.12, d.speed.1 * 0.12);
            }
            cx.notify();
            return;
        }
        if let Some(id) = self.links_at(e.position) {
            if !self.expand.contains(&id) {
                self.expand.push(id);
                self.anchor = Some(id);
                self.again(false, cx);
            }
            return;
        }
        if let Some(id) = self.card_at(e.position) {
            let other = e.modifiers.secondary(cx);
            return cx.defer(move |cx| nav::open_anime(id, other, cx));
        }
        let (x, y) = self.board_point(e.position);
        if let Some(b) = &mut self.board {
            let hit = b.layout.more.iter().find(|m| x >= m.x && x < m.x + CARD_W && y >= m.y && y < m.y + MORE_H);
            if let Some(head) = hit.map(|m| m.head) {
                if !b.expanded.remove(&head) {
                    b.expanded.insert(head);
                }
                b.aspect = 0.;
                self.anchor = Some(head);
                cx.notify();
            }
        }
    }

    fn menu(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.card_at(e.position) else { return };
        let title = self.media(id).map(|m| title_of(m, cx)).unwrap_or_default();
        popup::open(e.position, window, cx, move |menu, window, cx| {
            anime_menu::build_any(id, title.clone(), menu, window, cx)
        });
    }

    // ---------------------------------------------------------------------------------------------
    // Frame

    /// Lays the board out again when its order, formats, expanded columns or window shape changed.
    fn relayout(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (w, h) = self.window_size();
        if w < 10. {
            return;
        }
        let aspect = w / h;
        let (order, hidden) = {
            let p = store::prefs(cx);
            (p.saga_order, p.saga_hidden.clone())
        };
        let anchor = self.anchor.take().unwrap_or(self.root);
        let root = self.root;
        // Another order or other formats, with the whole board in view: it stays in view
        let arranged = (order, hidden.clone());
        let whole = self.board.as_ref().is_some_and(|b| {
            let s = self.scale.target();
            b.layout.width * s <= w + 2. && b.layout.height * s <= h + 2.
        });
        let refit = whole && self.arranged != arranged;
        self.arranged = arranged;
        let Some(b) = &mut self.board else { return };
        if (b.aspect - aspect).abs() < 0.001 {
            return;
        }
        let first = !b.placed;
        b.aspect = aspect;
        let before = b.cards.get(&anchor).map(|c| (c.x.get(), c.y.get()));
        let visible = |n: &tora_core::sync::SagaNode| {
            n.media.id == root || !hidden.iter().any(|f| f == n.media.format.as_deref().unwrap_or("UNKNOWN"))
        };
        b.layout = layout(&b.graph, order, aspect, &b.expanded, visible);
        let place = |id: i64| b.layout.cards.iter().find(|c| c.id == id).copied();
        let (from, anchored) = (place(root), place(anchor));
        let shown: HashSet<i64> = b.layout.cards.iter().map(|c| c.id).collect();
        b.cards.retain(|id, _| shown.contains(id));
        for card in &b.layout.cards {
            match b.cards.get_mut(&card.id) {
                Some(state) => {
                    state.x.to(card.x);
                    state.y.to(card.y);
                }
                None => {
                    // A wave out from the anime it was opened from
                    let far = from.map_or(0., |r| ((card.x - r.x).hypot(card.y - r.y)) / 4500.);
                    b.cards.insert(
                        card.id,
                        CardState {
                            x: Spring::at(card.x),
                            y: Spring::at(card.y),
                            shown: Spring::from_to(0., 1.),
                            delay: if first { 0.08 + far.min(0.35) } else { 0. },
                            hover: Spring::at(0.),
                            dim: Spring::at(0.),
                        },
                    );
                }
            }
        }
        // The lines are drawn where the cards will be: they fade in while the cards get there
        b.lines = b.layout.paths.iter().map(|_| Spring::at(0.)).collect();

        let shape = Shaper::new(window);
        if b.faces.is_empty() {
            b.faces = faces(&b.graph, &shape, cx);
            b.here = Some(shape.line("YOU ARE HERE", 9., FontWeight::BOLD));
            b.links = Some(shape.line("+ Links", 10., FontWeight::SEMIBOLD));
        }
        for card in &b.layout.cards {
            if let Some(n) = card.badge {
                b.badges.entry(n).or_insert_with(|| shape.line(&n.to_string(), 10., FontWeight::BOLD));
            }
        }
        let title = |id: i64| {
            b.graph.nodes.iter().find(|n| n.media.id == id).map_or(String::new(), |n| title_of(&n.media, cx))
        };
        let heading = |(line, y): &(usize, f32)| {
            let text = words::heading(&b.graph, *line, title).to_uppercase();
            (*y, shape.line(&text, 11., FontWeight::SEMIBOLD))
        };
        b.headings = b.layout.blocks.iter().map(heading).collect();
        b.years =
            b.layout.years.iter().map(|(x, y, n)| (*x, *y, shape.line(&n.to_string(), 11., FontWeight::BOLD))).collect();
        let more = |m: &layout::More| {
            let text = if m.count > 0 { format!("+{} more", m.count) } else { "Show fewer".into() };
            shape.line(&text, 11., FontWeight::SEMIBOLD)
        };
        b.more = b.layout.more.iter().map(more).collect();
        b.placed = true;

        if first {
            let fit = (w / b.layout.width).min(h / b.layout.height).min(1.);
            if fit >= FIT_THRESHOLD {
                self.fit(cx);
            } else {
                self.center(1., cx);
            }
            self.jump();
        } else if refit {
            self.fit(cx);
        } else {
            // What was looked at stays where it is, as far as the new board's limits allow
            let scale = self.scale.target().max(self.min_scale());
            let (dx, dy) = match (before, anchored) {
                (Some((x, y)), Some(now)) => ((x - now.x) * scale, (y - now.y) * scale),
                _ => (0., 0.),
            };
            self.go(self.x.target() + dx, self.y.target() + dy, scale);
        }
    }

    /// Advances everything by `dt`; true while something moves.
    fn step(&mut self, dt: f32) -> bool {
        let mut on = self.x.step(&FOLLOW, dt, 0.05);
        on |= self.y.step(&FOLLOW, dt, 0.05);
        on |= self.scale.step(&FOLLOW, dt, 0.0002);
        let hovered = if self.drag.is_some() { None } else { self.hovered };
        let Some(b) = &mut self.board else { return on };
        let related = hovered.and_then(|h| b.linked.get(&h));
        for (id, card) in &mut b.cards {
            if card.delay > 0. {
                card.delay -= dt;
                on = true;
                continue;
            }
            let near = hovered.is_none() || hovered == Some(*id) || related.is_some_and(|r| r.contains(id));
            card.dim.to(if near { 0. } else { 1. });
            card.hover.to(if hovered == Some(*id) { 1. } else { 0. });
            on |= card.x.step(&REFLOW, dt, 0.1);
            on |= card.y.step(&REFLOW, dt, 0.1);
            on |= card.shown.step(&FADE, dt, 0.004);
            on |= card.dim.step(&FADE, dt, 0.004);
            on |= card.hover.step(&FADE, dt, 0.004);
        }
        for (path, alpha) in b.layout.paths.iter().zip(&mut b.lines) {
            // Loose links only show for the hovered anime: there are too many to read otherwise
            let base = if path.role == Role::Link { 0. } else { 1. };
            let touches = hovered.is_some_and(|h| path.ids.0 == h || path.ids.1 == h);
            alpha.to(match hovered {
                None => base,
                Some(_) if touches => 1.,
                Some(_) => 0.1 * base,
            });
            on |= alpha.step(&SHEET, dt, 0.004);
        }
        on
    }

    /// Everything the canvas needs for this frame, in window pixels.
    fn picture(&mut self, grain: f32, window: &mut Window, cx: &mut Context<Self>) -> (Option<Picture>, bool) {
        let (w, h) = self.window_size();
        let (vx, vy, scale) = (self.x.get(), self.y.get(), self.scale.get());
        let (hovered, root) = (self.hovered, self.root);
        let covers = self.covers.clone();
        let Some(b) = &self.board else { return (None, false) };
        let mut fading = false;
        let visible = |x: f32, y: f32, cw: f32, ch: f32| {
            let (x, y) = (vx + x * scale, vy + y * scale);
            x < w + 20. && y < h + 20. && x + cw * scale > -20. && y + ch * scale > -20.
        };
        let mut cards = Vec::new();
        for card in &b.layout.cards {
            let (Some(state), Some(face)) = (b.cards.get(&card.id), b.faces.get(&card.id)) else { continue };
            let (x, y) = (state.x.get(), state.y.get());
            if state.shown.get() <= 0.01 || !visible(x, y, CARD_W, CARD_H) {
                continue;
            }
            let cover = covers.update(cx, |c, cx| c.cover(&face.cover, window, cx));
            fading |= cover.image.is_some() && cover.alpha < 1.;
            cards.push(CardPicture {
                x,
                y,
                shown: state.shown.get().clamp(0., 1.),
                hover: state.hover.get().clamp(0., 1.),
                dim: state.dim.get().clamp(0., 1.),
                cover: cover.image.map(|i| (i, cover.alpha)),
                label: face.label.clone(),
                title: face.title.clone(),
                chip: face.chip.clone(),
                facts: face.facts.clone(),
                on_list: face.on_list,
                root: card.id == root,
                badge: card.badge.and_then(|n| b.badges.get(&n).cloned()),
                over: hovered == Some(card.id),
                end: face.end,
                asking: self.expand.contains(&card.id),
            });
        }
        // The hovered card over its neighbours
        cards.sort_by_key(|c| c.over);
        let paths = b
            .layout
            .paths
            .iter()
            .zip(&b.lines)
            .filter(|(p, a)| {
                a.get() > 0.01 && {
                    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                    let mut take = |x: f32, y: f32| {
                        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                    };
                    for s in &p.segs {
                        match *s {
                            Seg::Move(x, y) | Seg::Line(x, y) => take(x, y),
                            Seg::Quad(c, e) => [c, e].iter().for_each(|p| take(p[0], p[1])),
                            Seg::Cubic(c, d, e) => [c, d, e].iter().for_each(|p| take(p[0], p[1])),
                        }
                    }
                    visible(x0, y0, x1 - x0, y1 - y0)
                }
            })
            .map(|(p, a)| PathPicture {
                segs: p.segs.clone(),
                kind: p.kind,
                arrow: p.role == Role::Snake,
                alpha: a.get().clamp(0., 1.),
            })
            .collect();
        let muted = c(TEXT_MUTED);
        let mut texts: Vec<(f32, f32, Line, Hsla)> = Vec::new();
        texts.extend(b.headings.iter().map(|(y, l)| (48., *y, l.clone(), muted)));
        texts.extend(b.years.iter().map(|(x, y, l)| (x + 2., *y, l.clone(), muted)));
        let more = b.layout.more.iter().zip(&b.more).map(|(m, l)| (m.x, m.y, l.clone())).collect();
        let picture = Picture { vx, vy, scale, grain, cards, paths, texts, more, here: b.here.clone(), links: b.links.clone() };
        (Some(picture), fading)
    }
}

fn faces(graph: &SagaGraph, shape: &Shaper, cx: &App) -> HashMap<i64, Face> {
    let heads = words::heads(graph);
    let edges: HashMap<(i64, i64), _> = graph.edges.iter().map(|e| (edge_key(e.a, e.b), e)).collect();
    let entries = store::list(cx);
    // Card padding 8, cover 48, gap 10
    let width = CARD_W - 8. - 48. - 10. - 8.;
    let face = |n: &tora_core::sync::SagaNode| {
        let m = &n.media;
        let entry = entries.get(m.id);
        let format = m.format.as_deref().map(enum_label);
        let year = m.year.map(|y| y.to_string());
        let episodes = m.episodes.filter(|n| *n > 1).map(|n| format!("{n} eps"));
        let chip = entry.map(|e| {
            let (bg, fg) = status_badge(&e.user_status);
            let mut text = status_label(&e.user_status).to_string();
            if e.user_progress > 0 && e.user_status != Status::Completed.id() {
                text = format!("{text} {}/{}", e.user_progress, e.episodes.map_or("?".into(), |n| n.to_string()));
            }
            (shape.line(&text, 10., FontWeight::SEMIBOLD), bg, fg)
        });
        let left = width - chip.as_ref().map_or(0., |(l, ..)| f32::from(l.width) + 18.);
        // As much as fits whole beside the chip; the year stays longest
        let facts = {
            let place = chip.is_none().then(|| "Not in list".to_string());
            let join = |parts: &[&Option<String>]| parts.iter().filter_map(|p| p.as_deref()).collect::<Vec<_>>().join(" · ");
            let all = join(&[&place, &format, &year, &episodes]);
            [all, join(&[&place, &format, &year]), join(&[&place, &year])]
                .into_iter()
                .map(|text| shape.line(&text, 10., FontWeight::NORMAL))
                .find(|line| f32::from(line.width) <= left)
                .unwrap_or_else(|| shape.cut(&join(&[&year]), 10., FontWeight::NORMAL, left.max(20.)))
        };
        let cover = entry.map(|e| e.cover_image.clone()).or(m.cover_image.clone()).unwrap_or_default();
        let label = heads.get(&m.id).map(|head| {
            let text = edges.get(&edge_key(*head, m.id)).map_or("Related".into(), |e| words::relation_of(e, *head));
            shape.cut(&text, 10., FontWeight::SEMIBOLD, width)
        });
        let face = Face {
            label,
            title: shape.two_lines(&title_of(m, cx), 12., FontWeight::MEDIUM, width),
            chip,
            facts,
            cover: optimized_cover_url(&cover, false),
            on_list: entry.is_some(),
            end: !n.walked,
        };
        (m.id, face)
    };
    graph.nodes.iter().map(face).collect()
}

/// The kinds of lines, in the legend's words.
const LEGEND: [(Option<SagaLinkKind>, &str); 6] = [
    (Some(SagaLinkKind::Chain), "Prequel → sequel"),
    (Some(SagaLinkKind::Parent), "Parent story, side story"),
    (Some(SagaLinkKind::Summary), "Summary, compilation"),
    (Some(SagaLinkKind::Alternative), "Alternative version"),
    (Some(SagaLinkKind::Weak), "Spin-off, other, same characters"),
    (None, "Next, not directly linked"),
];

/// A panel floating over the board.
fn float() -> gpui::Div {
    div()
        .absolute()
        .rounded(px(12.))
        .bg(ca(BG_SECONDARY, 0.96))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .shadow_md()
}

impl SagaView {
    fn legend(&self) -> impl IntoElement {
        let row = |(kind, label): (Option<SagaLinkKind>, &'static str)| {
            let sample = canvas(|_, _, _| (), move |area, _, window, _| {
                let y = f32::from(area.size.height) / 2.;
                let segs = vec![Seg::Move(2., y), Seg::Line(34., y)];
                let line = PathPicture { segs, kind, arrow: false, alpha: 1. };
                line.paint(area.origin.x.into(), area.origin.y.into(), 1., window);
            });
            div().flex().items_center().gap(px(8.)).child(sample.w(px(36.)).h(px(10.)).flex_none()).child(label)
        };
        float()
            .bottom(px(54.))
            .right(px(12.))
            .w(px(270.))
            .p(px(12.))
            .occlude()
            .flex()
            .flex_col()
            .gap(px(7.))
            .text_size(px(11.))
            .text_color(c(TEXT_SECONDARY))
            .children(LEGEND.map(row))
            .child(div().pt(px(4.)).text_size(px(10.5)).text_color(c(TEXT_MUTED)).child(
                "Drag to move, wheel or pinch to zoom, Shift+wheel to move sideways. \
                 \u{201c}+ Links\u{201d} on a card reads its links too.",
            ))
    }

    /// The pointed anime's links in words.
    fn hover_panel(&self, cx: &App) -> Option<impl IntoElement> {
        let id = self.hovered.filter(|_| self.drag.is_none())?;
        let graph = self.graph()?;
        let links: Vec<_> = graph.edges.iter().filter(|e| e.a == id || e.b == id).collect();
        let row = |e: &&tora_core::sync::SagaEdge| {
            let other = self.media(if e.a == id { e.b } else { e.a })?;
            Some(
                div()
                    .flex()
                    .gap(px(5.))
                    .text_size(px(11.))
                    .text_color(c(TEXT_MUTED))
                    .child(div().flex_none().text_color(c(TEXT_SECONDARY)).child(format!("{}:", words::relation_of(e, id))))
                    .child(div().min_w_0().truncate().child(title_of(other, cx))),
            )
        };
        let more = links.len().saturating_sub(8);
        Some(
            float()
                .bottom(px(12.))
                .left(px(12.))
                .max_w(px(360.))
                .px(px(12.))
                .py(px(8.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .pb(px(2.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.media(id).map(|m| title_of(m, cx)).unwrap_or_default()),
                )
                .children(links.iter().take(8).filter_map(row))
                .when(more > 0, |el| {
                    el.child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(format!("and {more} more")))
                }),
        )
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let order = store::prefs(cx).saga_order;
        let hidden = store::prefs(cx).saga_hidden.clone();
        let graph = self.graph();
        let title = graph.and_then(|g| self.media(g.title_id)).or(self.media(self.root)).map(|m| title_of(m, cx));
        let title = title.or_else(|| store::list(cx).get(self.root).map(|a| session(cx).titles().title(a).to_string()));
        let words = graph.map(|g| {
            let entries: Vec<_> = g.nodes.iter().filter_map(|n| store::list(cx).get(n.media.id)).collect();
            let done = entries.iter().filter(|e| e.user_status == Status::Completed.id()).count();
            format!("{} anime · {} on your list · {done} completed", g.nodes.len(), entries.len())
        });
        let sources = graph.map(|g| source_chips(&g.sources[..g.sources.len().min(2)], cx)).unwrap_or_default();
        let formats = graph.map(|g| words::formats(g)).unwrap_or_default();
        let format = |(format, n): (String, usize)| {
            let off = hidden.contains(&format);
            let label = if format == "UNKNOWN" { "Unknown".to_string() } else { enum_label(&format) };
            format_chip(&format, format!("{label} {n}"), off)
                .tooltip(tip(format!("{} {label}", if off { "Show" } else { "Hide" })))
                .on_click(move |_, _, cx| {
                    prefs::edit(cx, |p| {
                        if off { p.saga_hidden.retain(|f| *f != format) } else { p.saga_hidden.push(format.clone()) }
                    })
                })
        };
        let formats: Vec<_> = if formats.len() > 1 { formats.into_iter().map(format).collect() } else { Vec::new() };
        // Room for Back on the left and Close on the right, which the sheet draws
        div()
            .flex_none()
            .bg(c(BG_SECONDARY))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(60.))
                    .pl(px(108.))
                    .pr(px(62.))
                    .child(icon("network").size(px(19.)).text_color(c(ACCENT)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .gap(px(5.))
                                    .text_size(px(14.))
                                    .child(div().min_w_0().truncate().font_weight(FontWeight::BOLD).children(title))
                                    .child(div().flex_none().text_color(c(TEXT_MUTED)).child("· Saga")),
                            )
                            .children(words.map(|w| div().text_size(px(11.)).text_color(c(TEXT_MUTED)).truncate().child(w))),
                    )
                    .child(div().flex().gap(px(6.)).max_w(px(300.)).overflow_hidden().children(sources.into_iter().map(|s| s.flex_shrink(1.).min_w_0())))
                    .child(segmented(
                        "saga-order",
                        [(Order::Story, "Story order".into()), (Order::Release, "Release order".into())],
                        &order,
                        |order, cx| prefs::edit(cx, |p| p.saga_order = order),
                    ))
                    .child(if self.loading {
                        div().size(px(26.)).flex().items_center().justify_center().child(Spinner::new()).into_any_element()
                    } else {
                        icon_button("saga-refresh", "refresh-cw", format!("Refresh from {}", session(cx).tracker_name()))
                            .on_click(cx.listener(|this, _, _, cx| this.again(true, cx)))
                            .into_any_element()
                    }),
            )
            .when(!formats.is_empty(), |el| {
                el.child(div().flex().flex_wrap().gap(px(6.)).px(px(18.)).pb(px(10.)).children(formats))
            })
    }

    /// What is missing from the board, and how to get it.
    fn notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let graph = self.graph()?;
        let tracker = session(cx).tracker_name();
        let (text, button) = if graph.error.is_some() || self.error.is_some() {
            (format!("{tracker} can't be reached. Showing saved data."), Some("Retry"))
        } else if graph.more && !self.loading {
            ("Part of this saga isn't loaded yet.".to_string(), Some("Load more"))
        } else if graph.unwalked > 0 {
            (format!("{} more anime not shown.", graph.unwalked), None)
        } else {
            return None;
        };
        Some(
            div().absolute().top(px(12.)).left_0().right_0().flex().justify_center().child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(6.))
                    .rounded_full()
                    .occlude()
                    .bg(c(BG_SECONDARY))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .shadow_md()
                    .text_size(px(11.5))
                    .text_color(c(TEXT_SECONDARY))
                    .child(icon("triangle-alert").size(px(13.)).text_color(c(AMBER_400)))
                    .child(text)
                    .children(button.map(|b| {
                        text_button("saga-again", b).on_click(cx.listener(|this, _, _, cx| this.again(false, cx)))
                    })),
            ),
        )
    }
}

fn format_chip(id: &str, text: String, off: bool) -> Stateful<gpui::Div> {
    div()
        .id(gpui::SharedString::from(format!("format-{id}")))
        .role(gpui::Role::CheckBox)
        .aria_label(text.clone())
        .aria_selected(!off)
        .px(px(9.))
        .py(px(2.))
        .rounded_full()
        .border_1()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .map(|el| {
            if off {
                el.border_color(c(BORDER_SUBTLE)).text_color(c(TEXT_MUTED)).line_through().opacity(0.65)
            } else {
                el.border_color(ca(ACCENT, 0.4)).bg(ca(ACCENT, 0.12)).text_color(c(ACCENT))
            }
        })
        .hover(|s| s.border_color(c(ACCENT)).opacity(1.))
        .child(text)
}

impl Focusable for SagaView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SagaView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::dev::probe::saga_rendered();
        let mut dt = self.clock.tick();
        if cx.reduce_motion() {
            dt = 10.;
        }
        self.relayout(window, cx);
        let mut on = self.step(dt);
        // How far apart the font sizes drawn are: the faster the zoom, the fewer new glyph pictures
        let grain = if self.scale.resting() {
            0.
        } else if (self.scale.target() / self.scale.get() - 1.).abs() > 0.1 {
            2. * FONT_STEP
        } else {
            FONT_STEP
        };
        let (picture, fading) = self.picture(grain, window, cx);
        on |= fading;
        // The board's size is known after its first paint
        on |= self.board.as_ref().is_some_and(|b| !b.placed);
        if on {
            window.request_animation_frame();
        } else {
            self.clock.stop();
        }

        let bounds = self.bounds.clone();
        let view = cx.weak_entity();
        let empty = self.board.is_none().then(|| {
            let content = if self.loading {
                div().flex().flex_col().items_center().gap(px(12.)).child(Spinner::new()).child("Building the saga…")
            } else {
                let error = self.error.clone().unwrap_or_default();
                let error = crate::model::format::unreachable(&error).unwrap_or(error);
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .child(icon("triangle-alert").size(px(24.)).text_color(c(AMBER_400)))
                    .child(if error.is_empty() { "Couldn't load the saga.".to_string() } else { error })
                    .child(text_button("saga-retry", "Try again").on_click(cx.listener(|this, _, _, cx| this.again(false, cx))))
            };
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(c(TEXT_MUTED))
                .child(content)
        });
        let percent = format!("{}%", (self.scale.get() * 100.).round());
        let zoom = float()
            .bottom(px(12.))
            .right(px(12.))
            .p(px(4.))
            .flex()
            .items_center()
            .gap(px(3.))
            .occlude()
            .child(
                icon_button("zoom-out", "minus", "Zoom out")
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_at(1. / 1.2, None, cx))),
            )
            .child(div().w(px(40.)).text_center().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(percent))
            .child(
                icon_button("zoom-in", "plus", "Zoom in").on_click(cx.listener(|this, _, _, cx| this.zoom_at(1.2, None, cx))),
            )
            .child(
                icon_button("zoom-fit", "maximize-2", "Fit to window").on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
            )
            .child(
                icon_button("zoom-root", "crosshair", "Back to your anime")
                    .on_click(cx.listener(|this, _, _, cx| this.center(this.scale.target().max(0.6), cx))),
            )
            .child(
                icon_button("saga-legend", "info", "Legend")
                    .when(self.legend, |el| el.text_color(c(ACCENT)).bg(ca(ACCENT, 0.12)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.legend = !this.legend;
                        cx.notify();
                    })),
            );
        let cursor = if self.drag.as_ref().is_some_and(|d| d.moved) {
            CursorStyle::ClosedHand
        } else if self.hovered.is_some() {
            CursorStyle::PointingHand
        } else {
            CursorStyle::OpenHand
        };
        div()
            .id("saga")
            .key_context("Saga")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(c(BG_PRIMARY))
            .child(self.toolbar(cx))
            .child(
                div()
                    .id("saga-board")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .cursor(cursor)
                    .on_hover(cx.listener(|this, over: &bool, _, cx| {
                        if !over && this.hovered.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| this.wheel(e, cx)))
                    .on_pinch(cx.listener(|this, e: &PinchEvent, _, cx| this.pinch(e, cx)))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, _| this.press(e)))
                    .on_mouse_down(MouseButton::Right, cx.listener(|this, e, window, cx| this.menu(e, window, cx)))
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.moved(e, cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.release(e, cx)))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.release(e, cx)))
                    .child(
                        canvas(
                            move |b, _, cx| {
                                // Another size: the board fits its shape to it on the next frame
                                if bounds.replace(b).size != b.size {
                                    let view = view.clone();
                                    cx.defer(move |cx| {
                                        let _ = view.update(cx, |_, cx| cx.notify());
                                    });
                                }
                            },
                            move |b, _, window, _| {
                                if let Some(picture) = picture {
                                    picture.paint(b, window);
                                }
                            },
                        )
                        .size_full(),
                    )
                    .children(empty)
                    .children(self.notice(cx))
                    .children(self.hover_panel(cx))
                    .when(self.legend, |el| el.child(self.legend()))
                    .child(zoom),
            )
    }
}
