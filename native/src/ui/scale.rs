//! The size of everything. Sizes in the code are for 100 %: [`px`] makes them as large as they are drawn, and
//! [`dp`] reads a measured place or size back. Nothing in the interface uses `gpui::px` itself; what belongs to
//! the screen (where windows are) does.

use std::cell::Cell;

use gpui::{Pixels, Window};

/// What the slider and the shortcuts go through, in percent
pub const MIN: u16 = 80;
pub const MAX: u16 = 160;
pub const STEP: u16 = 5;
pub const DEFAULT: u16 = 110;

/// Every page fits in this width; a narrower window shows everything smaller instead
pub const NARROWEST: f32 = 860.;

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.) };
}

pub fn px(size: f32) -> Pixels {
    gpui::px(size * SCALE.with(Cell::get))
}

/// A measured length, in the sizes the code uses.
pub fn dp(length: Pixels) -> f32 {
    f32::from(length) / SCALE.with(Cell::get)
}

/// The scale `percent` gives in a window this wide.
fn fitting(percent: u16, width: f32) -> f32 {
    let wanted = f32::from(percent.clamp(MIN, MAX)) / 100.;
    // Steps of a percent, so that dragging the window's edge doesn't measure every text again at each pixel
    let fits = (width / NARROWEST * 100.).floor() / 100.;
    wanted.min(fits.max(f32::from(MIN) / 100.))
}

/// One step larger or smaller than `percent`.
pub fn step(percent: u16, up: bool) -> u16 {
    let to = if up { percent / STEP * STEP + STEP } else { percent.saturating_sub(1) / STEP * STEP };
    to.clamp(MIN, MAX)
}

/// Uses the chosen size, as far as `window` has room for it. True if it changed.
pub fn fit(percent: u16, window: &Window) -> bool {
    let width = f32::from(window.viewport_size().width);
    // Minimized
    if width < 200. {
        return false;
    }
    let to = fitting(percent, width);
    SCALE.with(|s| s.replace(to)) != to
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_window_makes_everything_smaller() {
        assert_eq!(fitting(110, 1600.), 1.1);
        assert_eq!(fitting(150, 860. * 1.2), 1.2);
        assert_eq!((fitting(160, 300.), fitting(20, 2000.)), (0.8, 0.8));
    }

    #[test]
    fn steps_go_to_round_values() {
        assert_eq!((step(110, true), step(110, false)), (115, 105));
        assert_eq!((step(112, true), step(112, false)), (115, 110));
        assert_eq!((step(MAX, true), step(MIN, false)), (MAX, MIN));
    }

    #[test]
    fn measured_lengths_come_back() {
        SCALE.with(|s| s.set(1.25));
        assert_eq!((px(8.), dp(gpui::px(10.))), (gpui::px(10.), 8.));
        SCALE.with(|s| s.set(1.));
    }
}
