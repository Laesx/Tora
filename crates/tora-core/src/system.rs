//! The desktop around Tora: opening files and links with their default app, showing a file in the file
//! manager, the regional locale.

use std::path::Path;
#[cfg(windows)]
use std::process::Command;

/// Opens a file or folder with its default app. An error when it doesn't exist.
pub fn open_path(path: impl AsRef<Path>) -> Result<(), String> {
    let path = path.as_ref();
    path.metadata().map_err(|e| e.to_string())?;
    open::that_detached(path).map_err(|e| e.to_string())
}

/// Opens a link (http, magnet) with its default app.
pub fn open_url(url: &str) -> Result<(), String> {
    let result = open::that_detached(url).map_err(|e| format!("Failed to open URL: {}", e));
    #[cfg(windows)]
    if result.is_err() {
        return Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open URL: {}", e));
    }
    result
}

/// Plays a file with `player`, or with the system's default app when it is empty.
pub fn play_file(file: &str, player: &str) -> Result<(), String> {
    let player = player.trim();
    if !player.is_empty() {
        return std::process::Command::new(player)
            .arg(file)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to launch custom media player: {}", e));
    }
    let Err(e) = open_path(file) else {
        return Ok(());
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        Command::new("cmd")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/C", "start", "", file])
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("Failed to open file with system player: {} (opener error: {})", err, e))
    }
    #[cfg(not(windows))]
    Err(format!("Failed to open file with system player: {}", e))
}

/// Shows a file selected in its folder, or opens the folder itself. A file that is gone (moved, deleted)
/// opens the folder it was in.
pub fn reveal(path: &str) -> Result<(), String> {
    let p = Path::new(path);
    if p.is_dir() {
        return open_folder(p);
    }
    if p.exists() {
        return select_in_folder(p);
    }
    match p.parent().filter(|parent| parent.exists()) {
        Some(parent) => open_folder(parent),
        None => Err(format!("Path does not exist: {}", path)),
    }
}

fn open_folder(dir: &Path) -> Result<(), String> {
    let result = open_path(dir);
    #[cfg(windows)]
    if result.is_err() {
        return Command::new("explorer.exe")
            .arg(dir.to_string_lossy().replace('/', "\\"))
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string());
    }
    result
}

/// The shell call first (it reuses a window already open on that folder), then Explorer's command line.
#[cfg(windows)]
fn select_in_folder(file: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};

    let clean = file.to_string_lossy().replace('/', "\\");
    let wide: Vec<u16> = clean.encode_utf16().chain(std::iter::once(0)).collect();
    let shown = unsafe {
        let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let item = ILCreateFromPathW(wide.as_ptr());
        // Without a list of children, the item itself is selected in its parent folder
        let shown = !item.is_null() && SHOpenFolderAndSelectItems(item, 0, std::ptr::null(), 0) >= 0;
        if !item.is_null() {
            ILFree(item);
        }
        if com >= 0 {
            CoUninitialize();
        }
        shown
    };
    if shown {
        return Ok(());
    }
    // raw_arg so Rust doesn't quote /select
    Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{}\"", clean))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
fn select_in_folder(file: &Path) -> Result<(), String> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(file)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("Finder couldn't show {}", file.display()))
    }
}

/// Linux: the folder, without the file selected (that needs a D-Bus call; docs/native-ui-roadmap.md, phase 8).
#[cfg(not(any(windows, target_os = "macos")))]
fn select_in_folder(file: &Path) -> Result<(), String> {
    match file.parent() {
        Some(parent) => open_folder(parent),
        None => open_folder(file),
    }
}

/// The Windows regional locale (Region → Regional format), e.g. "es-ES", which can differ from the display
/// language. Empty if it can't be read, and on other systems.
pub fn locale() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
        let mut name = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH
        let len = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
        if len > 1 {
            return String::from_utf16_lossy(&name[..len as usize - 1]);
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_files_are_errors() {
        let gone = std::env::temp_dir().join("tora-no-such-folder").join("a.mkv");
        assert!(open_path(&gone).is_err());
        assert!(reveal(&gone.to_string_lossy()).unwrap_err().starts_with("Path does not exist"));
    }
}
