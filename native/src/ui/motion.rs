//! Springs for views that move many things at once (the grid's cards, the saga board).
//!
//! The kit's `gpui_base::motion::spring` keeps its state per element and is meant for one value. Here the
//! view owns the state, so one pass per frame steps every card, and a card can be retargeted, removed or
//! started from another place. Positions are plain numbers: GPUI has no transforms for elements, so the
//! view puts each card where its spring says.

use std::time::Instant;

use gpui::{Hsla, Rgba, SpringConfig, SpringState};

/// `response`: about how long it takes, in seconds. `damping`: 1 = no overshoot.
pub const fn config(response: f32, damping: f32) -> SpringConfig {
    let w = std::f32::consts::TAU / response;
    SpringConfig::new(w * w, 2. * damping * w, 1.)
}

/// Cards sliding to a new place: a hint of overshoot
pub const REFLOW: SpringConfig = config(0.42, 0.82);
/// Fades and hovers
pub const FADE: SpringConfig = config(0.22, 1.);
/// The drawer, sheets
pub const SHEET: SpringConfig = config(0.36, 1.);
/// Wheel scrolling and zooming: follows the wheel closely, without steps
pub const FOLLOW: SpringConfig = config(0.24, 1.);
/// Progress bars
pub const SETTLE: SpringConfig = config(0.6, 0.9);

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    state: SpringState,
    target: f32,
}

impl Spring {
    pub fn at(v: f32) -> Self {
        Self { state: SpringState { position: v, velocity: 0. }, target: v }
    }

    pub fn from_to(from: f32, to: f32) -> Self {
        Self { state: SpringState { position: from, velocity: 0. }, target: to }
    }

    pub fn get(&self) -> f32 {
        self.state.position
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    /// Goes to `v` from where it is, keeping its speed.
    pub fn to(&mut self, v: f32) {
        self.target = v;
    }

    /// Is at `v`, at once.
    pub fn snap(&mut self, v: f32) {
        *self = Self::at(v);
    }

    /// Moves the whole motion by `d` (the content scrolled under it).
    pub fn shift(&mut self, d: f32) {
        self.state.position += d;
        self.target += d;
    }

    pub fn resting(&self) -> bool {
        self.state.position == self.target && self.state.velocity == 0.
    }

    /// Advances by `dt` seconds; true while it still moves.
    pub fn step(&mut self, config: &SpringConfig, dt: f32, epsilon: f32) -> bool {
        if self.resting() {
            return false;
        }
        self.state = config.step(self.state, self.target, dt);
        if config.is_settled(self.state, self.target, epsilon) {
            self.snap(self.target);
            return false;
        }
        true
    }
}

/// Seconds since the view's last animated frame. A view that was still starts at 0, and a long gap (a
/// stall, a hidden window) counts as one slow frame, so nothing jumps to its end.
#[derive(Default)]
pub struct Clock(Option<Instant>);

impl Clock {
    pub fn tick(&mut self) -> f32 {
        let now = Instant::now();
        let dt = self.0.map_or(0., |last| (now - last).as_secs_f32().min(0.05));
        self.0 = Some(now);
        dt
    }

    /// Nothing moves: the next motion starts from 0.
    pub fn stop(&mut self) {
        self.0 = None;
    }
}

/// `a` → `b` in RGB (as CSS transitions do).
pub fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    if t <= 0. {
        return a;
    }
    if t >= 1. {
        return b;
    }
    let (a, b): (Rgba, Rgba) = (a.into(), b.into());
    let l = |x: f32, y: f32| x + (y - x) * t;
    Rgba { r: l(a.r, b.r), g: l(a.g, b.g), b: l(a.b, b.b), a: l(a.a, b.a) }.into()
}
