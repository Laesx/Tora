//! Which app this is and where it keeps its data. The preview has a folder of its own: it never writes to
//! the one of the installed Tora.

use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "Tora Preview";
/// The data folder's name; on the Mac also the bundle identifier
pub const IDENTIFIER: &str = if cfg!(target_os = "macos") { "io.github.laesx.tora.preview" } else { "ToraPreview" };
/// The installed (Tauri) app's folder
const TORA_IDENTIFIER: &str = "Tora";
pub const DB_FILE: &str = "tora_library.db";

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
pub struct Dirs {
    pub data: PathBuf,
    pub logs: PathBuf,
    /// Downloaded covers: nothing is lost when it is deleted
    pub covers: PathBuf,
    /// The app's own folder, not one chosen for a test
    pub own: bool,
}

impl Dirs {
    fn at(data: PathBuf, own: bool) -> Self {
        let cache = if own { dirs::cache_dir().map(|d| d.join(IDENTIFIER)) } else { None };
        Self { logs: data.join("logs"), covers: cache.as_ref().unwrap_or(&data).join("covers"), data, own }
    }

    /// `--data <folder>` or `TORA_PREVIEW_DATA` (tests, trying things out), else the preview's own folder.
    pub fn resolve(args: &[String]) -> Result<Self, String> {
        let chosen = args
            .iter()
            .position(|a| a == "--data")
            .and_then(|i| args.get(i + 1).cloned())
            .or_else(|| std::env::var("TORA_PREVIEW_DATA").ok())
            .filter(|p| !p.trim().is_empty());
        let Some(chosen) = chosen else {
            let base = dirs::data_dir().ok_or("This system has no folder for app data")?;
            return Ok(Self::at(base.join(IDENTIFIER), true));
        };
        let chosen = std::path::absolute(&chosen).map_err(|e| format!("{chosen}: {e}"))?;
        if tora_folder().is_some_and(|tora| same_folder(&tora, &chosen)) {
            return Err("That is the installed Tora's data folder: the preview only reads it, in its first run's import".into());
        }
        Ok(Self::at(chosen, false))
    }

    pub fn has_library(&self) -> bool {
        self.data.join(DB_FILE).is_file()
    }
}

fn same_folder(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Where the installed Tora keeps its data.
fn tora_folder() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join(TORA_IDENTIFIER))
}

/// The installed Tora's data folder, when it holds a library to import.
pub fn existing_tora() -> Option<PathBuf> {
    tora_folder().filter(|dir| dir.join(DB_FILE).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_preview_has_its_own_folder() {
        let dirs = Dirs::resolve(&args(&["--data", "/somewhere/else"])).unwrap();
        assert!(dirs.data.ends_with("else") && dirs.logs.ends_with("logs") && !dirs.own);
        assert_ne!(IDENTIFIER, TORA_IDENTIFIER);
    }

    #[test]
    fn the_installed_apps_folder_is_refused() {
        let tora = tora_folder().unwrap().to_string_lossy().into_owned();
        assert!(Dirs::resolve(&args(&["--data", &tora])).is_err());
    }
}
