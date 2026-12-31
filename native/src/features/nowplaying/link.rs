//! Which anime is this? The anime of the list whose names are closest, or a search in it.

use gpui::{div, img, prelude::*, px, Context, Entity, FontWeight, ObjectFit, SharedString, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use tora_core::db::AnimeEntry;

use crate::model::fuzzy::{search, Query};
use crate::model::status::status_label;
use crate::store::{self, list, playing, session, Store};
use crate::ui::covers::optimized_cover_url;
use crate::store::nav;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, text_button};

const SHOWN: usize = 48;

pub struct LinkPanel {
    input: Entity<InputState>,
    /// What the file is called
    title: String,
    /// The anime it is linked to now
    now: Option<i64>,
    picked: Option<i64>,
    _typed: Subscription,
}

impl LinkPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::List, Store::Playing], cx);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search your list…"));
        let _typed = cx.subscribe(&input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self { input, title: String::new(), now: None, picked: None, _typed }
    }

    pub fn reset(&mut self, title: String, now: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        self.title = title;
        (self.now, self.picked) = (now, None);
        self.input.update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    /// The best hits; without a search the ones closest to the file's name, then what is being watched.
    fn choices(&self, cx: &Context<Self>) -> Vec<AnimeEntry> {
        let l = list(cx);
        let text = self.input.read(cx).value().trim().to_string();
        let typed = !text.is_empty();
        let found = search(l.records(), &Query::new(if typed { &text } else { &self.title }));
        let mut all: Vec<&AnimeEntry> = found.into_iter().map(|(i, _)| &l.all()[i]).take(SHOWN).collect();
        if !typed {
            let mut others: Vec<_> =
                l.all().iter().filter(|a| a.user_status == "CURRENT" && !all.iter().any(|b| b.id == a.id)).collect();
            others.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
            all.extend(others);
            all.truncate(SHOWN);
        }
        all.into_iter().cloned().collect()
    }
}

impl Render for LinkPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let titles = session(cx).titles();
        let choices = self.choices(cx);
        let busy = store::playing(cx).busy;
        let width = crate::app::shell::page_width(window, cx) - 48. - 34.;
        let columns = (width / 280.).floor().clamp(1., 5.) as u16;
        let cards = choices.iter().map(|a| {
            let id = a.id;
            let on = self.picked == Some(id);
            let title = titles.title(a).to_string();
            let other = titles.others(a).first().map(|t| t.to_string());
            let facts = format!(
                "Ep {}/{} · {}",
                a.user_progress,
                a.episodes.map_or("?".into(), |n| n.to_string()),
                if self.now == Some(id) { "linked now".into() } else { status_label(&a.user_status).to_string() },
            );
            div()
                .id(("choice", id as u64))
                .role(gpui::Role::RadioButton)
                .aria_label(title.clone())
                .aria_selected(on)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(62.))
                .p(px(7.))
                .rounded(px(10.))
                .border_1()
                .border_color(if on { c(ACCENT) } else { c(BORDER_SUBTLE) })
                .bg(if on { ca(ACCENT, 0.16) } else { c(BG_PRIMARY) })
                .cursor_pointer()
                .hover(|s| s.border_color(ca(ACCENT, 0.6)))
                .child(div().flex_none().w(px(34.)).h(px(47.)).rounded(px(5.)).bg(c(BG_ELEVATED)).when(!a.cover_image.is_empty(), |el| {
                    let url = SharedString::from(optimized_cover_url(&a.cover_image, false));
                    el.child(img(url).size_full().rounded(px(5.)).object_fit(ObjectFit::Cover))
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).truncate().child(title))
                        .children(other.map(|t| div().text_size(px(10.5)).text_color(c(TEXT_MUTED)).truncate().child(t)))
                        .child(div().text_size(px(10.5)).text_color(c(ACCENT)).child(facts)),
                )
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    this.picked = Some(id);
                    // A double click is enough
                    if event.click_count() == 2 {
                        playing::link(id, cx);
                    }
                    cx.notify();
                }))
        });
        let cards: Vec<_> = cards.collect();
        let nothing = cards.is_empty();
        let picked = self.picked.filter(|id| Some(*id) != self.now && !busy);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .rounded(px(16.))
            .bg(c(BG_SECONDARY))
            .border_1()
            .border_color(ca(AMBER_500, 0.4))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("link-2").size(px(15.)).text_color(c(AMBER_400)))
                    .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).child(if self.now.is_some() {
                        "Change the linked anime"
                    } else {
                        "Which anime is this?"
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(c(TEXT_SECONDARY))
                            .child(format!("The file calls it “{}”. Tora remembers the name.", self.title)),
                    ),
            )
            .child(Input::new(&self.input).prefix(icon("search").size(px(14.)).text_color(c(TEXT_MUTED))))
            .child(if nothing {
                div().py(px(20.)).text_center().text_size(px(12.)).text_color(c(TEXT_MUTED)).child("No anime of your list is called that.").into_any_element()
            } else {
                div()
                    .id("choices")
                    .max_h(px(272.))
                    .overflow_y_scroll()
                    .child(div().grid().grid_cols(columns).gap(px(8.)).children(cards))
                    .into_any_element()
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child("Not on your list?"))
                    .child(
                        text_button("look", format!("Search {}", session(cx).tracker_name())).on_click(cx.listener(|this, _, _, cx| {
                            let typed = this.input.read(cx).value().trim().to_string();
                            nav::search(if typed.is_empty() { this.title.clone() } else { typed }, cx)
                        })),
                    )
                    .child(div().flex_1())
                    .child(
                    crate::features::anime::hero::button("link", "link-2", if busy { "Linking…" } else { "Link anime" }, true)
                        .when(picked.is_none(), |el| el.opacity(0.4).cursor_default())
                        .when_some(picked, |el, id| el.on_click(move |_, _, cx| playing::link(id, cx))),
                ),
            )
    }
}
