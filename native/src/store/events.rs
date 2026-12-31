//! The engine's events, on the main thread and in order: each one updates the stores.

use futures::channel::mpsc::UnboundedReceiver;
use futures::StreamExt as _;
use gpui::App;
use tora_core::events::CoreEvent;
use tora_core::library::progress::{ScanProgress, ScanResult};
use tora_core::sync::SyncSummary;

use super::activity::{self, End};
use super::{list, nav, playing, records, session, toast, torrents, Tone};
use crate::model::dates::now_unix;
use crate::model::format::{duration_ms, unreachable};
use crate::model::scores::ScoreFormat;

pub fn listen(mut events: UnboundedReceiver<CoreEvent>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Some(first) = events.next().await {
            // What piled up is one update, so one redraw
            cx.update(|cx| {
                handle(first, cx);
                while let Ok(next) = events.try_recv() {
                    handle(next, cx);
                }
            });
        }
    })
    .detach();
}

fn handle(event: CoreEvent, cx: &mut App) {
    match event {
        CoreEvent::LibraryChanged(summary) => {
            playing::library_changed(summary.changed_anime_ids, cx);
            // Their file counts, seen only there; opening Settings reads them again
            if super::nav(cx).settings {
                session::reload_folders(cx);
            }
        }
        CoreEvent::ScanProgress(progress) => scan(progress, cx),
        CoreEvent::LibraryStatusChanged(status) => {
            let changed = status.changed_anime_ids.clone();
            session::set_library_status(status, cx);
            list::reload(changed, cx);
        }
        CoreEvent::SyncStarted { .. } => session::edit(cx, |s| s.syncing = true),
        CoreEvent::SyncProgress(progress) => activity::sync_progress(progress, cx),
        CoreEvent::ListSynced(summary) => synced(summary, cx),
        CoreEvent::SyncFailed { message, .. } => {
            session::edit(cx, |s| s.syncing = false);
            let lost = unreachable(&message);
            if activity::sync_end(Err(lost.clone().unwrap_or_else(|| message.clone())), cx) != End::Held {
                let name = super::session(cx).tracker_name();
                toast(cx, Tone::Error, lost.unwrap_or_else(|| format!("{name} sync failed: {message}")));
            }
        }
        CoreEvent::SyncError(info) => {
            let name = super::session(cx).tracker_name();
            let what = if info.title.is_empty() { String::new() } else { format!(" for {}", info.title) };
            toast(cx, Tone::Error, match unreachable(&info.message) {
                Some(lost) => format!("{lost}. The change{what} is sent later"),
                None => format!("{name} sync failed{what}: {}. It is tried again later", info.message),
            });
        }
        CoreEvent::AuthInvalid { message } => {
            let name = super::session(cx).tracker_name();
            toast(cx, Tone::Error, format!("{name} no longer accepts your sign-in: {message}. Sign in again"));
            session::reload_tracker(cx);
        }
        CoreEvent::AccountSwitched(switch) => {
            list::switched(cx);
            nav::reset(cx);
            records::load(cx);
            session::reload_score_format(cx);
            session::edit(cx, |s| s.last_synced = None);
            let first = if switch.new_account { ". Its list is being downloaded" } else { "" };
            toast(cx, Tone::Info, format!("Switched to @{}{first}", switch.username));
        }
        CoreEvent::EntrySynced(entry) => {
            if super::list(cx).get(entry.id).is_some() {
                list::apply(vec![*entry], &[], cx);
            }
        }
        CoreEvent::AuthUpdated(account) => {
            if super::session(cx).signing_in.is_some() {
                toast(cx, Tone::Success, format!("Signed in as @{}", account.username));
            }
            session::edit(cx, |s| s.signing_in = None);
            session::reload_tracker(cx);
            session::reload_accounts(cx);
        }
        CoreEvent::SettingsChanged(settings) => session::set_settings(*settings, cx),
        CoreEvent::RelationsUpdated { last_modified } => {
            toast(cx, Tone::Info, format!("Anime relations updated ({last_modified})"));
        }
        CoreEvent::PlaybackChanged(now) => playing::changed(now.map(|s| *s), cx),
        CoreEvent::PlaybackScrobbled(session) => {
            playing::scrobbled(&session, cx);
            records::changed(cx);
        }
        CoreEvent::HistoryProgress(status) => records::progress(status, cx),
        CoreEvent::HistoryUpdated { .. } => records::load(cx),
        CoreEvent::NowPlayingLabel(label) => playing::set_label(label, cx),
        CoreEvent::TorrentFeedsRefreshed { .. } => torrents::refreshed(cx),
        CoreEvent::TorrentsAutoDownloaded(result) => torrents::auto_downloaded(result, cx),
    }
}

/// "12 new · 2 removed", or nothing when the scan found nothing to change.
pub fn scan_changes(result: &ScanResult, progress: &ScanProgress) -> Vec<String> {
    use tora_core::library::progress::FolderState;
    let offline = progress.folders.iter().filter(|f| matches!(f.state, FolderState::Offline | FolderState::Lost)).count();
    [(result.new_files, "new"), (result.removed_files, "removed"), (offline, "offline")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect()
}

fn scan(progress: ScanProgress, cx: &mut App) {
    let ended = progress.result.clone().map(|result| (result, progress.clone()));
    if !super::prefs(cx).library {
        return;
    }
    let end = activity::scan_progress(progress, cx);
    let (Some((result, progress)), Some(end)) = (ended, end) else { return };
    session::reload_folders(cx);
    match (&result.error, end) {
        (_, End::Held) => {}
        (Some(e), _) => toast(cx, Tone::Error, format!("Library scan failed: {e}")),
        (None, End::Shown) => {
            let mut parts = vec![format!("Scanned {} files in {}", result.files, duration_ms(result.elapsed_ms))];
            parts.extend(scan_changes(&result, &progress));
            toast(cx, Tone::Success, parts.join(" · "));
        }
        (None, End::Unseen) => {}
    }
}

/// What a pull changed, in short parts; none when nothing did.
fn describe(summary: &SyncSummary, tracker: &str) -> Vec<String> {
    let mut parts: Vec<String> = [
        (summary.added, "added".to_string()),
        (summary.updated_from_remote, "updated".into()),
        (summary.deleted, "removed".into()),
        (summary.pushed, "sent".into()),
        (summary.remote_deleted, format!("deleted on {tracker}")),
        (summary.push_failed, "could not be sent (tried again later)".into()),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    if let Some(reason) = &summary.deletion_skipped_reason {
        parts.push(format!("removals skipped: {reason}"));
    }
    parts
}

fn synced(summary: SyncSummary, cx: &mut App) {
    let name = super::session(cx).tracker_name();
    let asked = super::session(cx).sync_asked;
    let parts = describe(&summary, &name);
    let failed = summary.push_failed > 0;
    session::edit(cx, |s| {
        s.syncing = false;
        s.last_synced = Some(now_unix());
        if let Some(format) = &summary.score_format {
            s.score_format = ScoreFormat::parse(format);
        }
    });
    if summary.custom_lists_changed {
        list::reload_lists(cx);
    }
    list::apply(summary.changed, &summary.removed_ids, cx);

    // Its card shows the result when it was on screen; changes that weren't sent get a toast of their own
    let text = if parts.is_empty() { "No changes".into() } else { parts.join(" · ") };
    let end = activity::sync_end(Ok((!failed).then_some(text)), cx);
    if end == End::Held {
        return;
    }
    if !parts.is_empty() {
        let tone = if failed { Tone::Error } else { Tone::Success };
        toast(cx, tone, format!("{name} sync: {}", parts.join(", ")));
    } else if end == End::Shown || asked {
        toast(cx, Tone::Info, format!("{name} sync: everything is up to date"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_pull_changed() {
        let summary = SyncSummary { added: 3, deleted: 1, push_failed: 2, ..Default::default() };
        assert_eq!(describe(&summary, "AniList"), ["3 added", "1 removed", "2 could not be sent (tried again later)"]);
        assert!(describe(&SyncSummary::default(), "AniList").is_empty());
    }
}
