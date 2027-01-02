//! Related anime, with their place in the list, and what the anime was adapted from.

use gpui::{div, prelude::*, App, Div, Stateful};
use tora_core::trackers::MediaRelation;

use super::{section, Panels};
use crate::features::media_card::media_card;
use crate::model::anime::enum_label;
use crate::model::details::relation_label;
use crate::store::session;
use crate::ui::widgets::{chip, icon, open_link};
use crate::ui::scale::px;

/// "Manga: …", opening its page on the tracker.
pub fn source_chips(sources: &[MediaRelation], cx: &App) -> Vec<Stateful<Div>> {
    let s = session(cx);
    let titles = s.titles();
    let manga = s.descriptor().map(|t| t.links.manga.clone()).filter(|m| !m.is_empty());
    let chips = sources.iter().map(|r| {
        let title = titles.pick(&r.title_romaji, r.title_english.as_deref(), r.title_native.as_deref());
        let kind = r.format.as_deref().map_or_else(|| relation_label(&r.relation_type), enum_label);
        let link = manga.as_ref().map(|m| m.replace("{id}", &r.id.to_string()));
        chip(("source", r.id as u64), "", false)
            .max_w_full()
            .child(icon("book-open").size(px(12.)))
            .child(div().min_w_0().truncate().child(format!("{kind}: {title}")))
            .when_some(link, |el, link| el.on_click(move |_, _, cx| open_link(&link, cx)))
    });
    chips.collect()
}

impl Panels {
    pub(super) fn relations(&self, cx: &App) -> Option<Div> {
        if self.related.is_empty() && self.sources.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(section("Related"))
                .children(self.related.iter().map(|r| media_card(r, relation_label(&r.relation_type), cx)))
                .child(div().flex().flex_wrap().gap(px(6.)).children(source_chips(&self.sources, cx))),
        )
    }
}
