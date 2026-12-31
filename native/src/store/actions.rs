//! What can be done with an anime outside the list itself: play, open its folder or page, copy.

use gpui::{App, ClipboardItem};
use tora_core::db::{AnimeEntry, LocalEpisodeFile};

use super::{list, prefs, run, session, toast, Tone};
use crate::model::releases::pick_file;

/// "Show in Finder" on the Mac, "Open Folder" elsewhere.
pub const OPEN_FOLDER: &str = if cfg!(target_os = "macos") { "Show in Finder" } else { "Open Folder" };

pub fn title(id: i64, cx: &App) -> String {
    list(cx).known(id).map(|a| session(cx).titles().title(a).to_string()).unwrap_or_default()
}

/// It has a folder or files on this computer, and the library is in use.
pub fn has_folder(a: &AnimeEntry, cx: &App) -> bool {
    prefs(cx).library && (a.local_episode_count > 0 || a.custom_folder.is_some())
}

/// The files of an anime, read again each time: they can change at any moment.
pub fn files(id: i64, cx: &mut App, done: impl FnOnce(Vec<LocalEpisodeFile>, &mut App) + 'static) {
    if !prefs(cx).library {
        // Later, as with files: who asks is often in the middle of an update
        return cx.defer(move |cx| done(Vec::new(), cx));
    }
    run(
        cx,
        move |core| async move { core.blocking(move |db| db.list_local_episodes(Some(id))).await },
        |files, cx| match files {
            Ok(files) => done(files, cx),
            Err(e) => toast(cx, Tone::Error, format!("The files could not be read: {e}")),
        },
    );
}

pub fn play_file(path: String, what: String, cx: &mut App) {
    run(cx, |core| async move { core.play_file(path).await }, move |played, cx| match played {
        Ok(()) => toast(cx, Tone::Info, format!("Playing {what}")),
        Err(e) => toast(cx, Tone::Error, e),
    });
}

pub fn play_episode(id: i64, episode: u32, cx: &mut App) {
    if !prefs(cx).library {
        return toast(cx, Tone::Info, "Anime on this computer is turned off in the settings");
    }
    let l = list(cx);
    let Some(a) = l.get(id) else { return };
    let (total, pinned) = (a.episodes, l.pins.get(&id).cloned());
    let title = title(id, cx);
    files(id, cx, move |files, cx| {
        let file = pick_file(&files, episode, total, pinned.as_deref())
            // A film's file often has no number
            .or_else(|| files.first().filter(|_| episode == 1 && files.len() == 1).cloned());
        match file {
            Some(file) => play_file(file.file_path, format!("{title} · Episode {episode}"), cx),
            None => toast(cx, Tone::Error, format!("Episode {episode} of {title} is not on this computer")),
        }
    });
}

/// The episode after the progress; the first one again once everything was watched.
pub fn next_episode(id: i64, cx: &App) -> Option<u32> {
    let a = list(cx).get(id)?;
    let finished = a.episodes.is_some_and(|total| a.user_progress >= total);
    Some(if finished { 1 } else { a.user_progress + 1 })
}

pub fn play_next(id: i64, cx: &mut App) {
    if let Some(episode) = next_episode(id, cx) {
        play_episode(id, episode, cx);
    }
}

pub fn open_folder(id: i64, cx: &mut App) {
    let folder = list(cx).get(id).and_then(|a| a.custom_folder.clone()).filter(|f| !f.trim().is_empty());
    if let Some(folder) = folder {
        return reveal(folder, cx);
    }
    let title = title(id, cx);
    files(id, cx, move |files, cx| match files.into_iter().next() {
        Some(file) => reveal(file.file_path, cx),
        None => toast(cx, Tone::Error, format!("{title} has no folder on this computer")),
    });
}

pub fn reveal(path: String, cx: &mut App) {
    // A share that went away can take long to say so
    let show = |core: std::sync::Arc<tora_core::app::AppCore>| async move {
        core.blocking(move |_| tora_core::system::reveal(&path)).await
    };
    run(cx, show, |shown, cx| {
        if let Err(e) = shown {
            toast(cx, Tone::Error, e);
        }
    });
}

pub fn open_page(id: i64, cx: &mut App) {
    let Some(url) = session(cx).anime_url(id) else { return };
    if let Err(e) = tora_core::system::open_url(&url) {
        toast(cx, Tone::Error, e);
    }
}

pub fn copy_titles(ids: &[i64], cx: &mut App) {
    let titles: Vec<String> = ids.iter().map(|id| title(*id, cx)).collect();
    let what = if let [one] = &titles[..] { format!("Copied {one}") } else { format!("Copied {} titles", titles.len()) };
    cx.write_to_clipboard(ClipboardItem::new_string(titles.join("\n")));
    toast(cx, Tone::Info, what);
}
