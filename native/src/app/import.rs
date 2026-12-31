//! The first run: start empty, or with a copy of an existing Tora's data.
//!
//! The source is only read. Its database files are copied as plain files (even a read-only SQLite
//! connection creates `-wal` / `-shm` files next to a database), and everything else happens on the copy.
//! What stays behind: every sign-in (MyAnimeList's refresh tokens rotate, so two apps can't share one) and
//! every change still queued for the tracker (it would be sent twice). Player detection and automatic
//! downloads start turned off, so that two running apps never do the same thing twice.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use tora_core::db::storage::ACCOUNTS_DIR;
use tora_core::db::Database;

use super::identity::DB_FILE;

const STAGING: &str = "import.tmp";
/// Copies of a database a running Tora is writing to can be torn: tried again this often
const ATTEMPTS: u32 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Imported {
    pub anime: usize,
    pub accounts: usize,
}

/// The device database and the account databases that belong to it.
#[derive(Debug, PartialEq)]
struct Source {
    device: PathBuf,
    accounts: Vec<PathBuf>,
}

/// `path`: a data folder, or a database file (a match lab snapshot has its account files next to it).
fn locate(path: &Path) -> Result<Source, String> {
    let device = if path.is_dir() { path.join(DB_FILE) } else { path.to_path_buf() };
    if !device.is_file() {
        return Err(format!("There is no Tora library in {}", path.display()));
    }
    let stem = device.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let dirs = [device.with_file_name(format!("{stem}-accounts")), device.with_file_name(ACCOUNTS_DIR)];
    let mut accounts = Vec::new();
    if let Some(dir) = dirs.iter().find(|d| d.is_dir()) {
        for file in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
            if file.path().extension().is_some_and(|e| e == "db") {
                accounts.push(file.path());
            }
        }
    }
    accounts.sort();
    Ok(Source { device, accounts })
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", path.display()))
}

/// Copies a database with what is still in its write-ahead log, and checks the copy.
fn copy_db(source: &Path, target: &Path) -> Result<(), String> {
    let mut problem = String::new();
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(400));
        }
        for suffix in ["", "-wal", "-shm"] {
            let _ = fs::remove_file(beside(target, suffix));
        }
        fs::copy(source, target).map_err(|e| format!("{}: {e}", source.display()))?;
        let wal = beside(source, "-wal");
        if wal.is_file() {
            fs::copy(&wal, beside(target, "-wal")).map_err(|e| format!("{}: {e}", wal.display()))?;
        }
        let check = Connection::open(target)
            .and_then(|c| c.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0)));
        match check {
            Ok(ok) if ok == "ok" => return Ok(()),
            Ok(found) => problem = found,
            Err(e) => problem = e.to_string(),
        }
    }
    Err(format!("The library could not be copied ({problem}). Close Tora and try again."))
}

fn has_table(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", params![table], |_| Ok(()))
        .optional()
        .map(|found| found.is_some())
}

/// Settings of the copy: nothing that acts by itself, and no sign-in from before accounts had their own key.
fn quiet_settings(json: &str) -> Option<String> {
    let mut settings: serde_json::Value = serde_json::from_str(json).ok()?;
    let fields = settings.as_object_mut()?;
    for off in ["recognition_enabled", "torrent_auto_download", "start_with_windows", "start_hidden"] {
        fields.insert(off.into(), false.into());
    }
    for sign_in in ["anilist_token", "mal_token"] {
        fields.remove(sign_in);
    }
    serde_json::to_string(&settings).ok()
}

/// Takes the sign-in and the queued changes out of a copied database, also from its free pages.
fn strip(path: &Path) -> Result<(), String> {
    let run = || -> rusqlite::Result<()> {
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA secure_delete = ON;")?;
        if has_table(&conn, "app_settings")? {
            // `torrent_remote` holds the password or key of a remote qBittorrent
            conn.execute("DELETE FROM app_settings WHERE key IN ('tracker_account', 'torrent_remote')", [])?;
            let settings: Option<String> = conn
                .query_row("SELECT value_json FROM app_settings WHERE key = 'main'", [], |r| r.get(0))
                .optional()?;
            if let Some(quiet) = settings.and_then(|s| quiet_settings(&s)) {
                conn.execute("UPDATE app_settings SET value_json = ?1 WHERE key = 'main'", params![quiet])?;
            }
        }
        if has_table(&conn, "anime_entries")? {
            conn.execute("UPDATE anime_entries SET sync_pending = 0 WHERE sync_pending <> 0", [])?;
        }
        if has_table(&conn, "tracker_pending_deletions")? {
            conn.execute("DELETE FROM tracker_pending_deletions", [])?;
        }
        if has_table(&conn, "anime_custom_lists")? {
            conn.execute("UPDATE anime_custom_lists SET dirty = 0 WHERE dirty <> 0", [])?;
        }
        conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
    };
    run().map_err(|e| format!("{}: {e}", path.display()))
}

fn move_db(from: &Path, to: &Path) -> Result<(), String> {
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(beside(from, suffix));
    }
    fs::rename(from, to).map_err(|e| format!("{}: {e}", to.display()))
}

/// Copies the library at `source` into the preview's empty data folder.
pub fn import(source: &Path, data: &Path) -> Result<Imported, String> {
    if data.join(DB_FILE).exists() {
        return Err("This Tora already has a library".into());
    }
    let from = locate(source)?;
    let staging = data.join(STAGING);
    let _ = fs::remove_dir_all(&staging);
    let accounts_dir = staging.join(ACCOUNTS_DIR);
    fs::create_dir_all(&accounts_dir).map_err(|e| format!("{}: {e}", staging.display()))?;
    let result = (|| {
        let device = staging.join(DB_FILE);
        copy_db(&from.device, &device)?;
        strip(&device)?;
        let mut copied = Vec::new();
        for account in &from.accounts {
            let copy = accounts_dir.join(account.file_name().unwrap_or_default());
            copy_db(account, &copy)?;
            strip(&copy)?;
            copied.push(copy);
        }
        // Opening it migrates an older one, and shows that it works
        let anime = {
            let db = Database::open(&device)?;
            // A library that never saved its settings has the defaults, with detection on
            turn_off(&db)?;
            db.list_anime_entries()?.len()
        };
        let accounts = data.join(ACCOUNTS_DIR);
        fs::create_dir_all(&accounts).map_err(|e| e.to_string())?;
        for file in fs::read_dir(&accounts_dir).map_err(|e| e.to_string())?.flatten() {
            if file.path().extension().is_some_and(|e| e == "db") {
                checkpoint(&file.path())?;
                move_db(&file.path(), &accounts.join(file.file_name()))?;
            }
        }
        // Last: with it the folder counts as set up
        checkpoint(&device)?;
        move_db(&device, &data.join(DB_FILE))?;
        Ok(Imported { anime, accounts: copied.len() })
    })();
    let _ = fs::remove_dir_all(&staging);
    result
}

/// Everything into the database file itself, so that it can be moved alone.
fn checkpoint(path: &Path) -> Result<(), String> {
    Connection::open(path)
        .and_then(|c| c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);"))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Nothing that acts by itself.
fn turn_off(db: &Database) -> Result<(), String> {
    let mut settings = db.get_settings()?;
    settings.recognition_enabled = false;
    settings.torrent_auto_download = false;
    db.save_settings(&settings)
}

/// A new, empty library.
pub fn start_empty(data: &Path) -> Result<(), String> {
    fs::create_dir_all(data).map_err(|e| format!("{}: {e}", data.display()))?;
    turn_off(&Database::open(&data.join(DB_FILE))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;
    use tora_core::db::{AnimeEntry, ListOwner, TrackerAccount};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tora-native-import-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn account() -> TrackerAccount {
        TrackerAccount {
            tracker: "anilist".into(),
            user_id: 42,
            username: "someone".into(),
            avatar_url: None,
            access_token: "very-secret-token".into(),
            refresh_token: None,
            expires_at: None,
        }
    }

    /// A signed-in library with a queued change and a queued deletion.
    fn library(dir: &Path) -> Database {
        let db = Database::open(&dir.join(DB_FILE)).unwrap();
        db.switch_account(&ListOwner::new("anilist", 42)).unwrap();
        db.set_tracker_account(&account()).unwrap();
        let queued = AnimeEntry { sync_pending: true, ..entry(1, "Frieren") };
        db.upsert_anime_entries_batch(&[queued, entry(2, "Bleach"), entry(3, "Naruto")]).unwrap();
        db.delete_entries_with_tombstones(&[3]).unwrap();
        db
    }

    fn files(dir: &Path) -> Vec<(PathBuf, u64)> {
        let mut out = Vec::new();
        for file in fs::read_dir(dir).unwrap().flatten() {
            if file.path().is_dir() {
                out.extend(files(&file.path()));
            } else {
                out.push((file.path(), file.metadata().unwrap().len()));
            }
        }
        out.sort();
        out
    }

    #[test]
    fn the_list_comes_without_sign_in_or_queued_changes() {
        let (from, to) = (temp("from"), temp("to"));
        // Still open, as with a running Tora: its last changes are only in the write-ahead log
        let running = library(&from);
        assert_eq!(running.count_pending().unwrap() + running.count_pending_deletions().unwrap(), 2);
        let before = files(&from);

        let done = import(&from, &to).unwrap();
        assert_eq!(done, Imported { anime: 2, accounts: files(&from.join(ACCOUNTS_DIR)).iter().filter(|f| f.0.extension().unwrap() == "db").count() });
        assert_eq!(files(&from), before, "the source is untouched");
        for (path, _) in files(&to) {
            let bytes = fs::read(&path).unwrap();
            let leaked = bytes.windows(17).any(|w| w == b"very-secret-token");
            assert!(!leaked, "the sign-in is still in {}", path.display());
        }

        let db = Database::open(&to.join(DB_FILE)).unwrap();
        assert_eq!(db.tracker_account().unwrap(), None);
        assert_eq!(db.list_owner().unwrap(), Some(ListOwner::new("anilist", 42)));
        assert_eq!((db.count_pending().unwrap(), db.count_pending_deletions().unwrap()), (0, 0));
        assert!(!db.get_settings().unwrap().recognition_enabled);
        assert!(import(&from, &to).is_err(), "never over an existing library");
        let _ = (fs::remove_dir_all(from), fs::remove_dir_all(to));
    }

    #[test]
    fn a_folder_without_a_library_is_refused() {
        let dir = temp("nothing");
        assert!(import(&dir, &dir.join("target")).unwrap_err().contains("no Tora library"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_empty_library_detects_nothing() {
        let dir = temp("empty");
        start_empty(&dir).unwrap();
        let db = Database::open(&dir.join(DB_FILE)).unwrap();
        assert!(!db.get_settings().unwrap().recognition_enabled);
        assert!(db.list_anime_entries().unwrap().is_empty());
        let _ = fs::remove_dir_all(dir);
    }
}
