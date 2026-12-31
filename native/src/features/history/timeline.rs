//! One anime's episodes over time: each watch-through by months, a row for every day and source.

use gpui::{div, prelude::*, px, AnyElement, Context, Div, FontWeight};

use super::HistoryTab;
use crate::features::nowplaying::dashboard::cover;
use crate::model::anime_page::{episodes_label, watch_through_label, watch_throughs};
use crate::model::dates::local;
use crate::model::format::plural;
use crate::model::history::{month_label, sittings, Sitting};
use crate::model::rows::PAD;
use crate::store::{self, nav, session};
use crate::ui::theme::*;
use crate::ui::widgets::{empty, heading, tag, text_button, tip};

fn card() -> Div {
    div().rounded(px(14.)).bg(c(BG_SECONDARY)).border_1().border_color(c(BORDER_SUBTLE))
}

impl HistoryTab {
    pub(super) fn timeline(&self, id: i64, title: &str, cx: &mut Context<Self>) -> AnyElement {
        let dates = session(cx).dates();
        let tracker = session(cx).tracker_name();
        let day = |at: i64| dates.fuzzy(&local(at).date().to_string());
        let entry = store::list(cx).get(id);
        let title = entry.map_or(title.to_string(), |a| session(cx).titles().title(a).to_string());
        let picture = entry.map(|a| a.cover_image.clone()).unwrap_or_default();
        let on_list = entry.is_some();
        let episodes = self.watched.as_ref().filter(|(of, _)| *of == id).map(|(_, e)| e.as_slice());
        let passes = watch_throughs(episodes.unwrap_or_default());
        let summary = match episodes {
            None => "Reading…".to_string(),
            Some([]) => "No watched episodes logged".into(),
            Some(all) => {
                let distinct = all.iter().map(|e| e.episode).collect::<std::collections::HashSet<_>>().len();
                let mut text = plural(distinct, "episode");
                if passes.len() > 1 {
                    text += &format!(" · watched {} times", passes.len());
                }
                text + &format!(" · {} – {}", day(all[0].timestamp_unix), day(all[all.len() - 1].timestamp_unix))
            }
        };
        let head = card()
            .flex()
            .items_center()
            .gap(px(14.))
            .p(px(14.))
            .child(cover(&picture, 46., 65.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(div().text_size(px(17.)).font_weight(FontWeight::BOLD).truncate().child(title))
                    .child(div().text_size(px(12.)).text_color(c(TEXT_SECONDARY)).child(summary)),
            )
            .when(on_list, |el| el.child(text_button("timeline-details", "Details").on_click(move |_, _, cx| nav::open_drawer(id, cx))))
            .child(
                text_button("timeline-page", "Open page")
                    .on_click(move |_, _, cx| nav::open_sheet(crate::model::navigation::Sheet::Anime(id), cx)),
            );
        let row = |i: usize, s: &Sitting| {
            let (first, last) = s.times();
            let about = if s.about() { "≈ " } else { "" };
            let time = if first == last { dates.time(first) } else { format!("{} – {}", dates.time(first), dates.time(last)) };
            let mut all: Vec<_> =
                s.episodes.iter().map(|e| format!("Ep {} at {about}{}", e.episode, dates.time(local(e.timestamp_unix)))).collect();
            if s.about() {
                all.push(format!("{tracker} keeps one time for episodes marked together"));
            }
            div()
                .id(("sitting", i))
                .flex()
                .items_center()
                .gap(px(12.))
                .h(px(30.))
                .px(px(10.))
                .rounded(px(8.))
                .text_size(px(12.5))
                .hover(|s| s.bg(c(BG_TERTIARY)))
                .tooltip(tip(all.join("\n")))
                .child(
                    div()
                        .w(px(110.))
                        .flex_none()
                        .text_color(c(TEXT_SECONDARY))
                        .child(format!("{} {}", s.day.format("%a"), dates.day_month(s.day, true))),
                )
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(ACCENT))
                        .child(episodes_label(s.episodes.iter().map(|e| e.episode))),
                )
                .child(div().flex_1().min_w_0().flex().child(if s.source == "anilist" {
                    tag(s.player.to_string(), c(SKY_400))
                } else {
                    div().truncate().text_color(c(TEXT_MUTED)).child(s.player.to_string())
                }))
                .child(div().flex_none().text_color(c(TEXT_MUTED)).child(format!("{about}{time}")))
        };
        let mut n = 0;
        // The last watch-through first: that is what one looks for
        let cards: Vec<_> = passes
            .iter()
            .enumerate()
            .rev()
            .map(|(i, pass)| {
                let months = sittings(pass, &tracker).into_iter().map(|(month, rows)| {
                    div()
                        .flex()
                        .flex_col()
                        .child(heading(month_label(month)).px(px(10.)).pt(px(8.)).pb(px(3.)))
                        .children(rows.iter().map(|s| {
                            n += 1;
                            row(n, s)
                        }))
                });
                let months: Vec<_> = months.collect();
                card()
                    .p(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .px(px(10.))
                            .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child(watch_through_label(i)))
                            .child(div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child(plural(pass.len(), "episode"))),
                    )
                    .children(months)
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .max_w(px(980.))
            .mx_auto()
            .px(px(PAD))
            .py(px(16.))
            .child(head)
            .when(episodes.is_some_and(<[_]>::is_empty), |el| {
                el.child(div().h(px(260.)).child(empty("clock", "Nothing logged", "Episodes you play or mark as watched from now on are listed here.")))
            })
            .children(cards)
            .into_any_element()
    }
}
