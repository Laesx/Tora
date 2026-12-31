//! Loads the list once, read-only, through the engine's own `Database::list_anime_entries`.
//!
//! The data folder is never written, and SQLite never opens a file in it: even a read-only connection
//! creates `-wal` / `-shm` files next to a WAL database. The database files (with what is still in their
//! WAL) are copied as plain files into a temporary folder; `Database::open` runs on that copy (it may
//! create the schema or split a database from before account files), and the copy is deleted once the
//! list is read. Copy a database no running Tora has open: a file copy taken mid-write can be torn, which
//! `quick_check` reports. Nothing else of the engine runs: no tracker, no sync, no library monitor.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context as _, Result};
use rusqlite::Connection;
use tora_core::db::storage::{account_file_of, ACCOUNTS_DIR};
use tora_core::db::{AnimeEntry, Database};

/// The data to show: `--data <path>` or `TORA_NATIVE_DATA`, never a default (the prototype must not
/// read the app's own `%APPDATA%\Tora` unless asked to).
pub fn data_path_from_env() -> Result<PathBuf> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--data") {
        if let Some(p) = args.get(i + 1) {
            return Ok(PathBuf::from(p));
        }
    }
    if let Ok(p) = std::env::var("TORA_NATIVE_DATA") {
        if !p.trim().is_empty() {
            return Ok(PathBuf::from(p));
        }
    }
    bail!(
        "no data: pass --data <folder or .db> or set TORA_NATIVE_DATA\n\
         (a folder holding tora_library.db, e.g. %APPDATA%\\ToraBenchPristine, or a match lab snapshot \
         .match-lab\\snapshots\\<name>.db)"
    )
}

/// The device database and, when the layout has one, the folder its account databases are in.
fn locate(path: &Path) -> Result<(PathBuf, Option<PathBuf>)> {
    if path.is_dir() {
        let db = path.join("tora_library.db");
        if !db.is_file() {
            bail!("no tora_library.db in {}", path.display());
        }
        let accounts = path.join(ACCOUNTS_DIR);
        return Ok((db, accounts.is_dir().then_some(accounts)));
    }
    if !path.is_file() {
        bail!("{} does not exist", path.display());
    }
    // A match lab snapshot keeps its account databases in `<name>-accounts` next to it
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let snapshot_accounts = path.with_file_name(format!("{stem}-accounts"));
    if snapshot_accounts.is_dir() {
        return Ok((path.to_path_buf(), Some(snapshot_accounts)));
    }
    let sibling = path.with_file_name(ACCOUNTS_DIR);
    Ok((path.to_path_buf(), sibling.is_dir().then_some(sibling)))
}

/// Copies a database and its WAL as plain files, then checks the copy.
fn copy_db(source: &Path, target: &Path) -> Result<()> {
    let wal = |p: &Path| PathBuf::from(format!("{}-wal", p.display()));
    fs::copy(source, target).with_context(|| format!("copy {}", source.display()))?;
    if wal(source).is_file() {
        fs::copy(wal(source), wal(target)).with_context(|| format!("copy the WAL of {}", source.display()))?;
    }
    let check: String = Connection::open(target)?.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if check != "ok" {
        bail!("the copy of {} is damaged ({check}); is Tora running on it?", source.display());
    }
    Ok(())
}

pub struct Loaded {
    pub entries: Vec<AnimeEntry>,
    pub millis: u128,
}

pub fn load(path: &Path) -> Result<Loaded> {
    let started = std::time::Instant::now();
    let entries = with_copy(path, |db| db.list_anime_entries())?;
    Ok(Loaded { entries, millis: started.elapsed().as_millis() })
}

/// Copies the data, reads something from the copy, deletes the copy.
pub fn with_copy<T>(path: &Path, read: impl FnOnce(&Database) -> Result<T, String>) -> Result<T> {
    static COPIES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let (db_file, accounts) = locate(path)?;
    let n = COPIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work = std::env::temp_dir().join(format!("tora-native-gpui-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(work.join(ACCOUNTS_DIR)).context("create the temporary copy's folder")?;
    let result: Result<T> = (|| {
        let copy = work.join("tora_library.db");
        copy_db(&db_file, &copy)?;
        // Only the active account's database (a snapshot folder holds only that one anyway)
        if let Some(dir) = &accounts {
            let conn = Connection::open(&copy)?;
            let active = account_file_of(&conn, &dir.with_file_name("tora_library.db"))
                .map_err(anyhow::Error::msg)?
                .and_then(|p| p.file_name().map(|n| n.to_owned()));
            drop(conn);
            for file in fs::read_dir(dir)?.flatten() {
                let name = file.file_name();
                let is_db = Path::new(&name).extension().is_some_and(|e| e == "db");
                if is_db && active.as_ref().is_none_or(|a| *a == name) {
                    copy_db(&file.path(), &work.join(ACCOUNTS_DIR).join(&name))?;
                }
            }
        }
        let db = Database::open(&copy).map_err(anyhow::Error::msg)?;
        read(&db).map_err(anyhow::Error::msg)
    })();
    let _ = fs::remove_dir_all(&work);
    result
}
