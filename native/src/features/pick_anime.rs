//! A dialog that asks for an anime of the list.

use std::rc::Rc;

use gpui::{div, prelude::*, App, Context, Entity, FontWeight, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::WindowExt as _;
use tora_core::db::AnimeEntry;

use crate::features::nowplaying::dashboard::thumb;
use crate::model::fuzzy::{search, Query};
use crate::model::status::status_label;
use crate::store;
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::icon;

/// `title` is the question.
pub fn pick_anime(title: &'static str, act: impl Fn(i64, &mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    let act: PickAnime = Rc::new(act);
    let view = cx.new(|cx| AnimePicker::new(act, window, cx));
    let input = view.read(cx).input.clone();
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title).w(px(460.)).child(view.clone()));
    window.defer(cx, move |window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
}

type PickAnime = Rc<dyn Fn(i64, &mut Window, &mut App)>;

struct AnimePicker {
    input: Entity<InputState>,
    act: PickAnime,
    _typed: Subscription,
}

impl AnimePicker {
    fn new(act: PickAnime, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search your list"));
        let _typed = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => {
                if let Some(id) = this.found(cx).first().map(|a| a.id) {
                    this.pick(id, window, cx);
                }
            }
            _ => {}
        });
        Self { input, act, _typed }
    }

    /// The best hits; what is being watched while nothing is typed.
    fn found(&self, cx: &App) -> Vec<AnimeEntry> {
        let (l, text) = (store::list(cx), self.input.read(cx).value());
        if text.trim().is_empty() {
            return l.all().iter().filter(|a| a.user_status == "CURRENT").take(30).cloned().collect();
        }
        search(l.records(), &Query::new(&text)).into_iter().take(30).map(|(i, _)| l.all()[i].clone()).collect()
    }

    fn pick(&self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        let act = self.act.clone();
        window.defer(cx, move |window, cx| act(id, window, cx));
    }
}

impl Render for AnimePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let titles = store::session(cx).titles();
        let found = self.found(cx);
        let nothing = found.is_empty();
        let rows = found.iter().map(|a| {
            let id = a.id;
            div()
                .id(("anime", id as u64))
                .role(gpui::Role::Button)
                .aria_label(titles.title(a).to_string())
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(6.))
                .rounded(px(9.))
                .cursor_pointer()
                .hover(|s| s.bg(c(BG_TERTIARY)))
                .child(thumb(a, 30., 42.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(titles.title(a).to_string()))
                        .child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(status_label(&a.user_status).to_string())),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.pick(id, window, cx)))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(Input::new(&self.input).prefix(icon("search").size(px(14.)).text_color(c(TEXT_MUTED))))
            .child(div().id("found").h(px(320.)).overflow_y_scroll().children(rows).when(nothing, |el| {
                el.child(div().p(px(16.)).text_center().text_size(px(12.)).text_color(c(TEXT_MUTED)).child("No match on your list."))
            }))
    }
}
