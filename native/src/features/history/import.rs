//! Importing the user's activity on the tracker: what it is, how far it got, and its buttons. The same card
//! stands over the history and in the settings.

use gpui::{div, prelude::*, App, Div, FontWeight, SharedString};
use gpui_component::spinner::Spinner;
use gpui_component::Sizable as _;
use tora_core::db::ImportStatus;

use crate::features::anime::hero::button;
use crate::model::dates::local;
use crate::model::format::grouped;
use crate::model::history::{import_share, month_label, month_of};
use crate::store::{self, records, session};
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::icon;

/// Nothing once it is done, or when the tracker in use has no such thing.
pub fn strip(cx: &App) -> Option<Div> {
    if !records::supported(cx) {
        return None;
    }
    let tracker = session(cx).tracker_name();
    let s = &store::records(cx).status;
    let share = import_share(s);
    let percent = (share * 100.).round();
    let read = || {
        let mut text = format!("{} activities read", grouped(s.state.fetched as u64));
        if let Some(at) = s.state.cursor {
            text += &format!(", back to {}", month_label(month_of(local(at).date())));
        }
        text
    };
    let resume = || button("import-resume", "play", "Resume", true).on_click(|_, _, cx| records::start(cx));
    let (title, about, act): (String, SharedString, _) = match s.state.status {
        ImportStatus::Done => return None,
        ImportStatus::Idle if !session(cx).signed_in() => return None,
        ImportStatus::Idle => (
            format!("Add what you watched before to the history"),
            format!("Reads your activity from {tracker} in the background. Episodes Tora logged itself aren't doubled.").into(),
            button("import-start", "download", "Import", true).on_click(|_, _, cx| records::start(cx)),
        ),
        ImportStatus::Running if s.active => (
            format!("Importing from {tracker} · {percent}%"),
            read().into(),
            button("import-pause", "pause", "Pause", false).on_click(|_, _, cx| records::pause(cx)),
        ),
        ImportStatus::Running => (format!("The import from {tracker} waits · {percent}%"), read().into(), resume()),
        ImportStatus::Paused => {
            let about = match &s.state.last_error {
                Some(e) => crate::model::format::unreachable(e).unwrap_or_else(|| e.clone()),
                None => read(),
            };
            (format!("The import from {tracker} is paused · {percent}%"), about.into(), resume())
        }
    };
    let failed = s.state.status == ImportStatus::Paused && s.state.last_error.is_some();
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(c(BG_SECONDARY))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .child(if s.active {
                Spinner::new().small().into_any_element()
            } else {
                icon("download").size(px(17.)).text_color(c(ACCENT)).into_any_element()
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(
                        div().text_size(px(12.)).truncate().text_color(if failed { c(ROSE_400) } else { c(TEXT_MUTED) }).child(about),
                    )
                    .when(s.state.status != ImportStatus::Idle, |el| {
                        let color = if s.state.status == ImportStatus::Paused { c(AMBER_500) } else { c(ACCENT) };
                        el.child(
                            div().mt(px(4.)).h(px(5.)).w_full().rounded_full().bg(c(BG_TERTIARY)).child(
                                div().h_full().rounded_full().bg(color).w(gpui::relative(share.max(0.01))),
                            ),
                        )
                    }),
            )
            .child(act.flex_none()),
    )
}
