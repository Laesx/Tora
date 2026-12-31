//! What a player shows, as the engine tells it, and what the user does about it.

use gpui::App;
use tora_core::detection::anisthesia::DetectedMediaSession;

use super::{actions, list, nav, run, session, toast, Tone};
use crate::app::notify;
use crate::model::navigation::Tab;
use crate::model::playing::{new_on_disk, same_file, title};

/// More anime than this with new episodes at once are told in one line
const TOLD_ONE_BY_ONE: usize = 3;

#[derive(Default)]
pub struct Playing {
    pub session: Option<DetectedMediaSession>,
    /// The banner was closed for the file that plays
    pub hidden: bool,
    /// An update or a link is being saved
    pub busy: bool,
    /// "Watching Frieren · Ep 5", for the tray
    pub label: Option<String>,
}

impl Playing {
    /// The episode of `id` that plays now.
    pub fn episode_of(&self, id: i64) -> Option<u32> {
        self.session.as_ref().filter(|s| s.matched_anime_id == Some(id))?.parsed.episode_number
    }
}

fn edit(cx: &mut App, change: impl FnOnce(&mut Playing)) {
    super::playing_entity(cx).update(cx, |p, cx| {
        change(p);
        cx.notify();
    });
}

/// Something may have been playing before the interface was there to hear it.
pub fn load(cx: &mut App) {
    if let Some(now) = super::core(cx).playback_session() {
        changed(Some(now), cx);
    }
}

pub fn changed(now: Option<DetectedMediaSession>, cx: &mut App) {
    let before = super::playing(cx).session.clone();
    let new = now.as_ref().filter(|s| before.as_ref().is_none_or(|b| !same_file(b, s)));
    let matched = new.map(|s| s.matched_anime_id.is_some());
    let updated = now.as_ref().filter(|s| s.auto_synced && before.as_ref().is_none_or(|b| !b.auto_synced)).cloned();
    edit(cx, |p| {
        p.hidden &= matched.is_none();
        p.session = now;
    });
    if let Some(matched) = matched {
        let settings = &session(cx).settings;
        let shown = if matched { settings.now_playing_focus_matched } else { settings.now_playing_focus_unmatched };
        // Not while something is being typed or set
        if shown && !super::nav(cx).settings && !super::nav(cx).palette {
            nav::open_tab(Tab::NowPlaying, cx);
        }
    }
    if let Some(s) = updated {
        scrobbled(&s, cx);
    }
}

/// The engine updated the list.
pub fn scrobbled(s: &DetectedMediaSession, cx: &mut App) {
    list::reload(s.matched_anime_id.into_iter().collect(), cx);
    if let Some(episode) = s.parsed.episode_number {
        toast(cx, Tone::Success, format!("Updated {} to episode {episode}", name(s, cx)));
    }
}

/// In the language of the settings.
pub fn name(s: &DetectedMediaSession, cx: &App) -> String {
    let listed = s.matched_anime_id.filter(|id| super::list(cx).get(*id).is_some()).map(|id| actions::title(id, cx));
    listed.unwrap_or_else(|| title(s).to_string())
}

pub fn set_label(label: Option<String>, cx: &mut App) {
    edit(cx, |p| p.label = label);
}

/// Closes the banner until another file plays.
pub fn hide(cx: &mut App) {
    edit(cx, |p| p.hidden = true);
}

/// A call that changes the session: no event follows, its answer is the news.
fn answered(result: Result<Option<DetectedMediaSession>, String>, cx: &mut App) {
    edit(cx, |p| p.busy = false);
    match result {
        Ok(now) => changed(now, cx),
        Err(e) => toast(cx, Tone::Error, e),
    }
}

/// Manual mode: update the list to the playing episode.
pub fn confirm(cx: &mut App) {
    if super::playing(cx).busy {
        return;
    }
    edit(cx, |p| p.busy = true);
    run(cx, |core| async move { core.confirm_playback_update().await }, answered);
}

/// The playing file is this anime: its title becomes one of the anime's own from now on.
pub fn link(id: i64, cx: &mut App) {
    let p = super::playing(cx);
    let Some(s) = p.session.as_ref().filter(|_| !p.busy) else { return };
    let known = [s.parsed.anime_title.trim(), s.cleaned_media_title.trim()];
    let Some(alias) = known.into_iter().find(|t| !t.is_empty()).map(str::to_string) else { return };
    edit(cx, |p| p.busy = true);
    let sent = alias.clone();
    run(cx, move |core| async move { core.link_playing_episode(id, sent).await }, move |result, cx| {
        if result.is_ok() {
            toast(cx, Tone::Success, format!("“{alias}” is {} from now on", actions::title(id, cx)));
            // Its other files are matched too
            list::load(cx);
        }
        answered(result, cx);
    });
}

pub fn toggle_detection(cx: &mut App) {
    // The settings come back as an event
    run(cx, |core| async move { core.toggle_detection().await }, |result, cx| {
        if let Err(e) = result {
            toast(cx, Tone::Error, format!("Player detection could not be changed: {e}"));
        }
    });
}

/// Files came or went. Episodes that can be watched since are told.
pub fn library_changed(ids: Vec<i64>, cx: &mut App) {
    let l = super::list(cx);
    let before: Vec<_> = ids.iter().filter_map(|id| l.get(*id).cloned()).collect();
    list::reload_then(ids, move |cx| {
        if !super::prefs(cx).notify_episodes {
            return;
        }
        let l = super::list(cx);
        let new: Vec<(i64, u32)> =
            before.iter().filter_map(|b| Some((b.id, new_on_disk(b, l.get(b.id)?)?))).collect();
        if new.len() > TOLD_ONE_BY_ONE {
            return notify::post("episodes", "New episodes are ready", format!("{} anime you watch", new.len()), None, cx);
        }
        for (id, episode) in new {
            let body = format!("Episode {episode} is ready to watch");
            notify::post(&format!("episode:{id}:{episode}"), &actions::title(id, cx), body, Some("Play"), cx);
        }
    }, cx);
}
