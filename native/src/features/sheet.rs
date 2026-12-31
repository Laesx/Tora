//! The page over a tab: an anime's page or its saga. The tab stays as it is underneath.

use gpui::{div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, FontWeight, Window};

use crate::app::keymap;
use crate::features::anime::AnimePage;
use crate::features::saga::SagaView;
use crate::model::navigation::{Direction, Sheet};
use crate::store::{self, nav, Store};
use crate::ui::motion::{Clock, Spring, SHEET};
use crate::ui::theme::*;
use crate::ui::widgets::{icon, tip};

pub struct SheetHost {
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
        let page = cx.new(|cx| AnimePage::new(false, window, cx));
        let saga = cx.new(SagaView::new);
        let mut this = Self { shown: None, open: false, fade: Spring::at(0.), clock: Clock::default(), page, saga };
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
                self.page.update(cx, |p, cx| p.leave(cx));
                self.saga.update(cx, |s, _| s.leave());
            }
        }
        cx.notify();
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
        } else {
            self.clock.stop();
            if !self.open {
                self.shown = None;
            }
        }
        if self.shown.is_none() {
            return div().into_any_element();
        }
        let shown = self.fade.get().clamp(0., 1.);
        let back = store::nav(cx).can(Direction::Back);
        div()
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
            )
            .into_any_element()
    }
}
