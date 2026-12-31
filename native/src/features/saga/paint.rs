//! How the saga's board is drawn: text, lines and cards at any zoom, see the module above.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    fill, point, px, size, Bounds, Corners, FontWeight, Hsla, LineLayout, PathBuilder, Pixels, RenderImage, TextRun, Window,
};
use tora_core::sync::SagaLinkKind;

use super::layout::{Seg, CARD_H, CARD_W, MORE_H};
use crate::ui::covers::paint_cover;
use crate::ui::motion::mix;
use crate::ui::theme::*;

/// Font sizes while the zoom moves are powers of `exp` of this
pub const FONT_STEP: f32 = 0.0677;
/// Smallest font drawn as glyphs, in device pixels
const MIN_GLYPH_PX: f32 = 5.;

/// A line of text shaped at 100 %.
pub type Line = Arc<LineLayout>;

/// The "Links" button of a card: x, y, width, height from its corner.
pub fn links_pill() -> (f32, f32, f32, f32) {
    (CARD_W - 64., CARD_H - 9., 52., 17.)
}

pub struct Shaper {
    text: Rc<gpui::WindowTextSystem>,
    font: gpui::Font,
}

impl Shaper {
    pub fn new(window: &Window) -> Self {
        Self { text: window.text_system().clone(), font: window.text_style().font() }
    }

    pub fn line(&self, text: &str, size: f32, weight: FontWeight) -> Line {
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
    pub fn cut(&self, text: &str, size: f32, weight: FontWeight, width: f32) -> Line {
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
    pub fn two_lines(&self, text: &str, size: f32, weight: FontWeight, width: f32) -> Vec<Line> {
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

pub struct CardPicture {
    pub x: f32,
    pub y: f32,
    pub shown: f32,
    pub hover: f32,
    pub dim: f32,
    pub cover: Option<(Arc<RenderImage>, f32)>,
    pub label: Option<Line>,
    pub title: Vec<Line>,
    pub chip: Option<(Line, Hsla, Hsla)>,
    pub facts: Line,
    pub on_list: bool,
    pub root: bool,
    pub badge: Option<Line>,
    pub over: bool,
    /// Its own links weren't read: offers to
    pub end: bool,
    /// Asked for them
    pub asking: bool,
}

pub struct PathPicture {
    pub segs: Vec<Seg>,
    pub kind: Option<SagaLinkKind>,
    pub arrow: bool,
    pub alpha: f32,
}

pub struct Picture {
    pub vx: f32,
    pub vy: f32,
    pub scale: f32,
    /// Step between font sizes, 0 for exact ones
    pub grain: f32,
    pub cards: Vec<CardPicture>,
    pub paths: Vec<PathPicture>,
    pub texts: Vec<(f32, f32, Line, Hsla)>,
    pub more: Vec<(f32, f32, Line)>,
    pub here: Option<Line>,
    /// "Links", on the anime whose own links weren't read
    pub links: Option<Line>,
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
    pub fn paint(self, area: Bounds<Pixels>, window: &mut Window) {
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
            card.paint(ox, oy, s, grain, self.here.as_ref(), self.links.as_ref(), window);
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
    pub fn paint(&self, ox: f32, oy: f32, s: f32, window: &mut Window) {
        let (color, width, dash): (Var, f32, &[f32]) = match self.kind {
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
    fn paint(
        &self,
        ox: f32,
        oy: f32,
        s: f32,
        grain: f32,
        here: Option<&Line>,
        links: Option<&Line>,
        window: &mut Window,
    ) {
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
        if let (true, Some(line)) = (self.end && self.shown > 0.5, links) {
            let area = links_pill();
            let pill = rect(x0 + area.0 * k, y0 + area.1 * k, area.2 * k, area.3 * k);
            let mut q = fill(pill, c(BG_TERTIARY)).corner_radii(px(8. * k)).border_widths(px(1.));
            q.border_color = if self.over { c(ACCENT) } else { c(BORDER_SUBTLE) };
            window.paint_quad(q);
            let color = if self.over { c(ACCENT) } else { c(TEXT_SECONDARY) };
            let left = (area.2 - f32::from(line.width)) / 2.;
            let color = color.opacity(if self.asking { 0.4 } else { 1. - 0.7 * self.dim });
            text(line, x0 + (area.0 + left) * k, y0 + area.1 * k, area.3, k, grain, color, window);
        }
        if let (true, Some(here)) = (self.root, here) {
            let hw = f32::from(here.width) + 12.;
            let (bx, by) = (x0 + w - (hw + 12.) * k, y0 - 9. * k);
            window.paint_quad(fill(rect(bx, by, hw * k, 15. * k), c(ACCENT)).corner_radii(px(8. * k)));
            text(here, bx + 6. * k, by, 15., k, grain, c(0xffffff), window);
        }
    }
}
