//! How a playing episode is found and when it updates the list.

use gpui::{div, prelude::*, px, App, Context, SharedString, Window};
use tora_core::db::AppSettings;
use tora_core::detection::source::known_players;

use super::fields::Text;
use super::{switch, Group, Row, Settings};
use crate::store::{self, prefs, session};
use crate::ui::theme::*;
use crate::ui::widgets::{segmented, text_button};

const DELAY: std::ops::RangeInclusive<u64> = 2..=600;

/// A setting that is on or off.
pub(super) fn toggle(id: &'static str, on: bool, set: fn(&mut AppSettings, bool)) -> impl IntoElement {
    switch(id, id, on, move |on, cx| session::change_settings(cx, |s| set(s, on)))
}

fn set_players(ids: Vec<String>, on: bool, cx: &mut App) {
    session::change_settings(cx, |s| {
        for player in known_players().into_iter().filter(|p| ids.contains(&p.id)) {
            match s.players.iter_mut().find(|p| p.id == player.id) {
                Some(p) => p.enabled = on,
                None => s.players.push(tora_core::detection::anisthesia::PlayerDefinition { enabled: on, ..player }),
            }
        }
    });
}

impl Settings {
    pub(super) fn playback(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let s = store::session(cx).settings.clone();
        let auto = s.update_mode != "manual";
        let modes: [(String, SharedString); 2] = [("auto".into(), "Automatic".into()), ("manual".into(), "Ask me".into())];
        let delay = Text {
            key: "delay",
            label: "Update after, in seconds",
            value: s.recognition_delay_seconds.to_string(),
            placeholder: "120",
            save: |text, cx| match text.parse::<u64>() {
                Ok(n) => session::change_settings(cx, |s| s.recognition_delay_seconds = n.clamp(*DELAY.start(), *DELAY.end())),
                // Back to what is saved
                Err(_) => session::change_settings(cx, |_| {}),
            },
        };
        let delay = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(c(TEXT_SECONDARY))
            .child(div().w(px(74.)).child(self.text(delay, window, cx)))
            .child("seconds");
        let player = Text {
            key: "player",
            label: "Open episodes with",
            value: s.custom_media_player_path.clone(),
            placeholder: "The system's player for the file",
            save: |text, cx| session::change_settings(cx, |s| s.custom_media_player_path = text),
        };
        let player = self.path(player, false, window, cx);

        let known = known_players();
        let on = |id: &str| s.players.iter().find(|p| p.id == id).is_none_or(|p| p.enabled);
        let count = known.iter().filter(|p| on(&p.id)).count();
        let all: Vec<String> = known.iter().map(|p| p.id.clone()).collect();
        let none = all.clone();
        let players = known.iter().map(|p| {
            let (id, name) = (p.id.clone(), SharedString::from(p.name.clone()));
            div()
                .flex()
                .items_center()
                .gap(px(9.))
                .h(px(28.))
                .child(
                    gpui_component::switch::Switch::new(SharedString::from(format!("player-{id}")))
                        .checked(on(&p.id))
                        .accessibility_label(name.clone())
                        .on_change(move |on, _, cx| set_players(vec![id.clone()], *on, cx)),
                )
                .child(div().text_size(px(12.5)).truncate().child(name))
        });
        let players = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .child(text_button("players-all", "Turn all on").on_click(move |_, _, cx| set_players(all.clone(), true, cx)))
                    .child(text_button("players-none", "Turn all off").on_click(move |_, _, cx| set_players(none.clone(), false, cx))),
            )
            .child(div().grid().grid_cols(3).gap_x(px(12.)).children(players));

        let detecting = s.recognition_enabled;
        let mac = cfg!(target_os = "macos");
        let p = store::prefs(cx);
        let (mini, told) = (p.mini_player, p.notify_episodes);
        vec![
            Group {
                title: "List updates",
                rows: vec![
                    Row::new(
                        "Update mode",
                        "Ask me: Now Playing shows a button for each episode.",
                        segmented("update-mode", modes, &s.update_mode, |mode, cx| {
                            session::change_settings(cx, |s| s.update_mode = mode)
                        }),
                    ),
                    Row::new("Update after", "", delay).under(auto),
                    Row::new(
                        "Wait for the player to close",
                        "Updates when the episode is over, not in the middle of it.",
                        toggle("wait-close", s.update_wait_for_close, |s, on| s.update_wait_for_close = on),
                    )
                    .under(auto),
                    Row::new(
                        "Only count while the player is in front",
                        "",
                        toggle("in-front", s.update_require_focus, |s, on| s.update_require_focus = on),
                    )
                    .under(auto),
                ],
            },
            Group {
                title: "Detection",
                rows: vec![
                    Row::new(
                        "Detect media players",
                        if mac {
                            "Experimental on the Mac: finds the video files players have open. It doesn't notice a pause."
                        } else {
                            "Recognizes the episode a video player shows. Leave it off while the other Tora does the same."
                        },
                        toggle("detect", detecting, |s, on| s.recognition_enabled = on),
                    ),
                    Row::new(
                        "Only files in my library",
                        "Ignores streams and videos outside the library folders.",
                        toggle("library-only", s.recognition_library_only, |s, on| s.recognition_library_only = on),
                    )
                    .under(detecting),
                    Row::new(
                        "Open Now Playing for a known episode",
                        "",
                        toggle("focus-matched", s.now_playing_focus_matched, |s, on| s.now_playing_focus_matched = on),
                    )
                    .under(detecting),
                    Row::new(
                        "Open Now Playing for an unknown file",
                        "To link it to its anime.",
                        toggle("focus-unmatched", s.now_playing_focus_unmatched, |s, on| s.now_playing_focus_unmatched = on),
                    )
                    .under(detecting),
                    Row::wide("Players", format!("{count} of {} are watched for.", known.len()), players).under(detecting),
                ],
            },
            Group {
                title: "While playing",
                rows: vec![
                    Row::new(
                        "Small playback window",
                        "Stays over the other windows while something plays.",
                        switch("mini-player", "Small playback window", mini, |on, cx| prefs::edit(cx, |p| p.mini_player = on)),
                    ),
                    Row::new(
                        "Show it on Discord",
                        "“Watching …” with the cover and the episode.",
                        toggle("discord", s.discord_presence_enabled, |s, on| s.discord_presence_enabled = on),
                    ),
                    Row::wide("Open episodes with", "", player),
                ],
            },
            Group {
                title: "New episodes",
                rows: vec![Row::new(
                    "Tell me when the next episode is on disk",
                    if mac {
                        "For anime you are watching. While Tora isn't in front, only the installed app can send notifications."
                    } else {
                        "For anime you are watching."
                    },
                    switch("notify", "Tell me when the next episode is on disk", told, |on, cx| {
                        prefs::edit(cx, |p| p.notify_episodes = on)
                    }),
                )],
            },
        ]
    }
}
