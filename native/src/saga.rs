//! The saga board (`src/features/saga/SagaView.tsx`): an anime's franchise as a graph that pans and zooms.
//!
//! GPUI can't scale a group of elements the way CSS `transform: scale()` does. Laying every card out again
//! as elements at each zoom step would work, but shaping the text at every font size is the slow part. So
//! the board is one `canvas` that paints everything itself: text is shaped once, at 100 %, and its glyphs
//! are placed at scaled positions with a scaled font size.
//!
//! Glyph pictures are made per font size and GPUI keeps them until the window's scale changes, so font
//! sizes are rounded: to 7 % steps while the zoom moves (14 % while it moves fast), to a quarter pixel once it
//! rests. Text too small to read is drawn as bars, or not at all.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    canvas, div, fill, point, prelude::*, px, size, Bounds, Context, Corners, CursorStyle, Entity, EventEmitter,
    FontWeight, Hsla, LineLayout, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point,
    RenderImage, ScrollDelta, ScrollEvent, SharedString, TextRun, Window,
};
use gpui_component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    tab::{Tab, TabBar},
    v_flex, IconName, Sizable as _,
};
use tora_core::db::AnimeEntry;
use tora_core::sync::{SagaGraph, SagaLinkKind};

use crate::covers::{optimized_cover_url, paint_cover, CoverCache};
use crate::motion::{mix, Clock, Spring, FADE, FOLLOW, REFLOW, SHEET};
use crate::saga_layout::{layout, Layout, Order, Role, Seg, CARD_H, CARD_W, MORE_H};
use crate::theme::*;
use crate::{data, probe, saga_data};

const MIN_SCALE: f32 = 0.2;
const MAX_SCALE: f32 = 2.;
/// Below this the board opens at 100 % on the anime instead of fitting the window
const FIT_THRESHOLD: f32 = 0.75;
/// Font sizes while the zoom moves are powers of `exp` of this
const FONT_STEP: f32 = 0.0677;
/// Smallest font drawn as glyphs, in device pixels
const MIN_GLYPH_PX: f32 = 5.;

pub struct OpenFromSaga(pub usize);

/// A line of text shaped at 100 %.
type Line = Arc<LineLayout>;

/// What a card shows, shaped once.
struct Face {
    label: Option<Line>,
    title: Vec<Line>,
    /// Status chip: text, background, text color
    chip: Option<(Line, Hsla, Hsla)>,
    facts: Line,
    cover: String,
    entry: Option<usize>,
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
    graph: SagaGraph,
    made_up: bool,
    layout: Layout,
    order: Order,
    expanded: HashSet<i64>,
    /// Aspect the layout was made for
    aspect: f32,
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
    source: PathBuf,
    entries: Arc<Vec<AnimeEntry>>,
    covers: Entity<CoverCache>,
    title: SharedString,
    board: Option<Board>,
    open: bool,
    /// The sheet: 0 away, 1 covering the window
    sheet: Spring,
    x: Spring,
    y: Spring,
    scale: Spring,
    hovered: Option<i64>,
    drag: Option<Drag>,
    /// Where the board was last painted
    bounds: Rc<Cell<Bounds<Pixels>>>,
    clock: Clock,
    generation: u64,
}

impl EventEmitter<OpenFromSaga> for SagaView {}

impl SagaView {
    pub fn new(source: PathBuf, entries: Arc<Vec<AnimeEntry>>, cx: &mut Context<Self>) -> Self {
        Self {
            source,
            entries,
            covers: cx.new(|cx| CoverCache::new(160, cx)),
            title: "".into(),
            board: None,
            open: false,
            sheet: Spring::at(0.),
            x: Spring::at(0.),
            y: Spring::at(0.),
            scale: Spring::at(1.),
            hovered: None,
            drag: None,
            bounds: Rc::default(),
            clock: Clock::default(),
            generation: 0,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Nothing under the sheet can be seen.
    pub fn covers_all(&self) -> bool {
        self.open && self.sheet.get() > 0.999
    }

    /// The stored saga of an entry, or a made-up one when no relations are stored for it.
    pub fn open_entry(&mut self, ix: usize, cx: &mut Context<Self>) {
        let entry = &self.entries[ix];
        let root = entry.id;
        self.start(entry.title_romaji.clone().into(), cx);
        let generation = self.generation;
        let (source, entries) = (self.source.clone(), self.entries.clone());
        let task = cx.background_executor().spawn(async move {
            match data::with_copy(&source, |db| saga_data::stored_saga(db, root)) {
                Ok(Some(graph)) => (graph, false),
                Ok(None) => (saga_data::made_up_saga(&entries, Some(root), 40), true),
                Err(e) => {
                    log::warn!("saga not read: {e:#}");
                    (saga_data::made_up_saga(&entries, Some(root), 40), true)
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let (graph, made_up) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.show(graph, made_up, cx);
                }
            });
        })
        .detach();
    }

    /// A made-up saga of `n` anime.
    pub fn open_made_up(&mut self, n: usize, cx: &mut Context<Self>) {
        self.start("Made-up saga".into(), cx);
        let graph = saga_data::made_up_saga(&self.entries, None, n);
        self.show(graph, true, cx);
    }

    fn start(&mut self, title: SharedString, cx: &mut Context<Self>) {
        self.generation += 1;
        self.title = title;
        self.board = None;
        self.open = true;
        self.sheet.to(1.);
        self.hovered = None;
        self.drag = None;
        cx.notify();
    }

    fn show(&mut self, graph: SagaGraph, made_up: bool, cx: &mut Context<Self>) {
        let mut linked: HashMap<i64, HashSet<i64>> = HashMap::new();
        for e in &graph.edges {
            linked.entry(e.a).or_default().insert(e.b);
            linked.entry(e.b).or_default().insert(e.a);
        }
        let n = graph.nodes.len();
        self.covers.update(cx, |c, _| c.reserve(n + 8));
        self.board = Some(Board {
            graph,
            made_up,
            layout: Layout { cards: vec![], more: vec![], paths: vec![], blocks: vec![], years: vec![], width: 1., height: 1. },
            order: Order::Story,
            expanded: HashSet::new(),
            aspect: 0.,
            faces: HashMap::new(),
            cards: HashMap::new(),
            lines: vec![],
            linked,
            badges: HashMap::new(),
            headings: vec![],
            years: vec![],
            more: vec![],
            here: None,
            placed: false,
        });
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.generation += 1;
        self.sheet.to(0.);
        cx.notify();
    }

    pub fn set_order(&mut self, order: Order, cx: &mut Context<Self>) {
        if let Some(b) = self.board.as_mut().filter(|b| b.order != order) {
            b.order = order;
            b.aspect = 0.;
            cx.notify();
        }
    }

    // ---------------------------------------------------------------------------------------------
    // View: pan and zoom, kept near the board as in the web (`clamp`)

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
    pub fn zoom_at(&mut self, factor: f32, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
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

    pub fn fit(&mut self, cx: &mut Context<Self>) {
        let Some(b) = &self.board else { return };
        let (w, h) = self.window_size();
        let scale = (w / b.layout.width).min(h / b.layout.height).clamp(MIN_SCALE, 1.);
        let (x, y) = ((w - b.layout.width * scale) / 2., ((h - b.layout.height * scale) / 2.).max(0.));
        self.go(x, y, scale);
        cx.notify();
    }

    pub fn center(&mut self, scale: f32, cx: &mut Context<Self>) {
        let Some(b) = &self.board else { return };
        let Some(card) = b.layout.cards.iter().find(|c| c.id == b.graph.root) else { return };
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

    fn wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let (dx, dy) = match e.delta {
            ScrollDelta::Lines(l) => (l.x * 100. / 3., l.y * 100. / 3.),
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
        };
        if dx.abs() > dy.abs() {
            self.pan_by(dx, 0.);
            cx.notify();
        } else {
            self.zoom_at((dy * 0.0015).exp(), Some(self.local(e.position)), cx);
        }
    }

    fn press(&mut self, e: &MouseDownEvent) {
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
        let over = self.card_at(e.position);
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
        if let Some(id) = self.card_at(e.position) {
            if let Some(ix) = self.board.as_ref().and_then(|b| b.faces.get(&id)).and_then(|f| f.entry) {
                cx.emit(OpenFromSaga(ix));
            }
            return;
        }
        let (x, y) = self.board_point(e.position);
        if let Some(b) = &mut self.board {
            let hit = b.layout.more.iter().find(|m| x >= m.x && x < m.x + CARD_W && y >= m.y && y < m.y + MORE_H);
            if let Some(head) = hit.map(|m| m.head) {
                if !b.expanded.remove(&head) {
                    b.expanded.insert(head);
                }
                b.aspect = 0.;
                cx.notify();
            }
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Frame

    /// Lays the board out again when its order, expanded columns or window shape changed.
    fn relayout(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (w, h) = self.window_size();
        if w < 10. {
            return;
        }
        let aspect = w / h;
        let entries = self.entries.clone();
        let Some(b) = &mut self.board else { return };
        if (b.aspect - aspect).abs() < 0.001 {
            return;
        }
        let first = !b.placed;
        b.aspect = aspect;
        b.layout = layout(&b.graph, b.order, aspect, &b.expanded);
        let root = b.layout.cards.iter().find(|c| c.id == b.graph.root).copied();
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
                    let far = root.map_or(0., |r| ((card.x - r.x).hypot(card.y - r.y)) / 4500.);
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
            b.faces = faces(&b.graph, &entries, &shape);
            b.here = Some(shape.line("YOU ARE HERE", 9., FontWeight::BOLD));
        }
        for card in &b.layout.cards {
            if let Some(n) = card.badge {
                b.badges.entry(n).or_insert_with(|| shape.line(&n.to_string(), 10., FontWeight::BOLD));
            }
        }
        let title_of = |id: i64| {
            b.graph.nodes.iter().find(|n| n.media.id == id).map_or(String::new(), |n| n.media.title_romaji.to_uppercase())
        };
        b.headings = b
            .layout
            .blocks
            .iter()
            .map(|(line, y)| {
                let text = match &b.graph.lines[*line].link {
                    Some(l) if l.kind == SagaLinkKind::Alternative => format!("ALTERNATIVE VERSION OF {}", title_of(l.to)),
                    Some(l) => format!("SPIN-OFF OF {}", title_of(l.to)),
                    None => "ALSO IN THIS SAGA".to_string(),
                };
                (*y, shape.line(&text, 11., FontWeight::SEMIBOLD))
            })
            .collect();
        b.years =
            b.layout.years.iter().map(|(x, y, n)| (*x, *y, shape.line(&n.to_string(), 11., FontWeight::BOLD))).collect();
        b.more = b
            .layout
            .more
            .iter()
            .map(|m| {
                let text = if m.count > 0 { format!("+{} more", m.count) } else { "Show fewer".into() };
                shape.line(&text, 11., FontWeight::SEMIBOLD)
            })
            .collect();
        b.placed = true;

        if first {
            let fit = (w / b.layout.width).min(h / b.layout.height).min(1.);
            if fit >= FIT_THRESHOLD {
                self.fit(cx);
            } else {
                self.center(1., cx);
            }
            self.jump();
        } else {
            // Back inside the limits of the new board
            self.go(self.x.target(), self.y.target(), self.scale.target().max(self.min_scale()));
        }
    }

    /// Advances everything by `dt`; true while something moves.
    fn step(&mut self, dt: f32) -> bool {
        let mut on = self.sheet.step(&SHEET, dt, 0.001);
        on |= self.x.step(&FOLLOW, dt, 0.05);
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
        let hovered = self.hovered;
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
                on_list: face.entry.is_some(),
                root: card.id == b.graph.root,
                badge: card.badge.and_then(|n| b.badges.get(&n).cloned()),
                over: hovered == Some(card.id),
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
        let picture = Picture { vx, vy, scale, grain, cards, paths, texts, more, here: b.here.clone() };
        (Some(picture), fading)
    }
}

struct Shaper {
    text: Rc<gpui::WindowTextSystem>,
    font: gpui::Font,
}

impl Shaper {
    fn new(window: &Window) -> Self {
        Self { text: window.text_system().clone(), font: window.text_style().font() }
    }

    fn line(&self, text: &str, size: f32, weight: FontWeight) -> Line {
        let run = TextRun {
            len: text.len(),
            font: gpui::Font { weight, ..self.font.clone() },
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        self.text.layout_line(text, px(size), &[run], None)
    }

    /// One line no wider than `width`, with an ellipsis when it had to be cut.
    fn cut(&self, text: &str, size: f32, weight: FontWeight, width: f32) -> Line {
        let line = self.line(text, size, weight);
        if f32::from(line.width) <= width {
            return line;
        }
        let end = Self::fits(text, &line, width - size);
        self.line(&format!("{}…", text[..end].trim_end()), size, weight)
    }

    /// Bytes of `text` that fit in `width`.
    fn fits(text: &str, line: &LineLayout, width: f32) -> usize {
        text.char_indices()
            .map(|(i, ch)| i + ch.len_utf8())
            .take_while(|end| f32::from(line.x_for_index(*end)) <= width)
            .last()
            .unwrap_or(0)
    }

    /// Two lines at most, broken at a space when there is one.
    fn two_lines(&self, text: &str, size: f32, weight: FontWeight, width: f32) -> Vec<Line> {
        let line = self.line(text, size, weight);
        if f32::from(line.width) <= width {
            return vec![line];
        }
        let end = Self::fits(text, &line, width).max(text.chars().next().map_or(0, char::len_utf8));
        let at = text[..end].rfind(' ').filter(|i| *i > end / 3).unwrap_or(end);
        vec![
            self.line(text[..at].trim_end(), size, weight),
            self.cut(text[at..].trim_start(), size, weight, width),
        ]
    }
}

fn relation_label(graph: &SagaGraph, head: i64, id: i64) -> &'static str {
    let edge = graph.edges.iter().find(|e| (e.a, e.b) == (head.min(id), head.max(id)));
    match edge.map(|e| e.kind) {
        Some(SagaLinkKind::Chain) => "SEQUEL",
        Some(SagaLinkKind::Parent) => "SIDE STORY",
        Some(SagaLinkKind::Summary) => "SUMMARY",
        Some(SagaLinkKind::Alternative) => "ALTERNATIVE",
        Some(SagaLinkKind::Weak) => "SPIN-OFF",
        None => "RELATED",
    }
}

fn faces(graph: &SagaGraph, entries: &[AnimeEntry], shape: &Shaper) -> HashMap<i64, Face> {
    let by_id: HashMap<i64, usize> = entries.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
    let mut heads: HashMap<i64, i64> = HashMap::new();
    for line in &graph.lines {
        for col in &line.columns {
            heads.extend(col.satellites.iter().map(|s| (*s, col.head)));
        }
    }
    // Card padding 8, cover 48, gap 10
    let width = CARD_W - 8. - 48. - 10. - 8.;
    graph
        .nodes
        .iter()
        .map(|n| {
            let m = &n.media;
            let entry = by_id.get(&m.id).copied();
            let mut facts: Vec<String> = Vec::new();
            facts.extend(m.format.as_ref().map(|f| f.replace('_', " ")));
            facts.extend(m.year.map(|y| y.to_string()));
            facts.extend(m.episodes.filter(|_| m.format.as_deref() != Some("MOVIE")).map(|n| format!("{n} eps")));
            let chip = entry.map(|ix| {
                let e = &entries[ix];
                let (bg, fg) = status_badge(&e.user_status);
                let mut text = status_label(&e.user_status).to_string();
                if e.user_progress > 0 && e.user_status != "COMPLETED" {
                    text = format!("{text} {}/{}", e.user_progress, e.episodes.map_or("?".into(), |n| n.to_string()));
                }
                (shape.line(&text, 10., FontWeight::SEMIBOLD), bg, fg)
            });
            let left = width - chip.as_ref().map_or(0., |(l, ..)| f32::from(l.width) + 18.);
            let facts = if chip.is_none() { format!("Not in list · {}", facts.join(" · ")) } else { facts.join(" · ") };
            let cover = entry.map(|ix| entries[ix].cover_image.clone()).or(m.cover_image.clone()).unwrap_or_default();
            let face = Face {
                label: heads
                    .get(&m.id)
                    .map(|h| shape.line(relation_label(graph, *h, m.id), 10., FontWeight::SEMIBOLD)),
                title: shape.two_lines(&m.title_romaji, 12., FontWeight::MEDIUM, width),
                chip,
                facts: shape.cut(&facts, 10., FontWeight::NORMAL, left.max(20.)),
                cover: optimized_cover_url(&cover, false),
                entry,
            };
            (m.id, face)
        })
        .collect()
}

// -------------------------------------------------------------------------------------------------
// Painting

struct CardPicture {
    x: f32,
    y: f32,
    shown: f32,
    hover: f32,
    dim: f32,
    cover: Option<(Arc<RenderImage>, f32)>,
    label: Option<Line>,
    title: Vec<Line>,
    chip: Option<(Line, Hsla, Hsla)>,
    facts: Line,
    on_list: bool,
    root: bool,
    badge: Option<Line>,
    over: bool,
}

struct PathPicture {
    segs: Vec<Seg>,
    kind: Option<SagaLinkKind>,
    arrow: bool,
    alpha: f32,
}

struct Picture {
    vx: f32,
    vy: f32,
    scale: f32,
    /// Step between font sizes, 0 for exact ones
    grain: f32,
    cards: Vec<CardPicture>,
    paths: Vec<PathPicture>,
    texts: Vec<(f32, f32, Line, Hsla)>,
    more: Vec<(f32, f32, Line)>,
    here: Option<Line>,
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// Paints a line shaped at 100 % at `scale`, its top left corner at `(x, y)`, in a row `row` high (100 %).
fn text(line: &LineLayout, x: f32, y: f32, row: f32, scale: f32, grain: f32, color: Hsla, window: &mut Window) {
    let device = window.scale_factor();
    let exact = f32::from(line.font_size) * scale;
    if exact * device < MIN_GLYPH_PX {
        // Too small to read: a bar as long as the text
        let h = (exact * 0.4).max(0.7);
        let bar = rect(x, y + (row * scale - h) / 2., f32::from(line.width) * scale, h);
        window.paint_quad(fill(bar, color.opacity(0.45)));
        return;
    }
    let font_size = if grain > 0. {
        ((exact.ln() / grain).round() * grain).exp()
    } else {
        (exact * 4.).round() / 4.
    };
    let (ascent, descent) = (f32::from(line.ascent), f32::from(line.descent).abs());
    let baseline = y + ((row - ascent - descent) / 2. + ascent) * scale;
    for run in &line.runs {
        for glyph in run.glyphs.iter() {
            let at = point(px(x + f32::from(glyph.position.x) * scale), px(baseline + f32::from(glyph.position.y) * scale));
            let _ = if glyph.is_emoji {
                window.paint_emoji(at, run.font_id, glyph.id, px(font_size))
            } else {
                window.paint_glyph(at, run.font_id, glyph.id, px(font_size), color)
            };
        }
    }
}

impl Picture {
    fn paint(self, area: Bounds<Pixels>, window: &mut Window) {
        let (ox, oy) = (f32::from(area.origin.x) + self.vx, f32::from(area.origin.y) + self.vy);
        let (s, grain) = (self.scale, self.grain);
        // A layer is for things that don't overlap (one draw order, fewer batches): fine for dots and
        // lines, not for cards, where the text must stay above its background
        window.paint_layer(|window| self.dots(area, window));
        window.paint_layer(|window| {
            for p in &self.paths {
                p.paint(ox, oy, s, window);
            }
        });
        for (x, y, line, color) in &self.texts {
            text(line, ox + x * s, oy + y * s, 14., s, grain, *color, window);
        }
        for (x, y, line) in &self.more {
            let b = rect(ox + x * s, oy + y * s, CARD_W * s, MORE_H * s);
            let mut q = fill(b, c(BG_PRIMARY)).corner_radii(px(8. * s)).border_widths(px(1.));
            q.border_color = c(BORDER_SUBTLE);
            window.paint_quad(q);
            let left = (CARD_W - f32::from(line.width)) / 2.;
            text(line, ox + (x + left) * s, oy + y * s, MORE_H, s, grain, c(TEXT_SECONDARY), window);
        }
        for card in &self.cards {
            card.paint(ox, oy, s, grain, self.here.as_ref(), window);
        }
    }

    /// The dotted background; every second dot once they get close.
    fn dots(&self, area: Bounds<Pixels>, window: &mut Window) {
        let mut gap = 22. * self.scale;
        while gap < 18. {
            gap *= 2.;
        }
        let (w, h) = (f32::from(area.size.width), f32::from(area.size.height));
        let (ox, oy) = (f32::from(area.origin.x), f32::from(area.origin.y));
        let color = c(BORDER_SUBTLE);
        let mut y = self.vy.rem_euclid(gap);
        while y < h {
            let mut x = self.vx.rem_euclid(gap);
            while x < w {
                window.paint_quad(fill(rect(ox + x, oy + y, 1.3, 1.3), color));
                x += gap;
            }
            y += gap;
        }
    }
}

impl PathPicture {
    fn paint(&self, ox: f32, oy: f32, s: f32, window: &mut Window) {
        let (color, width, dash): (u32, f32, &[f32]) = match self.kind {
            Some(SagaLinkKind::Chain) => (ACCENT, 2., &[]),
            Some(SagaLinkKind::Parent) => (TEXT_SECONDARY, 1.5, &[]),
            Some(SagaLinkKind::Summary) => (TEXT_SECONDARY, 1.5, &[6., 4.]),
            Some(SagaLinkKind::Weak) => (TEXT_MUTED, 1.5, &[2., 4.]),
            Some(SagaLinkKind::Alternative) => (TEXT_SECONDARY, 1.5, &[10., 3., 2., 3.]),
            None => (TEXT_MUTED, 2., &[2., 6.]),
        };
        let color = ca(color, self.alpha);
        let at = |x: f32, y: f32| point(px(ox + x * s), px(oy + y * s));
        let mut path = PathBuilder::stroke(px((width * s).max(0.75)));
        if !dash.is_empty() {
            path = path.dash_array(&dash.iter().map(|d| px(d * s)).collect::<Vec<_>>());
        }
        for seg in &self.segs {
            match *seg {
                Seg::Move(x, y) => path.move_to(at(x, y)),
                Seg::Line(x, y) => path.line_to(at(x, y)),
                Seg::Quad(c, e) => path.curve_to(at(e[0], e[1]), at(c[0], c[1])),
                Seg::Cubic(a, b, e) => path.cubic_bezier_to(at(e[0], e[1]), at(a[0], a[1]), at(b[0], b[1])),
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
        // Snake lines always arrive sideways
        if let (true, [.., from, Seg::Line(x, y)]) = (self.arrow, self.segs.as_slice()) {
            let from_x = match *from {
                Seg::Move(x, _) | Seg::Line(x, _) => x,
                Seg::Quad(_, e) | Seg::Cubic(_, _, e) => e[0],
            };
            let d = if *x > from_x { -1. } else { 1. };
            let mut head = PathBuilder::fill();
            head.move_to(at(*x, *y));
            head.line_to(at(x + 11. * d, y - 5.));
            head.line_to(at(x + 11. * d, y + 5.));
            head.close();
            if let Ok(head) = head.build() {
                window.paint_path(head, color);
            }
        }
    }
}

impl CardPicture {
    fn paint(&self, ox: f32, oy: f32, s: f32, grain: f32, here: Option<&Line>, window: &mut Window) {
        // Real scaling, around the card's middle: everything below is painted by this function anyway
        let grow = (0.9 + 0.1 * self.shown) * (1. + 0.03 * self.hover);
        let k = s * grow;
        let grain = if grow == 1. { grain } else { grain.max(FONT_STEP) };
        let x0 = ox + (self.x + CARD_W / 2.) * s - CARD_W / 2. * k;
        let y0 = oy + (self.y + CARD_H / 2.) * s - CARD_H / 2. * k;
        let (w, h) = (CARD_W * k, CARD_H * k);
        let radius = 12. * k;
        let body = rect(x0, y0, w, h);
        if self.root {
            let ring = 4. * k;
            let mut q = fill(rect(x0 - ring, y0 - ring, w + 2. * ring, h + 2. * ring), c(BG_PRIMARY))
                .corner_radii(px(radius + ring))
                .border_widths(px((2. * k).max(1.)));
            q.border_color = c(ACCENT);
            window.paint_quad(q);
        }
        let mut q = fill(body, c(BG_SECONDARY)).corner_radii(px(radius)).border_widths(px(1.));
        q.border_color = mix(c(BORDER_SUBTLE), ca(ACCENT, 0.7), self.hover);
        window.paint_quad(q);

        let pad = 8. * k;
        let cover = rect(x0 + pad, y0 + pad, 48. * k, h - 2. * pad);
        window.paint_quad(fill(cover, c(BG_TERTIARY)).corner_radii(px(6. * k)));
        if let Some((image, alpha)) = &self.cover {
            paint_cover(cover, image, Corners::all(px(6. * k)), 1. + 0.05 * self.hover, window);
            if *alpha < 1. {
                window.paint_quad(fill(cover, ca(BG_TERTIARY, 1. - alpha)).corner_radii(px(6. * k)));
            }
        }

        let left = x0 + 66. * k;
        let mut y = y0 + pad;
        if let Some(label) = &self.label {
            text(label, left, y, 14., k, grain, c(ACCENT), window);
            y += 14. * k;
        }
        for line in &self.title {
            text(line, left, y, 16.5, k, grain, c(TEXT_PRIMARY), window);
            y += 16.5 * k;
        }
        let foot = y0 + h - pad - 15. * k;
        let mut fx = left;
        if let Some((line, bg, fg)) = &self.chip {
            let cw = (f32::from(line.width) + 12.) * k;
            window.paint_quad(fill(rect(fx, foot, cw, 15. * k), *bg).corner_radii(px(4. * k)));
            text(line, fx + 6. * k, foot, 15., k, grain, *fg, window);
            fx += cw + 6. * k;
        }
        text(&self.facts, fx, foot, 15., k, grain, c(TEXT_MUTED), window);

        // GPUI fades elements, not parts of a canvas: a veil of the background does the same here
        let rest = if self.on_list || self.root { 0. } else { 0.25 * (1. - self.hover) };
        let veil = (1. - self.shown).max(self.dim * 0.7).max(rest);
        if veil > 0.005 {
            window.paint_quad(fill(body, ca(BG_PRIMARY, veil)).corner_radii(px(radius)));
        }

        if let Some(badge) = &self.badge {
            let bw = (f32::from(badge.width) + 8.).max(20.);
            let (bx, by) = (x0 - 8. * k, y0 - 8. * k);
            let color = mix(c(BG_PRIMARY), c(ACCENT), self.shown * (1. - 0.6 * self.dim));
            window.paint_quad(fill(rect(bx, by, bw * k, 20. * k), color).corner_radii(px(10. * k)));
            let tx = bx + (bw - f32::from(badge.width)) / 2. * k;
            text(badge, tx, by, 20., k, grain, ca(0xffffff, self.shown * (1. - 0.6 * self.dim)), window);
        }
        if let (true, Some(here)) = (self.root, here) {
            let hw = f32::from(here.width) + 12.;
            let (bx, by) = (x0 + w - (hw + 12.) * k, y0 - 9. * k);
            window.paint_quad(fill(rect(bx, by, hw * k, 15. * k), c(ACCENT)).corner_radii(px(8. * k)));
            text(here, bx + 6. * k, by, 15., k, grain, c(0xffffff), window);
        }
    }
}

impl Render for SagaView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open && self.sheet.resting() {
            if self.board.take().is_some() {
                // The board's covers go with it
                self.covers = cx.new(|cx| CoverCache::new(160, cx));
            }
            self.clock.stop();
            return div().into_any_element();
        }
        probe::saga_rendered();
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
        // Closed: one more frame takes the sheet out, or it would stay there unseen and keep the mouse
        if on || !self.open {
            window.request_animation_frame();
        } else {
            self.clock.stop();
        }

        let shown = self.sheet.get().clamp(0., 1.);
        let bounds = self.bounds.clone();
        let subtitle = match &self.board {
            Some(b) => {
                let listed = b.faces.values().filter(|f| f.entry.is_some()).count();
                let made_up = if b.made_up { " · invented links (no relations stored for this anime)" } else { "" };
                format!("{} anime · {} on your list{made_up}", b.graph.nodes.len(), listed)
            }
            None => "Building the saga…".into(),
        };
        let story = self.board.as_ref().is_none_or(|b| b.order == Order::Story);
        let bar = h_flex()
            .h(px(57.))
            .flex_shrink_0()
            .px(px(16.))
            .gap(px(12.))
            .bg(c(BG_SECONDARY))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(format!("{} · Saga", self.title)),
                    )
                    .child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).truncate().child(subtitle)),
            )
            .child(
                TabBar::new("saga-order")
                    .segmented()
                    .selected_index(if story { 0 } else { 1 })
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.set_order(if *ix == 0 { Order::Story } else { Order::Release }, cx)
                    }))
                    .children([Tab::new().label("Story order"), Tab::new().label("Release order")]),
            )
            .child(
                Button::new("saga-close")
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip("Close (Esc)")
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );
        let zoom = h_flex()
            .absolute()
            .bottom(px(12.))
            .right(px(12.))
            .p(px(4.))
            .gap(px(4.))
            .rounded(px(12.))
            .bg(ca(BG_SECONDARY, 0.95))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .occlude()
            .child(
                Button::new("zoom-out")
                    .ghost()
                    .small()
                    .icon(IconName::Minus)
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_at(1. / 1.2, None, cx))),
            )
            .child(
                div()
                    .w(px(40.))
                    .text_center()
                    .text_size(px(11.))
                    .text_color(c(TEXT_MUTED))
                    .child(format!("{}%", (self.scale.get() * 100.).round())),
            )
            .child(
                Button::new("zoom-in")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_at(1.2, None, cx))),
            )
            .child(
                Button::new("zoom-fit")
                    .ghost()
                    .small()
                    .icon(IconName::Maximize)
                    .tooltip("Fit to window")
                    .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
            )
            .child(
                Button::new("zoom-root")
                    .ghost()
                    .small()
                    .label("Center")
                    .on_click(cx.listener(|this, _, _, cx| this.center(1., cx))),
            );
        let cursor = if self.drag.as_ref().is_some_and(|d| d.moved) {
            CursorStyle::ClosedHand
        } else if self.hovered.is_some() {
            CursorStyle::PointingHand
        } else {
            CursorStyle::OpenHand
        };
        v_flex()
            .id("saga")
            .absolute()
            .left_0()
            .top(px(24. * (1. - shown)))
            .size_full()
            .opacity(shown)
            .occlude()
            .bg(c(BG_PRIMARY))
            .child(bar)
            .child(
                div()
                    .id("saga-board")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .cursor(cursor)
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| this.wheel(e, cx)))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, _| this.press(e)))
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.moved(e, cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.release(e, cx)))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.release(e, cx)))
                    .child(
                        canvas(
                            move |b, _, _| bounds.set(b),
                            move |b, _, window, _| {
                                if let Some(picture) = picture {
                                    picture.paint(b, window);
                                }
                            },
                        )
                        .size_full(),
                    )
                    .child(zoom),
            )
            .into_any_element()
    }
}
