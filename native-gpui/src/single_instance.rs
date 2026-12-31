//! One running app per data folder: a second launch asks the first to show its window and exits.
//!
//! The lock is an OS file lock, so a crash releases it. The running instance listens on a loopback port
//! written next to the lock; all it understands is "show yourself". The std library only, on every system.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

const LOCK_FILE: &str = "instance.lock";
const PORT_FILE: &str = "instance.port";
const IO_TIMEOUT: Duration = Duration::from_millis(500);
/// How long a second launch waits for the first one to answer (it may still be starting)
const ANSWER_WITHIN: Duration = Duration::from_secs(3);

pub enum Instance {
    /// This process is the one; keep the guard for as long as it runs
    First(#[allow(dead_code)] Guard),
    /// Another one runs. `asked`: it answered that it will show its window
    Second { asked: bool },
}

pub struct Guard {
    _lock: File,
}

/// Takes the lock in `dir`, or asks its holder to show itself. `on_show` runs on a thread of its own.
pub fn acquire(dir: &Path, on_show: impl Fn() + Send + 'static) -> io::Result<Instance> {
    fs::create_dir_all(dir)?;
    let lock = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(LOCK_FILE))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(Instance::Second { asked: ask_to_show(dir) }),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let token = format!("{:016x}", RandomState::new().hash_one(std::process::id()));
    // Through a rename, so a second launch never reads half of it
    let temp = dir.join("instance.port.tmp");
    fs::write(&temp, format!("{} {token}", listener.local_addr()?.port()))?;
    fs::rename(&temp, dir.join(PORT_FILE))?;
    std::thread::Builder::new().name("tora-single-instance".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            if answer(stream, &token).unwrap_or(false) {
                on_show();
            }
        }
    })?;
    Ok(Instance::First(Guard { _lock: lock }))
}

/// Whether the caller knows the token (it could read the data folder), and was told so.
fn answer(stream: TcpStream, token: &str) -> io::Result<bool> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    let mut line = String::new();
    BufReader::new(io::Read::take(&stream, 64)).read_line(&mut line)?;
    if line.trim_end() != token {
        return Ok(false);
    }
    (&stream).write_all(b"ok\n")?;
    Ok(true)
}

fn ask_to_show(dir: &Path) -> bool {
    let deadline = Instant::now() + ANSWER_WITHIN;
    loop {
        if ask_once(dir).unwrap_or(false) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn ask_once(dir: &Path) -> io::Result<bool> {
    let text = fs::read_to_string(dir.join(PORT_FILE))?;
    let Some((port, token)) = text.split_once(' ') else { return Ok(false) };
    let Ok(port) = port.parse::<u16>() else { return Ok(false) };
    let stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), IO_TIMEOUT)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    (&stream).write_all(format!("{token}\n").as_bytes())?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    Ok(line.trim_end() == "ok")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tora-instance-{name}-{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        dir
    }

    #[test]
    fn a_second_launch_wakes_the_first() {
        let dir = temp_dir("second");
        let (tx, rx) = mpsc::channel();
        let first = acquire(&dir, move || tx.send(()).unwrap()).unwrap();
        assert!(matches!(first, Instance::First(_)));
        let second = acquire(&dir, || panic!("the second launch must not listen")).unwrap();
        assert!(matches!(second, Instance::Second { asked: true }));
        rx.recv_timeout(Duration::from_secs(2)).expect("the first instance was asked to show itself");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_wrong_token_does_nothing() {
        let dir = temp_dir("token");
        let (tx, rx) = mpsc::channel();
        let _first = acquire(&dir, move || tx.send(()).unwrap()).unwrap();
        let text = fs::read_to_string(dir.join(PORT_FILE)).unwrap();
        let port = text.split(' ').next().unwrap();
        fs::write(dir.join(PORT_FILE), format!("{port} wrong")).unwrap();
        assert!(!ask_once(&dir).unwrap_or(false));
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_lock_goes_with_its_guard() {
        let dir = temp_dir("guard");
        drop(acquire(&dir, || {}).unwrap());
        assert!(matches!(acquire(&dir, || {}).unwrap(), Instance::First(_)));
        fs::remove_dir_all(&dir).ok();
    }
}
