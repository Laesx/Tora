//! macOS prototype (docs/media-detection.md): the video files known players hold open, read with `libproc`.
//! No permission is asked for, and it takes about a millisecond. It knows neither the position nor whether
//! the video is paused.

use std::ffi::{c_int, c_void, CStr, OsStr};
use std::mem::{size_of, zeroed};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use super::anisthesia::PlayerDefinition;
use super::anitomy::parse_filename;
use super::source::{PlaybackSource, PlayingMedia};
use crate::library::scanner::is_video_file;

/// Id, name and executable. The ids of players Anisthesia also knows are its own, so turning one off in the
/// settings turns it off here too.
const PLAYERS: &[(&str, &str, &str)] = &[
    ("iina", "IINA", "IINA"),
    ("vlc-media-player", "VLC media player", "VLC"),
    ("mpv", "mpv", "mpv"),
    ("quicktime-player", "QuickTime Player", "QuickTime Player"),
    ("infuse", "Infuse", "Infuse"),
    ("elmedia-player", "Elmedia Player", "Elmedia Video Player"),
    ("movist-pro", "Movist Pro", "Movist Pro"),
];

pub fn players() -> Vec<PlayerDefinition> {
    let player = |(id, name, executable): &(&str, &str, &str)| PlayerDefinition {
        id: id.to_string(),
        name: name.to_string(),
        executables: vec![executable.to_string()],
        window_classes: Vec::new(),
        title_prefixes: Vec::new(),
        title_suffixes: Vec::new(),
        enabled: true,
    };
    PLAYERS.iter().map(player).collect()
}

const PROX_FDTYPE_VNODE: u32 = 1;
const PROC_PIDLISTFDS: c_int = 1;
const PROC_PIDFDVNODEPATHINFO: c_int = 2;
const FREAD: u32 = 1;
const FWRITE: u32 = 2;

/// `struct proc_fileinfo` of <sys/proc_info.h>
#[repr(C)]
struct FileInfo {
    open_flags: u32,
    status: u32,
    offset: i64,
    kind: i32,
    guard_flags: u32,
}

/// `struct vnode_fdinfowithpath`
#[repr(C)]
struct OpenFile {
    file: FileInfo,
    vnode: libc::vnode_info_path,
}

pub struct OpenFilesSource;

impl PlaybackSource for OpenFilesSource {
    // Asked on every check, so nothing here may wait on a disk: `libproc` reads the kernel's tables
    fn detect(&self, players: &[PlayerDefinition]) -> Option<PlayingMedia> {
        let off = |id: &str| players.iter().any(|p| p.id == id && !p.enabled);
        processes().into_iter().find_map(|(pid, executable)| {
            let process_name = executable.file_name()?.to_str()?.to_string();
            let (id, name, _) = PLAYERS.iter().find(|(id, _, exe)| *exe == process_name && !off(id))?;
            let path = open_video(pid)?;
            let media_title = path.file_name()?.to_str()?.to_string();
            let file_path = path.to_str()?.to_string();
            Some(PlayingMedia {
                player_id: id.to_string(),
                player_name: name.to_string(),
                process_id: pid as u32,
                parsed: parse_filename(&file_path),
                file_path: Some(file_path),
                process_name,
                window_title: media_title.clone(),
                media_title,
                position: None,
            })
        })
    }

    /// Asked of the system's own `lsappinfo`: AppKit only knows it on the main thread. Without an answer the
    /// countdown goes on, or nothing would ever be updated.
    fn in_front(&self, process_id: u32) -> bool {
        let ask = |args: &[&str]| {
            let out = std::process::Command::new("/usr/bin/lsappinfo").args(args).output().ok()?;
            Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
        };
        let front = ask(&["front"]).and_then(|front| ask(&["info", "-only", "pid", &front]));
        front.and_then(|answer| pid_of(&answer)).is_none_or(|pid| pid == process_id)
    }
}

/// `"pid"=1234`, or `pid = 1234 type=…` among other facts.
fn pid_of(answer: &str) -> Option<u32> {
    let after = answer.split("pid").nth(1)?.trim_start_matches(['"', ' ', '=']);
    after.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// Every process of this user with its executable.
fn processes() -> Vec<(c_int, PathBuf)> {
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    // Some may start meanwhile
    let mut pids: Vec<c_int> = vec![0; count.max(0) as usize + 64];
    let bytes = (pids.len() * size_of::<c_int>()) as c_int;
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(count.max(0) as usize);
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    pids.into_iter()
        .filter_map(|pid| {
            let len = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
            (len > 0).then(|| (pid, PathBuf::from(OsStr::from_bytes(&buffer[..len as usize]))))
        })
        .collect()
}

/// The video a process reads. Files it also writes are downloads or conversions.
fn open_video(pid: c_int) -> Option<PathBuf> {
    open_files(pid)
        .into_iter()
        .filter_map(|fd| {
            let mut info: OpenFile = unsafe { zeroed() };
            let size = size_of::<OpenFile>() as c_int;
            let into = (&mut info as *mut OpenFile).cast::<c_void>();
            let read = unsafe { libc::proc_pidfdinfo(pid, fd, PROC_PIDFDVNODEPATHINFO, into, size) };
            if read < size || info.file.open_flags & (FREAD | FWRITE) != FREAD {
                return None;
            }
            let path = unsafe { CStr::from_ptr(info.vnode.vip_path.as_ptr().cast()) };
            Some(PathBuf::from(OsStr::from_bytes(path.to_bytes())))
        })
        .find(|path| is_video_file(path))
}

fn open_files(pid: c_int) -> Vec<c_int> {
    let list = |into: *mut c_void, size: c_int| unsafe { libc::proc_pidinfo(pid, PROC_PIDLISTFDS, 0, into, size) };
    let one = size_of::<libc::proc_fdinfo>();
    let needed = list(std::ptr::null_mut(), 0).max(0) as usize / one;
    if needed == 0 {
        return Vec::new();
    }
    let mut fds: Vec<libc::proc_fdinfo> = vec![unsafe { zeroed() }; needed + 16];
    let read = list(fds.as_mut_ptr().cast(), (fds.len() * one) as c_int).max(0) as usize / one;
    fds.truncate(read);
    fds.into_iter().filter(|f| f.proc_fdtype as u32 == PROX_FDTYPE_VNODE).map(|f| f.proc_fd).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, OpenOptions};

    #[test]
    fn finds_the_video_a_process_reads() {
        let dir = std::env::temp_dir().join(format!("tora-open-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (watched, loading) = (dir.join("Frieren - 05.mkv"), dir.join("Frieren - 06.mkv"));
        std::fs::write(&watched, b"x").unwrap();
        let me = std::process::id() as c_int;

        let download = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&loading).unwrap();
        assert_eq!(open_video(me), None);
        let _playing = File::open(&watched).unwrap();
        assert_eq!(open_video(me).unwrap().file_name(), watched.file_name());
        assert!(processes().iter().any(|(pid, exe)| *pid == me && exe.is_absolute()));
        drop(download);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_what_lsappinfo_says() {
        assert_eq!(pid_of("\"pid\"=512"), Some(512));
        assert_eq!(pid_of("[ NULL ]\n    pid = 633 !cgsConnection type=[ NULL ]"), Some(633));
        assert_eq!(pid_of(""), None);
    }
}
