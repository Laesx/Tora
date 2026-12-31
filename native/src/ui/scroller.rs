//! Scrolling of a tab's page: wheel notches glide, as in a browser, and Back returns to where it was.

use gpui::{div, point, prelude::*, px, AnyElement, App, Context, ElementId, ScrollDelta, ScrollEvent, ScrollHandle, Window};
use gpui_component::scroll::ScrollableElement as _;

use super::motion::{Clock, Spring, FOLLOW};
use crate::model::navigation::Tab;
use crate::store;

/// Frames a page gets to be long enough for the place it should return to
const PATIENCE: u8 = 60;

#[derive(Default)]
pub struct Scroller {
    pub handle: ScrollHandle,
    gliding: Option<Spring>,
    jump: Option<(f32, u8)>,
    clock: Clock,
}

/// A view whose page is a [`Scroller`].
pub trait Scrolls: Sized + 'static {
    fn scroller(&mut self) -> &mut Scroller;
}

impl Scroller {
    pub fn top(&self) -> f32 {
        -f32::from(self.handle.offset().y)
    }

    /// The height of what is seen; a guess before the first frame.
    pub fn view(&self) -> f32 {
        let height = f32::from(self.handle.bounds().size.height);
        if height > 1. { height } else { 900. }
    }

    fn max(&self) -> f32 {
        f32::from(self.handle.max_offset().y)
    }

    /// Where the page is or is on its way to.
    pub fn target(&self) -> f32 {
        self.gliding.map_or(self.top(), |g| g.target())
    }

    pub fn glide_to(&mut self, to: f32) {
        let (at, max) = (self.top(), self.max());
        self.gliding.get_or_insert(Spring::at(at)).to(to.clamp(0., max));
    }

    /// Is at `to`, as soon as the page is long enough.
    pub fn jump(&mut self, to: f32) {
        self.gliding = None;
        self.jump = Some((to, PATIENCE));
    }

    /// A wheel's notches glide (true); a trackpad's exact pixels go straight to the scroll container.
    pub fn wheel(&mut self, event: &ScrollEvent, cx: &mut App) -> bool {
        self.jump = None;
        let ScrollDelta::Lines(lines) = event.delta else {
            self.gliding = None;
            return false;
        };
        if lines.y == 0. {
            return false;
        }
        cx.stop_propagation();
        // Windows sends 3 lines a notch by default: 100 px, as Chromium scrolls
        self.glide_to(self.target() - lines.y * 100. / 3.);
        true
    }

    /// Once a frame, while rendering. `tab`: the one whose place Back remembers. True while it moves.
    pub fn frame(&mut self, tab: Option<Tab>, window: &mut Window, cx: &mut App) -> bool {
        if let Some(tab) = tab.filter(|tab| store::nav(cx).tab == *tab) {
            let wanted = store::nav_entity(cx).update(cx, |nav, _| nav.scroll_to.take());
            if let Some(to) = wanted {
                self.jump(to);
            }
            let top = self.top().max(0.);
            if self.jump.is_none() && store::nav(cx).scroll != top {
                store::nav_entity(cx).update(cx, |nav, _| nav.scroll = top);
            }
            let _ = tab;
        }
        if let Some((to, left)) = self.jump {
            self.handle.set_offset(point(px(0.), px(-to.min(self.max()))));
            self.jump = (self.max() < to && left > 0).then(|| (to, left - 1));
            window.request_animation_frame();
        }
        let dt = if cx.reduce_motion() { 10. } else { self.clock.tick() };
        if let Some(mut glide) = self.gliding.take() {
            // Something else scrolled (the scrollbar, a trackpad): let it
            if (self.top() - glide.get().clamp(0., self.max())).abs() <= 1. {
                let on = glide.step(&FOLLOW, dt, 0.3);
                self.handle.set_offset(point(px(0.), px(-glide.get().clamp(0., self.max()))));
                if on {
                    self.gliding = Some(glide);
                    window.request_animation_frame();
                    return true;
                }
            }
        }
        self.clock.stop();
        false
    }
}

/// The scrolled page: `content` has its own height.
pub fn page<V: Scrolls>(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    content: impl IntoElement,
    cx: &mut Context<V>,
) -> AnyElement {
    div()
        .relative()
        .size_full()
        .child(
            div().id(id).size_full().overflow_y_scroll().track_scroll(handle).child(
                div()
                    .id("content")
                    .w_full()
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                        if this.scroller().wheel(event, cx) {
                            cx.notify();
                        }
                    }))
                    .child(content),
            ),
        )
        .vertical_scrollbar(handle)
        .into_any_element()
}
