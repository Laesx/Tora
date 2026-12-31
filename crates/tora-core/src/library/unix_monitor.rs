//! The library watcher outside Windows (FSEvents on macOS, inotify on Linux, through `notify`). It feeds the
//! same worker as the Windows one ([`MonitorMsg`]) and keeps the same rules: a folder that can't be read is
//! offline, is checked again every so often, and is rescanned once it is back.
//!
//! These systems say *where* something happened more reliably than *what* (FSEvents merges the events of a
//! path), so the watcher only passes the paths on, and [`settle`] looks at what is there now.

use super::scanner::{
    exact_path, has_rows_below, is_hidden_name, is_video_file, DirectoryChangeAction, DirectoryChangeEvent, MonitorMsg,
};
use crate::db::{key_within, normalize_dir_key, Database, LibraryFolder};
use notify::event::{EventKind, ModifyKind};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a folder may take to answer before it counts as offline. A dead network mount can block for
/// minutes: its check is left behind on its own thread.
const PROBE_WAIT: Duration = Duration::from_secs(5);

pub(super) enum Control {
    /// Library folders were added or removed
    Reload,
    /// Check the offline folders, and the watched ones on a network drive, now
    Retry,
    /// Something happened to this folder itself (moved, deleted, its disk ejected)
    Check(i64),
}

struct Watched {
    folder: LibraryFolder,
    _watcher: RecommendedWatcher,
}

struct Monitor {
    db: Arc<Database>,
    tx: Sender<MonitorMsg>,
    control: Sender<Control>,
    check_watched: fn(&str) -> bool,
    watched: HashMap<i64, Watched>,
    offline: HashMap<i64, LibraryFolder>,
    /// Folders whose check hasn't answered yet
    pending: Arc<Mutex<HashSet<String>>>,
}

/// Whether the folder can be listed. Reading it, not only finding it: macOS shows folders it doesn't let the
/// app read.
pub(super) fn readable(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok()
}

/// `path` below `root`, for a path the system reported under the folder's real location.
fn below(path: &Path, real_root: &Path, root: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(real_root).or_else(|_| path.strip_prefix(root)).ok()?;
    Some(if rest.as_os_str().is_empty() { root.to_path_buf() } else { root.join(rest) })
}

impl Monitor {
    fn probe(&self, path: &str) -> bool {
        if !self.pending.lock().unwrap().insert(path.to_string()) {
            return false;
        }
        let (tx, rx) = mpsc::channel();
        let (pending, owned) = (self.pending.clone(), path.to_string());
        std::thread::spawn(move || {
            let ok = readable(Path::new(&owned));
            pending.lock().unwrap().remove(&owned);
            let _ = tx.send(ok);
        });
        rx.recv_timeout(PROBE_WAIT).unwrap_or(false)
    }

    /// Watches the folder; false when it can't be read or watched.
    fn watch(&mut self, folder: &LibraryFolder) -> bool {
        if !self.probe(&folder.path) {
            return false;
        }
        let root = PathBuf::from(&folder.path);
        let real_root = root.canonicalize().unwrap_or_else(|_| root.clone());
        let (id, tx, control, real) = (folder.id, self.tx.clone(), self.control.clone(), real_root.clone());
        let on_event = move |event: notify::Result<notify::Event>| {
            let event = match event {
                Ok(event) => event,
                Err(e) => {
                    log::warn!(target: "library", "watcher of {}: {}", root.display(), e);
                    let _ = control.send(Control::Check(id));
                    return;
                }
            };
            if event.need_rescan() {
                let _ = tx.send(MonitorMsg::Rescan(id));
            }
            let moved = matches!(
                event.kind,
                EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
            );
            if !moved {
                return;
            }
            let paths: Vec<PathBuf> = event.paths.iter().filter_map(|p| below(p, &real, &root)).collect();
            if paths.contains(&root) {
                let _ = control.send(Control::Check(id));
            }
            let paths: Vec<_> = paths.into_iter().filter(|p| *p != root).map(|p| (id, p)).collect();
            if !paths.is_empty() {
                let _ = tx.send(MonitorMsg::Touched(paths));
            }
        };
        let watcher = notify::recommended_watcher(on_event).and_then(|mut watcher| {
            watcher.watch(&real_root, RecursiveMode::Recursive)?;
            Ok(watcher)
        });
        match watcher {
            Ok(watcher) => {
                self.watched.insert(folder.id, Watched { folder: folder.clone(), _watcher: watcher });
                true
            }
            Err(e) => {
                log::warn!(target: "library", "{} can't be watched: {}", folder.path, e);
                false
            }
        }
    }

    fn mark(&self, folder_id: i64, offline: bool) {
        if self.db.set_folder_offline(folder_id, offline) {
            let _ = self.tx.send(MonitorMsg::Status(folder_id));
        }
    }

    fn lose(&mut self, folder: LibraryFolder) {
        log::info!(target: "library", "{} can't be read: offline", folder.path);
        self.watched.remove(&folder.id);
        self.mark(folder.id, true);
        self.offline.insert(folder.id, folder);
    }

    /// Follows the library's folders: the ones that stayed keep their watcher.
    fn load(&mut self) {
        let folders = match self.db.library_folder_rows() {
            Ok(folders) => folders,
            Err(e) => return log::warn!(target: "library", "watcher: {}", e),
        };
        let wanted: HashMap<i64, LibraryFolder> =
            folders.into_iter().filter(|f| f.enabled).map(|f| (f.id, f)).collect();
        let same = |folder: &LibraryFolder| wanted.get(&folder.id).is_some_and(|f| f.path == folder.path);
        self.watched.retain(|_, w| same(&w.folder));
        self.offline.retain(|_, f| same(f));
        for id in self.db.retain_offline_folders(&wanted.keys().copied().collect()) {
            let _ = self.tx.send(MonitorMsg::Status(id));
        }
        for (id, folder) in wanted {
            if self.watched.contains_key(&id) || self.offline.contains_key(&id) {
                continue;
            }
            if self.watch(&folder) {
                self.mark(id, false);
            } else {
                self.lose(folder);
            }
        }
    }

    fn check(&mut self, folder: LibraryFolder) {
        if !self.probe(&folder.path) {
            self.lose(folder);
        }
    }

    fn retry(&mut self) {
        let checked: Vec<LibraryFolder> = self
            .watched
            .values()
            .filter(|w| (self.check_watched)(&w.folder.path))
            .map(|w| w.folder.clone())
            .collect();
        for folder in checked {
            self.check(folder);
        }
        for folder in self.offline.values().cloned().collect::<Vec<_>>() {
            if self.watch(&folder) {
                log::info!(target: "library", "{} can be read again", folder.path);
                self.offline.remove(&folder.id);
                self.mark(folder.id, false);
                let _ = self.tx.send(MonitorMsg::Rescan(folder.id));
            }
        }
    }

    /// Nothing to check now and then: the thread sleeps until something happens.
    fn idle(&self) -> bool {
        self.offline.is_empty() && !self.watched.values().any(|w| (self.check_watched)(&w.folder.path))
    }
}

/// Runs until every handle is gone.
pub(super) fn run(
    db: Arc<Database>,
    tx: Sender<MonitorMsg>,
    control: Sender<Control>,
    messages: mpsc::Receiver<Control>,
    retry_interval: Duration,
    check_watched: fn(&str) -> bool,
) {
    let mut monitor = Monitor {
        db,
        tx,
        control,
        check_watched,
        watched: HashMap::new(),
        offline: HashMap::new(),
        pending: Arc::default(),
    };
    monitor.load();
    let mut last = Instant::now();
    loop {
        let message = if monitor.idle() {
            messages.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            messages.recv_timeout(retry_interval.saturating_sub(last.elapsed()))
        };
        match message {
            Ok(Control::Reload) => monitor.load(),
            Ok(Control::Check(id)) => {
                if let Some(folder) = monitor.watched.get(&id).map(|w| w.folder.clone()) {
                    monitor.check(folder);
                }
            }
            Ok(Control::Retry) | Err(RecvTimeoutError::Timeout) => {
                monitor.retry();
                last = Instant::now();
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The path as the library has it stored: the system may spell an accented name another way.
fn stored_form(files: &[String], path: &Path) -> PathBuf {
    if path.as_os_str().is_ascii() {
        return path.to_path_buf();
    }
    let key = normalize_dir_key(&path.to_string_lossy());
    let depth = path.components().count();
    files
        .iter()
        .find(|file| {
            let file = normalize_dir_key(file);
            file == key || key_within(&file, &key)
        })
        .map(|file| Path::new(file).components().take(depth).collect())
        .unwrap_or_else(|| path.to_path_buf())
}

/// Turns the paths something happened at into what happened, by what is there now. A folder that is gone and a
/// new one that holds one of its files are a rename, so the anime linked to it stay linked.
pub(super) fn settle(db: &Database, touched: Vec<(i64, PathBuf)>) -> Vec<DirectoryChangeEvent> {
    let folders: HashMap<i64, LibraryFolder> =
        db.library_folder_rows().unwrap_or_default().into_iter().map(|f| (f.id, f)).collect();
    let mut by_folder: BTreeMap<i64, BTreeSet<PathBuf>> = BTreeMap::new();
    for (id, path) in touched {
        by_folder.entry(id).or_default().insert(path);
    }
    let mut events = Vec::new();
    for (id, paths) in by_folder {
        let Some(folder) = folders.get(&id) else { continue };
        let root = Path::new(&folder.path);
        let visible = |path: &PathBuf| {
            path.strip_prefix(root).is_ok_and(|rest| !rest.components().any(|c| is_hidden_name(c.as_os_str())))
        };
        let (mut added, mut gone): (Vec<PathBuf>, Vec<PathBuf>) = (Vec::new(), Vec::new());
        for path in paths.into_iter().filter(visible) {
            match std::fs::metadata(exact_path(&path)) {
                // Sorted: a folder comes before what is in it, and its walk finds that anyway
                Ok(_) if added.last().is_some_and(|dir| path.starts_with(dir)) => {}
                Ok(meta) if meta.is_dir() => added.push(path),
                Ok(meta) if is_video_file(&path) && !db.is_file_indexed(&path.to_string_lossy(), meta.len()) => {
                    added.push(path)
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => gone.push(path),
                Err(_) => {}
            }
        }
        // The disk went away, not the files
        if !gone.is_empty() && !readable(root) {
            gone.clear();
        }
        let files = if gone.is_empty() { Vec::new() } else { db.file_paths_in_folder(id).unwrap_or_default() };
        let mut event = |action| {
            events.push(DirectoryChangeEvent {
                folder_id: id,
                root_path: root.to_path_buf(),
                drive_root: folder.drive_root.clone(),
                action,
            })
        };
        for old_path in gone {
            let old_path = stored_form(&files, &old_path);
            let renamed = added.iter().position(|new| has_rows_below(&files, &old_path, new));
            event(match renamed {
                Some(i) => DirectoryChangeAction::Renamed { old_path, new_path: added.remove(i) },
                None => DirectoryChangeAction::Removed(old_path),
            });
        }
        for path in added {
            event(DirectoryChangeAction::Added(path));
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::scanner::tests::{start_test_monitor, TEST_WAIT};

    /// A library with one watched folder, `media`, whose files so far are already indexed.
    fn library(name: &str, files: &[&str]) -> (PathBuf, Arc<Database>) {
        let tmp_dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let media = tmp_dir.join("media");
        std::fs::create_dir_all(&media).unwrap();
        for file in files {
            let path = media.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
        let db = Arc::new(Database::open(&tmp_dir.join("test.db")).unwrap());
        db.upsert_anime_entries_batch(&crate::db::test_fixture_entries()).unwrap();
        db.add_library_folder(&media.to_string_lossy(), None).unwrap();
        db.quick_scan_library_folders().unwrap();
        (media, db)
    }

    fn paths(db: &Database) -> Vec<String> {
        let mut paths: Vec<String> = db.list_local_episodes(None).unwrap().into_iter().map(|e| e.file_path).collect();
        paths.sort();
        paths
    }

    fn text(path: PathBuf) -> String {
        path.to_string_lossy().to_string()
    }

    #[test]
    fn a_renamed_folder_keeps_its_anime() {
        let episode = "[SubsPlease] Dandadan - 05 (1080p).mkv";
        let (media, db) = library("tora_test_unix_rename", &[&format!("Dandadan/{episode}")]);
        let folder = |db: &Database| db.get_anime_entry_by_id(171018).unwrap().custom_folder;
        assert_eq!(folder(&db), Some(text(media.join("Dandadan"))));

        let (_monitor, rx, _status) = start_test_monitor(db.clone(), Duration::from_secs(3600), |_| false);
        std::thread::sleep(Duration::from_millis(500));
        std::fs::rename(media.join("Dandadan"), media.join("Dan Da Dan")).unwrap();
        rx.recv_timeout(TEST_WAIT).expect("the rename");
        assert_eq!(paths(&db), vec![text(media.join("Dan Da Dan").join(episode))]);
        assert_eq!(folder(&db), Some(text(media.join("Dan Da Dan"))));

        std::fs::remove_dir_all(media.join("Dan Da Dan")).unwrap();
        rx.recv_timeout(TEST_WAIT).expect("the removal");
        assert!(paths(&db).is_empty());
        assert_eq!(folder(&db), None);
    }

    #[test]
    fn hidden_files_and_other_files_are_left_out() {
        let (media, db) = library("tora_test_unix_hidden", &[]);
        let id = db.library_folder_rows().unwrap()[0].id;
        let mut touched = Vec::new();
        for name in ["._Dandadan - 01.mkv", ".incomplete/Dandadan - 02.mkv", "Dandadan - 03.srt", "Dandadan - 04.mkv"] {
            let path = media.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"x").unwrap();
            touched.push((id, path));
        }
        let events = settle(&db, touched);
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0].action, DirectoryChangeAction::Added(p) if p.ends_with("Dandadan - 04.mkv")));
    }

    /// The same name, with its accent in one character or in two.
    #[test]
    fn accents_are_the_same_however_they_are_written() {
        let (one, two) = ("Pok\u{e9}mon", "Poke\u{301}mon");
        assert_eq!(normalize_dir_key(&format!("/a/{one}")), normalize_dir_key(&format!("/a/{two}")));
        let stored = vec![format!("/a/{two}/1/x.mkv")];
        assert_eq!(stored_form(&stored, Path::new(&format!("/a/{one}"))), Path::new(&format!("/a/{two}")));
        assert_eq!(stored_form(&stored, Path::new(&format!("/a/{one}/1/x.mkv"))), Path::new(&stored[0]));
        let titles = [one, two].map(|t| crate::detection::anitomy::parse_filename(&format!("[A] {t} - 01.mkv")).normalized_title);
        assert_eq!(titles[0], titles[1]);
    }

    /// An ejected disk takes the folder with it: nothing was deleted.
    #[test]
    fn files_of_a_folder_that_went_away_are_kept() {
        let (media, db) = library("tora_test_unix_gone", &["[SubsPlease] Dandadan - 05 (1080p).mkv"]);
        let (_monitor, rx, status) = start_test_monitor(db.clone(), Duration::from_secs(3600), |_| false);
        std::thread::sleep(Duration::from_millis(500));
        std::fs::rename(&media, media.with_file_name("parked")).unwrap();
        // Without any check in between: the system says the folder itself changed
        assert_eq!(status.recv_timeout(TEST_WAIT).expect("offline").offline.len(), 1);
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        assert_eq!(paths(&db).len(), 1);
    }
}
