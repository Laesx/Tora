//! The accounts on this computer, and what their trackers can do.

use gpui::{div, prelude::*, px, App, Context, Div, FontWeight, SharedString};
use gpui_component::spinner::Spinner;
use gpui_component::tooltip::Tooltip;
use gpui_component::Sizable as _;
use tora_core::db::storage::StoredAccount;
use tora_core::db::ImportStatus;
use tora_core::trackers::{TrackerDescriptor, TrackerFeature};

use super::{button, Group, Row, Settings};
use crate::app::sidebar::{avatar, confirm_sign_out};
use crate::features::history::import;
use crate::model::format::{grouped, plural};
use crate::store::session::{self, account_name, tracker_label};
use crate::store::{self, records};
use crate::ui::dialogs::ask;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, open_link, tag};

const FEATURES: [(TrackerFeature, &str); 9] = [
    (TrackerFeature::AiringSchedule, "Airing schedule"),
    (TrackerFeature::NextEpisode, "Next episode countdown"),
    (TrackerFeature::Characters, "Characters and voice actors"),
    (TrackerFeature::Staff, "Staff"),
    (TrackerFeature::Recommendations, "Recommendations"),
    (TrackerFeature::SourceMaterial, "Source manga or novel"),
    (TrackerFeature::CustomLists, "Custom lists"),
    (TrackerFeature::Following, "People you follow"),
    (TrackerFeature::ActivityHistory, "Activity import"),
];

fn support(trackers: &[TrackerDescriptor]) -> Div {
    let cell = || div().w(px(130.)).flex_none().flex().justify_center();
    let head = div()
        .flex()
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(c(TEXT_MUTED))
        .child(div().flex_1())
        .children(trackers.iter().map(|t| cell().child(t.name.clone())));
    let rows = FEATURES.into_iter().map(|(feature, label)| {
        div().flex().items_center().h(px(26.)).text_size(px(12.)).child(div().flex_1().child(label)).children(
            trackers.iter().map(|t| {
                let found = t.features.iter().find(|f| f.feature == feature);
                match found.map(|f| f.note.clone()) {
                    None => cell().child(icon("minus").size(px(13.)).text_color(c(TEXT_MUTED))),
                    Some(None) => cell().child(icon("check").size(px(14.)).text_color(c(EMERALD_400))),
                    Some(Some(note)) => cell().child(
                        div()
                            .id(SharedString::from(format!("{}-{label}", t.id)))
                            .aria_label(note.clone())
                            .tooltip(move |window, cx| Tooltip::new(note.clone()).build(window, cx))
                            .child(tag("partly", c(AMBER_400))),
                    ),
                }
            }),
        )
    });
    div().flex().flex_col().child(head).children(rows)
}

impl Settings {
    fn account(account: &StoredAccount, cx: &App) -> Div {
        let s = store::session(cx);
        let tracker = tracker_label(&account.tracker, cx);
        let name = account_name(account);
        let current = account.active;
        let signed_in = if current { s.signed_in() } else { account.signed_in };
        let mut about = vec![tracker.clone(), format!("{} anime", account.entries)];
        if !signed_in {
            about.push("signed out".into());
        }
        if account.unsent > 0 {
            about.push(format!("{} not sent yet", plural(account.unsent as usize, "change")));
        }
        let switching = s.switching.as_ref().is_some_and(|(t, id)| *t == account.tracker && *id == account.user_id);
        let busy = s.switching.is_some();
        let key = format!("{}-{}", account.tracker, account.user_id);
        let id = |what: &str| SharedString::from(format!("{what}-{key}"));
        let sign_in = {
            let (id_, name) = (account.tracker.clone(), tracker.clone());
            button(id("in"), "log-in", "Sign in").on_click(move |_, _, cx| session::sign_in(id_.clone(), name.clone(), cx))
        };
        let mut buttons = Vec::new();
        if current && signed_in {
            if let Some(url) = s.user_url() {
                buttons.push(button(id("profile"), "external-link", "Profile").on_click(move |_, _, cx| open_link(&url, cx)));
            }
            buttons.push(button(id("out"), "log-out", "Sign out").on_click(|_, window, cx| confirm_sign_out(window, cx)));
        } else if !signed_in {
            buttons.push(sign_in);
        } else if !busy {
            let to = account.clone();
            buttons.push(button(id("switch"), "arrow-right-left", "Switch").on_click(move |_, _, cx| session::switch_account(&to, cx)));
        }
        if !current && !busy {
            let gone = account.clone();
            let label = "Remove from this computer";
            buttons.push(
                button(id("remove"), "trash", "Remove")
                    .text_color(c(ROSE_400))
                    .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                    .on_click(move |_, window, cx| {
                        let tracker = tracker_label(&gone.tracker, cx);
                        let mut text = format!(
                            "This deletes the account's list, history and settings from this computer. Your {tracker} list is not affected."
                        );
                        if gone.unsent > 0 {
                            text += &format!(
                                " {} not sent to {tracker} yet will be lost: switch to the account first to send them.",
                                plural(gone.unsent as usize, "change")
                            );
                        }
                        let account = gone.clone();
                        let title = format!("Remove {} from this computer?", account_name(&gone));
                        ask(title, text, "Remove", true, move |cx| session::remove_account(&account, cx), window, cx);
                    }),
            );
        }
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .py(px(8.))
            .child(avatar(account.avatar_url.as_deref(), name.trim_start_matches('@'), &account.tracker, 34.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(name))
                            .when(current, |el| el.child(tag("in use", c(EMERALD_400)))),
                    )
                    .child(div().truncate().text_size(px(11.5)).text_color(c(TEXT_MUTED)).child(about.join(" · "))),
            )
            .when(switching, |el| el.child(Spinner::new().small()))
            .children(buttons)
    }

    pub(super) fn tracker(&mut self, cx: &mut Context<Self>) -> Vec<Group> {
        let s = store::session(cx);
        let mut accounts = s.accounts.clone();
        accounts.sort_by_key(|a| !a.active);
        let list = div().flex().flex_col().children(accounts.iter().map(|a| Self::account(a, cx))).when(accounts.is_empty(), |el| {
            el.child(div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child("No account yet: the list only lives on this computer."))
        });
        let trackers: Vec<TrackerDescriptor> = store::core(cx).trackers.descriptors();
        let waiting = s.signing_in.clone();
        let add = div().flex().gap(px(8.)).children(trackers.iter().map(|t| {
            let (id, name) = (t.id.clone(), t.name.clone());
            let label = if waiting.as_ref() == Some(&t.id) { format!("Waiting for {name}…") } else { t.name.clone() };
            button(SharedString::from(format!("add-{id}")), "plus", label)
                .on_click(move |_, _, cx| session::sign_in(id.clone(), name.clone(), cx))
        }));
        let format = s.score_format;
        let tracker = s.tracker_name();
        let example = format.label_of(85.);
        let history = self.imported(cx);
        let mut groups = vec![
            Group {
                title: "Accounts",
                rows: vec![
                    Row::wide("Accounts", "Each account keeps its own list and history on this computer.", list),
                    Row::new(
                        "Add an account",
                        "Signs in with the account your browser is signed in to: sign out there first to add another.",
                        add,
                    ),
                ],
            },
            Group {
                title: "Tracker",
                rows: vec![
                    Row::new(
                        "Score format",
                        format!("Comes from your {tracker} account; it is changed there and follows with the next sync."),
                        div().flex_none().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(example),
                    ),
                    Row::wide("What each tracker supports", "What the tracker in use lacks is hidden or turned off.", support(&trackers)),
                ],
            },
        ];
        groups.extend(history);
        groups
    }

    /// Bringing the user's activity on the tracker into the history.
    fn imported(&self, cx: &Context<Self>) -> Option<Group> {
        if !records::supported(cx) {
            return None;
        }
        let tracker = store::session(cx).tracker_name();
        let r = store::records(cx);
        let done = r.status.state.status == ImportStatus::Done;
        let keep = store::session(cx).settings.anilist_history_enabled;
        let mut rows = Vec::new();
        let control = match import::strip(cx) {
            Some(strip) => strip,
            None if done => {
                let dates = store::session(cx).dates();
                let mut text = format!("{} episodes imported", grouped(r.status.episode_count as u64));
                if let Some(at) = r.status.state.last_refreshed_at.or(r.status.state.finished_at) {
                    text += &format!(", last read {}", dates.exact(at));
                }
                let refreshing = r.refreshing;
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().text_size(px(12.5)).child(text))
                    .when(refreshing, |el| el.child(Spinner::new().small()))
                    .when(!refreshing && store::session(cx).signed_in(), |el| {
                        el.child(button("history-now", "refresh-cw", "Update now").on_click(|_, _, cx| records::refresh(cx)))
                    })
            }
            None => div().text_size(px(12.5)).text_color(c(TEXT_MUTED)).child(format!("Sign in to {tracker} to import it.")),
        };
        rows.push(Row::wide(
            "Imported history",
            format!("What you watched before Tora, from your activity on {tracker}. It stays on this computer and is never sent anywhere."),
            control,
        ));
        if done {
            rows.push(Row::new(
                "Keep it updated",
                format!("Adds what you mark as watched elsewhere, after each sync with {tracker}."),
                super::playback::toggle("keep-history", keep, |s, on| s.anilist_history_enabled = on),
            ));
        }
        if r.has_import() && !r.status.active {
            let delete = button("history-delete", "trash", "Delete").text_color(c(ROSE_400)).on_click(move |_, window, cx| {
                let title = "Delete the imported history?";
                let text = format!("Your activity on {tracker} and what Tora logged itself stay as they are.");
                ask(title, text, "Delete", true, records::clear, window, cx);
            });
            rows.push(Row::new("Delete the imported history", "It can be imported again.", delete));
        }
        Some(Group { title: "History", rows })
    }
}
