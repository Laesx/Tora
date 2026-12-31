//! Related anime, with their place in the list, and what the anime was adapted from.

use gpui::{div, img, prelude::*, px, Context, Div, FontWeight, ObjectFit, SharedString};
use gpui_component::tooltip::Tooltip;

use super::{section, Drawer};
use crate::model::anime::enum_label;
use crate::model::details::relation_label;
use crate::model::status::{status_label, Status};
use crate::store::{self, actions, list, nav, session};
use crate::ui::covers::optimized_cover_url;
use crate::ui::theme::*;
use crate::ui::widgets::{chip, icon, open_link, tag};

impl Drawer {
    pub(super) fn relations(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.related.is_empty() && self.sources.is_empty() {
            return None;
        }
        let s = session(cx);
        let titles = s.titles();
        let l = store::list(cx);
        let cards = self.related.iter().map(|r| {
            let id = r.id;
            let title = titles.pick(&r.title_romaji, r.title_english.as_deref(), r.title_native.as_deref()).to_string();
            let entry = l.get(id);
            let mut facts = vec![relation_label(&r.relation_type)];
            facts.extend(r.format.as_deref().map(enum_label));
            facts.extend(r.year.map(|y| y.to_string()));
            let cover = entry.map(|e| e.cover_image.clone()).or_else(|| r.cover_image.clone()).unwrap_or_default();
            div()
                .id(("related", id as u64))
                .role(gpui::Role::Button)
                .aria_label(title.clone())
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(6.))
                .rounded(px(10.))
                .border_1()
                .border_color(c(BORDER_SUBTLE))
                .bg(ca(BG_TERTIARY, 0.4))
                .cursor_pointer()
                .hover(|s| s.border_color(ca(ACCENT, 0.5)))
                .child(
                    div().w(px(36.)).h(px(50.)).flex_none().rounded(px(6.)).bg(c(BG_ELEVATED)).when(!cover.is_empty(), |el| {
                        el.child(
                            img(SharedString::from(optimized_cover_url(&cover, false)))
                                .size_full()
                                .rounded(px(6.))
                                .object_fit(ObjectFit::Cover),
                        )
                    }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).truncate().child(title))
                        .child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).truncate().child(facts.join(" · "))),
                )
                .map(|el| match entry {
                    Some(e) => {
                        let (badge, text) = status_badge(&e.user_status);
                        let total = e.episodes.map_or("?".to_string(), |n| n.to_string());
                        el.child(tag(format!("{} {}/{total}", status_label(&e.user_status), e.user_progress), text).bg(badge))
                            .on_click(move |_, _, cx| {
                                list::select(cx, |s| s.only(id));
                                nav::open_drawer(id, cx)
                            })
                    }
                    None => {
                        let page = format!("Not on your list. Click opens it on {}", s.tracker_name());
                        el.tooltip(move |window, cx| Tooltip::new(page.clone()).build(window, cx))
                            .child(
                                chip(("add", id as u64), "Plan", false)
                                    .aria_label("Add to Plan to Watch")
                                    .h(px(24.))
                                    .child(icon("plus").size(px(12.)))
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        list::add(id, Status::Planning, cx)
                                    }),
                            )
                            .on_click(move |_, _, cx| actions::open_page(id, cx))
                    }
                })
        });
        let cards: Vec<_> = cards.collect();
        let manga = s.descriptor().map(|t| t.links.manga.clone()).filter(|m| !m.is_empty());
        let sources = self.sources.iter().map(|r| {
            let title = titles.pick(&r.title_romaji, r.title_english.as_deref(), r.title_native.as_deref());
            let kind = r.format.as_deref().map_or_else(|| relation_label(&r.relation_type), enum_label);
            let link = manga.as_ref().map(|m| m.replace("{id}", &r.id.to_string()));
            chip(("source", r.id as u64), format!("{kind}: {title}"), false)
                .max_w_full()
                .child(icon("book-open").size(px(12.)))
                .when_some(link, |el, link| el.on_click(move |_, _, cx| open_link(&link, cx)))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(section("Related"))
                .children(cards)
                .child(div().flex().flex_wrap().gap(px(6.)).children(sources)),
        )
    }
}
