//! The page over a tab: an anime's page or its saga. The tab stays as it is underneath.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, div, prelude::*, App, Bounds, ContentMask, Context, Corners, Entity, FocusHandle, Focusable, FontWeight,
    Pixels, RenderImage, Window,
};

use crate::app::keymap;
use crate::features::anime::{hero::lerp, AnimePage};
use crate::features::saga::SagaView;
use crate::model::navigation::{Direction, Sheet};
use crate::store::{self, nav, Store};
use crate::ui::covers::paint_cover;
use crate::ui::motion::{Clock, Spring, FADE, REFLOW, SHEET};
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, tip};

/// The cover of a page that closed, on its way back to its card.
struct Flight {
    from: Bounds<Pixels>,
    image: Arc<RenderImage>,
    to: Rc<Cell<Option<nav::Spot>>>,
    way: Spring,
    /// Once it is there the card shows its own, with what lies on it, and this one fades
    opacity: Spring,
}

pub struct SheetHost {
    flight: Option<Flight>,
    /// What is shown, also while it fades out
    shown: Option<Sheet>,
    open: bool,
    fade: Spring,
    clock: Clock,
    page: Entity<AnimePage>,
    saga: Entity<SagaView>,
}

impl SheetHost {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Session], cx);
        cx.observe_in(&store::nav_entity(cx), window, |this, _, window, cx| this.follow(window, cx)).detach();
        let page = cx.new(|cx| AnimePage::new(None, window, cx));
        let saga = cx.new(SagaView::new);
        let mut this = Self { flight: None, shown: None, open: false, fade: Spring::at(0.), clock: Clock::default(), page, saga };
        this.follow(window, cx);
        this
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = store::nav(cx).sheet;
        if self.open == wanted.is_some() && (wanted.is_none() || wanted == self.shown) {
            return;
        }
        self.open = wanted.is_some();
        self.fade.to(if self.open { 1. } else { 0. });
        match wanted {
            Some(sheet) => {
                if self.flight.take().is_some() {
                    nav::set_landing(None, cx);
                }
                self.shown = Some(sheet);
                match sheet {
                    Sheet::Anime(id) => {
                        self.saga.update(cx, |s, _| s.leave());
                        self.page.update(cx, |p, cx| p.show(id, window, cx));
                    }
                    Sheet::Saga(id) => {
                        self.page.update(cx, |p, cx| p.leave(cx));
                        self.saga.update(cx, |s, cx| s.show(id, cx));
                    }
                }
                window.focus(&self.focus_handle(cx), cx);
            }
            None => {
                if matches!(self.shown, Some(Sheet::Anime(_))) && !cx.reduce_motion() {
                    self.fly_back(cx);
                }
                self.page.update(cx, |p, cx| p.leave(cx));
                self.saga.update(cx, |s, _| s.leave());
            }
        }
        cx.notify();
    }

    /// The cover flies to its card, if the page under this one shows it.
    fn fly_back(&mut self, cx: &mut Context<Self>) {
        let Some(nav::Glide { id, from, image: Some(image) }) = self.page.read(cx).lift_cover(cx) else { return };
        let to: Rc<Cell<Option<nav::Spot>>> = Rc::default();
        self.flight =
            Some(Flight { from, image, to: to.clone(), way: Spring::from_to(0., 1.), opacity: Spring::at(1.) });
        nav::set_landing(Some(nav::Landing { id, to }), cx);
    }

    fn flying(&mut self, dt: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let flight = self.flight.as_mut()?;
        let landed = flight.opacity.target() == 0.;
        flight.way.step(&REFLOW, dt, 0.002);
        if !landed && flight.way.get() >= 0.995 {
            flight.opacity.to(0.);
            cx.defer(|cx| nav::set_landing(None, cx));
        }
        let fading = flight.opacity.step(&FADE, dt, 0.01);
        if landed && !fading {
            self.flight = None;
            return None;
        }
        window.request_animation_frame();
        let (from, t, image, to) = (flight.from, flight.way.get().clamp(0., 1.), flight.image.clone(), flight.to.clone());
        let paint = move |area: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            let Some(spot) = to.get() else { return };
            let corner = |to: Pixels| px(12.) + (to - px(12.)) * t;
            let corners = Corners {
                top_left: corner(spot.corners.top_left),
                top_right: corner(spot.corners.top_right),
                bottom_left: corner(spot.corners.bottom_left),
                bottom_right: corner(spot.corners.bottom_right),
            };
            // A card half under the toolbar: the cover goes under it on the way
            let mask = ContentMask { bounds: lerp(area, spot.within, t) };
            window.with_content_mask(Some(mask), |window| {
                paint_cover(lerp(from, spot.cover, t), &image, corners, 1., window)
            });
        };
        let opacity = flight.opacity.get().clamp(0., 1.);
        Some(div().absolute().inset_0().opacity(opacity).child(canvas(|_, _, _| (), paint).size_full()))
    }

    pub fn page(&self) -> &Entity<AnimePage> {
        &self.page
    }
}

impl Focusable for SheetHost {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.shown {
            Some(Sheet::Saga(_)) => self.saga.focus_handle(cx),
            _ => self.page.focus_handle(cx),
        }
    }
}

/// A pill over the banner.
fn pill(id: &'static str, name: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(32.))
        .px(px(9.))
        .rounded(px(10.))
        .bg(ca(0x000000, 0.55))
        .text_color(gpui::white())
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.bg(c(ACCENT)).text_color(c(ON_ACCENT)))
        .child(icon(name).size(px(16.)))
}

impl Render for SheetHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if cx.reduce_motion() {
            let to = self.fade.target();
            self.fade.snap(to);
        }
        let dt = self.clock.tick();
        if self.fade.step(&SHEET, dt, 0.004) {
            window.request_animation_frame();
        } else if !self.open {
            self.shown = None;
        }
        let flying = self.flying(dt, window, cx);
        if self.fade.resting() && flying.is_none() {
            self.clock.stop();
        }
        if self.shown.is_none() {
            return div().size_full().children(flying).into_any_element();
        }
        let shown = self.fade.get().clamp(0., 1.);
        let back = store::nav(cx).can(Direction::Back);
        let sheet = div()
            .id("sheet")
            .absolute()
            .inset_0()
            .occlude()
            .opacity(shown)
            .bg(c(BG_PRIMARY))
            .map(|el| match self.shown {
                Some(Sheet::Saga(_)) => el.child(self.saga.clone()),
                _ => el.child(self.page.clone()),
            })
            .child(
                div()
                    .absolute()
                    .top(px(14.))
                    .left(px(18.))
                    .right(px(18.))
                    .flex()
                    .justify_between()
                    .child(div().when(back, |el| {
                        el.child(
                            pill("sheet-back", "arrow-left")
                                .aria_label("Back")
                                .pr(px(12.))
                                .child("Back")
                                .tooltip(tip(keymap::with_hint("Back", "back", cx)))
                                .on_click(|_, _, cx| nav::go(Direction::Back, cx)),
                        )
                    }))
                    .child(
                        pill("sheet-close", "x")
                            .aria_label("Close")
                            .tooltip(tip("Close (Esc)"))
                            .on_click(|_, _, cx| nav::close_sheet(cx)),
                    ),
            );
        div().size_full().child(sheet).children(flying).into_any_element()
    }
}
