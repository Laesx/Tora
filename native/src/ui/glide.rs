//! The highlight of a bar's chosen item: one shape behind the items that glides to the next one. The edge in
//! front runs ahead and the one behind catches up, so it stretches on the way like a drop.
//!
//! The bar is `relative()` with [`Glide::back`] as its first child. Each item is `relative()`, holds a
//! [`Glide::spot`] and takes its text color from [`Glide::ink`]. Where the items are is only known once they are
//! laid out, which is before anything is painted: the highlight is never a frame late.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{canvas, fill, point, prelude::*, size, Bounds, Hsla, Pixels, SpringConfig};

use super::motion::{config, mix, Clock, Spring, FADE};

const FRONT: SpringConfig = config(0.24, 0.9);
const BEHIND: SpringConfig = config(0.38, 0.9);

/// Left, top, right, bottom.
type Edges = [f32; 4];

#[derive(Default)]
struct Slide {
    key: Option<usize>,
    /// `None` until it was shown once
    edges: Option<[Spring; 4]>,
    /// Which edges lead: by `Edges`' order
    front: [bool; 4],
    shown: Option<Spring>,
}

impl Slide {
    fn resting(&self) -> bool {
        self.edges.iter().flatten().chain(&self.shown).all(Spring::resting)
    }

    fn alpha(&self) -> f32 {
        self.shown.map_or(0., |s| s.get().clamp(0., 1.))
    }

    fn at(&self) -> Option<Edges> {
        self.edges.map(|edges| edges.map(|e| e.get()))
    }

    /// The chosen item and where it is. `still`: nothing moves on this system.
    fn aim(&mut self, chosen: Option<(usize, Edges)>, still: bool) {
        let Some((key, to)) = chosen else {
            self.key = None;
            if let Some(shown) = &mut self.shown {
                if still { shown.snap(0.) } else { shown.to(0.) }
            }
            return;
        };
        let other = self.key != Some(key);
        self.key = Some(key);
        let gone = self.alpha() == 0.;
        match (&mut self.shown, still) {
            (Some(shown), false) => shown.to(1.),
            (shown, _) => *shown = Some(Spring::at(1.)),
        }
        match &mut self.edges {
            Some(edges) if !still && !gone && (other || !edges.iter().all(Spring::resting)) => {
                if other {
                    let forward = [0, 1].map(|axis| to[axis] + to[axis + 2] > edges[axis].get() + edges[axis + 2].get());
                    self.front = [!forward[0], !forward[1], forward[0], forward[1]];
                }
                edges.iter_mut().zip(to).for_each(|(edge, to)| edge.to(to));
            }
            // First seen, or the bar itself changed: nothing to glide from
            edges => *edges = Some(to.map(Spring::at)),
        }
    }

    fn step(&mut self, dt: f32) {
        for (edge, front) in self.edges.iter_mut().flatten().zip(self.front) {
            edge.step(if front { &FRONT } else { &BEHIND }, dt, 0.2);
        }
        if let Some(shown) = &mut self.shown {
            shown.step(&FADE, dt, 0.01);
        }
    }

    /// How much of an item the highlight covers, 0 to 1.
    fn cover(&self, key: usize, item: Option<Edges>) -> f32 {
        if self.resting() {
            return if self.key == Some(key) { 1. } else { 0. };
        }
        let (Some(at), Some(item)) = (self.at(), item) else { return 0. };
        let along = |a: usize| {
            let length = (item[a + 2] - item[a]).max(1.);
            ((at[a + 2].min(item[a + 2]) - at[a].max(item[a])) / length).clamp(0., 1.)
        };
        along(0) * along(1) * self.alpha()
    }
}

#[derive(Default)]
struct State {
    slide: Slide,
    clock: Clock,
    /// Where the bar is in the window; the items are kept relative to it, so it can move
    origin: (f32, f32),
    items: Vec<(usize, Edges)>,
}

impl State {
    fn item(&self, key: usize) -> Option<Edges> {
        self.items.iter().find(|(k, _)| *k == key).map(|(_, edges)| *edges)
    }
}

/// Kept by the view of the bar.
#[derive(Clone, Default)]
pub struct Glide(Rc<RefCell<State>>);

impl Glide {
    /// The next highlight starts where it belongs.
    pub fn reset(&self) {
        self.0.borrow_mut().slide = Slide::default();
    }

    /// The highlight itself, behind the item `chosen`.
    pub fn back(&self, chosen: Option<usize>, color: Hsla, radius: Pixels) -> impl IntoElement {
        let (laid_out, painted) = (self.0.clone(), self.0.clone());
        canvas(
            move |area: Bounds<Pixels>, _, _| {
                let mut state = laid_out.borrow_mut();
                state.origin = (area.origin.x.into(), area.origin.y.into());
                state.items.clear();
            },
            move |area, _, window, cx| {
                let state = &mut *painted.borrow_mut();
                let chosen = chosen.and_then(|key| Some((key, state.item(key)?)));
                state.slide.aim(chosen, cx.reduce_motion());
                if state.slide.resting() {
                    state.clock.stop();
                } else {
                    let dt = state.clock.tick();
                    state.slide.step(dt);
                    // Also after the last step: the items' colors follow a frame behind
                    window.request_animation_frame();
                }
                let (alpha, Some([left, top, right, bottom])) = (state.slide.alpha(), state.slide.at()) else { return };
                if alpha > 0. {
                    let at = area.origin + point(left.into(), top.into());
                    let shape = Bounds::new(at, size((right - left).max(0.).into(), (bottom - top).max(0.).into()));
                    window.paint_quad(fill(shape, color.opacity(alpha)).corner_radii(radius));
                }
            },
        )
        .absolute()
        .inset_0()
    }

    /// Tells where the item `key` is.
    pub fn spot(&self, key: usize) -> impl IntoElement {
        let state = self.0.clone();
        let laid_out = move |area: Bounds<Pixels>, _: &mut gpui::Window, _: &mut gpui::App| {
            let mut state = state.borrow_mut();
            let (x, y) = state.origin;
            let (left, top) = (f32::from(area.left()) - x, f32::from(area.top()) - y);
            let edges = [left, top, left + f32::from(area.size.width), top + f32::from(area.size.height)];
            state.items.push((key, edges));
        };
        canvas(laid_out, |_, _, _, _| {}).absolute().inset_0()
    }

    /// How much of the item `key` is highlighted, 0 to 1. `on`: it is the chosen one.
    pub fn cover(&self, key: usize, on: bool) -> f32 {
        let state = self.0.borrow();
        if state.slide.edges.is_none() {
            return if on { 1. } else { 0. };
        }
        state.slide.cover(key, state.item(key))
    }

    /// An item's text: `off`, turning into `lit` as the highlight arrives.
    pub fn ink(&self, key: usize, on: bool, off: Hsla, lit: Hsla) -> Hsla {
        mix(off, lit, self.cover(key, on))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Edges = [0., 0., 50., 20.];
    const B: Edges = [60., 0., 130., 20.];

    fn run(slide: &mut Slide, mut each: impl FnMut(&Slide)) -> usize {
        for frame in 0..600 {
            if slide.resting() {
                return frame;
            }
            slide.step(1. / 60.);
            each(slide);
        }
        panic!("it never settled");
    }

    #[test]
    fn it_starts_where_it_belongs() {
        let mut s = Slide::default();
        s.aim(Some((0, A)), false);
        assert!(s.resting());
        assert_eq!((s.at(), s.alpha()), (Some(A), 1.));
    }

    #[test]
    fn it_stretches_on_the_way_and_arrives() {
        let mut s = Slide::default();
        s.aim(Some((0, A)), false);
        s.aim(Some((1, B)), false);
        assert_eq!((s.cover(0, Some(A)), s.cover(1, Some(B))), (1., 0.));
        let mut widest: f32 = 0.;
        let frames = run(&mut s, |s| {
            let at = s.at().unwrap();
            widest = widest.max(at[2] - at[0]);
        });
        assert!(widest > 80., "{widest}");
        assert!((10..60).contains(&frames), "{frames}");
        assert_eq!(s.at(), Some(B));
        assert_eq!((s.cover(0, Some(A)), s.cover(1, Some(B))), (0., 1.));
    }

    #[test]
    fn a_bar_that_changes_takes_it_along() {
        let mut s = Slide::default();
        s.aim(Some((1, B)), false);
        let wider = [60., 0., 160., 20.];
        s.aim(Some((1, wider)), false);
        assert!(s.resting());
        assert_eq!(s.at(), Some(wider));
    }

    #[test]
    fn nothing_chosen_fades_and_comes_back_elsewhere() {
        let mut s = Slide::default();
        s.aim(Some((0, A)), false);
        s.aim(None, false);
        run(&mut s, |_| {});
        assert_eq!((s.alpha(), s.cover(0, Some(A))), (0., 0.));
        s.aim(Some((1, B)), false);
        assert_eq!(s.at(), Some(B));
        run(&mut s, |_| {});
        assert_eq!(s.alpha(), 1.);
    }

    #[test]
    fn with_reduced_motion_it_jumps() {
        let mut s = Slide::default();
        s.aim(Some((0, A)), true);
        s.aim(Some((1, B)), true);
        assert!(s.resting());
        assert_eq!(s.at(), Some(B));
        s.aim(None, true);
        assert!(s.resting() && s.alpha() == 0.);
    }
}
