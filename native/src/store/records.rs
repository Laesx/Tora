//! The user's own activity on the tracker, imported into the history: how far it is, and what can be done.

use gpui::App;
use tora_core::db::{AniListHistoryStatus, ImportStatus};
use tora_core::trackers::TrackerFeature;

use super::{records_entity, run, session, toast, Tone};
use crate::model::format::{grouped, unreachable};

#[derive(Default)]
pub struct Records {
    pub status: AniListHistoryStatus,
    /// Goes up when the history has other rows than before
    pub version: u64,
    pub refreshing: bool,
}

impl Records {
    /// The tracker in use can do it, and somebody is signed in to it (or was).
    pub fn has_import(&self) -> bool {
        self.status.activity_count > 0
    }
}

pub fn supported(cx: &App) -> bool {
    session(cx).supports(TrackerFeature::ActivityHistory)
}

/// Whether imported activity is part of the history: never that of another tracker's account.
pub fn shown(cx: &App) -> bool {
    supported(cx) && (super::records(cx).has_import() || session(cx).settings.anilist_history_enabled)
}

fn edit(cx: &mut App, change: impl FnOnce(&mut Records)) {
    records_entity(cx).update(cx, |r, cx| {
        change(r);
        cx.notify();
    });
}

pub fn load(cx: &mut App) {
    run(cx, |core| async move { core.sync.history_status().await }, |status, cx| {
        if let Ok(status) = status {
            edit(cx, |r| {
                r.status = status;
                r.version += 1;
            });
        }
    });
}

/// A page was stored, or the import started, paused or ended.
pub fn progress(status: AniListHistoryStatus, cx: &mut App) {
    let before = super::records(cx).status.state.status;
    let done = status.state.status == ImportStatus::Done && !matches!(before, ImportStatus::Done | ImportStatus::Idle);
    let episodes = status.episode_count;
    edit(cx, |r| {
        r.status = status;
        r.version += 1;
    });
    if done {
        toast(cx, Tone::Success, format!("{} history imported: {} episodes", session(cx).tracker_name(), grouped(episodes as u64)));
    }
}

/// Rows were added after a sync, or a playback was logged.
pub fn changed(cx: &mut App) {
    edit(cx, |r| r.version += 1);
}

pub fn start(cx: &mut App) {
    if !session(cx).settings.anilist_history_enabled {
        session::change_settings(cx, |s| s.anilist_history_enabled = true);
    }
    run(cx, |core| async move { core.start_history_import().await }, |status, cx| match status {
        Ok(status) => edit(cx, |r| r.status = status),
        Err(e) => toast(cx, Tone::Error, format!("The import could not start: {}", unreachable(&e).unwrap_or(e))),
    });
}

pub fn pause(cx: &mut App) {
    super::core(cx).sync.pause_history_import();
}

pub fn refresh(cx: &mut App) {
    if super::records(cx).refreshing {
        return;
    }
    edit(cx, |r| r.refreshing = true);
    run(cx, |core| async move { core.sync.refresh_history("asked").await }, |added, cx| {
        edit(cx, |r| r.refreshing = false);
        match added {
            Ok(0) => toast(cx, Tone::Success, "The history is up to date"),
            Ok(n) => toast(cx, Tone::Success, format!("{n} new from {}", session(cx).tracker_name())),
            Err(e) => toast(cx, Tone::Error, format!("The history could not be updated: {}", unreachable(&e).unwrap_or(e))),
        }
        load(cx);
    });
}

pub fn clear(cx: &mut App) {
    run(cx, |core| async move { core.sync.clear_history_import().await }, |result, cx| match result {
        Ok(()) => {
            session::change_settings(cx, |s| s.anilist_history_enabled = false);
            toast(cx, Tone::Info, "The imported history is deleted");
            load(cx);
        }
        Err(e) => toast(cx, Tone::Error, format!("The imported history could not be deleted: {e}")),
    });
}
