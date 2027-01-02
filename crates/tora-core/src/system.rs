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

/// The memory this process uses, as the system's own monitor shows it (macOS: Activity Monitor's "Memory",
/// Windows: Task Manager's, Linux: what only this process holds). `None` when it can't be read.
pub fn memory_used() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let into = (&mut info as *mut libc::rusage_info_v4).cast();
        let read = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, into) };
        (read == 0).then_some(info.ri_phys_footprint)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut counters: PROCESS_MEMORY_COUNTERS_EX2 = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        let into = &mut counters as *mut _ as *mut PROCESS_MEMORY_COUNTERS;
        let read = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), into, counters.cb) };
        (read != 0).then_some(counters.PrivateWorkingSetSize as u64)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find_map(|l| l.strip_prefix("RssAnon:"))?;
        line.trim().trim_end_matches("kB").trim().parse::<u64>().ok().map(|kb| kb * 1024)
    }
}

/// The parts of [`memory_used`] that aren't the app's own data.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MemoryMap {
    /// Shared with the graphics card: what is on its way there
    pub graphics: u64,
    /// What libraries (Windows', the graphics driver's) changed of their own files' contents
    pub libraries: u64,
    /// The stacks of the threads
    pub threads: u64,
}

/// Looks through the whole address space, which takes a few milliseconds. `None` where it can't be told.
pub fn memory_map() -> Option<MemoryMap> {
    #[cfg(windows)]
    {
        use std::collections::HashMap;
        use windows_sys::Win32::System::Memory::{
            VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE, MEM_PRIVATE, PAGE_GUARD, PAGE_WRITECOMBINE,
        };
        let mut map = MemoryMap::default();
        // Private blocks by the reservation they are in: one with a guard page is a stack
        let mut blocks: HashMap<usize, (u64, bool)> = HashMap::new();
        let mut at = 0usize;
        loop {
            let mut region: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of::<MEMORY_BASIC_INFORMATION>();
            if unsafe { VirtualQuery(at as *const _, &mut region, size) } == 0 || region.RegionSize == 0 {
                break;
            }
            if region.State == MEM_COMMIT {
                let held = || private_bytes(at, region.RegionSize);
                if region.Type == MEM_IMAGE {
                    map.libraries += held();
                } else if region.Type == MEM_PRIVATE && region.Protect & PAGE_WRITECOMBINE != 0 {
                    map.graphics += held();
                } else if region.Type == MEM_PRIVATE {
                    let block = blocks.entry(region.AllocationBase as usize).or_default();
                    block.0 += held();
                    block.1 |= region.Protect & PAGE_GUARD != 0;
                }
            }
            let Some(next) = (region.BaseAddress as usize).checked_add(region.RegionSize) else { break };
            at = next;
        }
        map.threads = blocks.values().filter(|(_, stack)| *stack).map(|(held, _)| held).sum();
        Some(map)
    }
    #[cfg(not(windows))]
    None
}

/// How much from `start` is in RAM and only this process's.
#[cfg(windows)]
fn private_bytes(start: usize, size: usize) -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    const PAGE: usize = 4096;
    const AT_ONCE: usize = 1024;
    const VALID: usize = 1;
    const SHARED: usize = 1 << 15;
    let (pages, mut held) = (size / PAGE, 0);
    for first in (0..pages).step_by(AT_ONCE) {
        let mut asked: Vec<PSAPI_WORKING_SET_EX_INFORMATION> = (first..(first + AT_ONCE).min(pages))
            .map(|page| {
                let mut info: PSAPI_WORKING_SET_EX_INFORMATION = unsafe { std::mem::zeroed() };
                info.VirtualAddress = (start + page * PAGE) as *mut _;
                info
            })
            .collect();
        let bytes = std::mem::size_of_val(asked.as_slice()) as u32;
        if unsafe { K32QueryWorkingSetEx(GetCurrentProcess(), asked.as_mut_ptr().cast(), bytes) } != 0 {
            let flags = asked.iter().map(|info| unsafe { info.VirtualAttributes.Flags });
            held += flags.filter(|f| f & VALID != 0 && f & SHARED == 0).count();
        }
    }
    (held * PAGE) as u64
}

/// Keeps a window of this process (its `HWND`) over the others.
#[cfg(windows)]
pub fn keep_on_top(window: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
    unsafe { SetWindowPos(window as _, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_its_own_memory() {
        let used = memory_used().unwrap_or(0);
        assert!((1 << 20..1 << 34).contains(&used), "{used}");
    }

    #[cfg(windows)]
    #[test]
    fn the_parts_of_memory_are_smaller_than_all_of_it() {
        let map = memory_map().unwrap();
        let all = memory_used().unwrap();
        assert!(map.libraries > 0 && map.threads > 0);
        assert!(map.graphics + map.libraries + map.threads < all * 11 / 10, "{map:?} of {all}");
    }

    #[test]
    fn missing_files_are_errors() {
        let gone = std::env::temp_dir().join("tora-no-such-folder").join("a.mkv");
        assert!(open_path(&gone).is_err());
        assert!(reveal(&gone.to_string_lossy()).unwrap_err().starts_with("Path does not exist"));
    }
}
