//! One renderer at a time. While it runs, the renderer holds an exclusive lock on
//! `$XDG_RUNTIME_DIR/fnstrip.lock`, with its PID and version written in the file. A second
//! one waits for the first to exit rather than exiting itself (t1bridge would then start
//! its built-in renderer next to the first). The kernel drops the lock when the holder
//! dies, even after a crash, so a stale lock file never blocks a restart.
//!
//! `fnstrip --check` reads the file to say which fnstrip is running.

use std::env;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::thread;
use std::time::Duration;

const LOCK_FILE: &str = "fnstrip.lock";

/// Held for as long as the renderer runs.
pub struct Instance {
    _file: File,
}

/// The renderer holding the lock: its PID and version.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Holder {
    pub pid: u32,
    pub version: String,
}

#[must_use]
pub fn lock_path() -> Option<PathBuf> {
    env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(|directory| PathBuf::from(directory).join(LOCK_FILE))
}

/// Takes the lock, waiting while another renderer holds it. None (logged) if there's no
/// runtime directory or the file can't be used: the renderer then runs without it.
#[must_use]
pub fn acquire(version: &str) -> Option<Instance> {
    acquire_at(&lock_path()?, version)
}

fn acquire_at(path: &Path, version: &str) -> Option<Instance> {
    let path = path.to_owned();
    let mut file = match OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) => {
            eprintln!(
                "fnstrip: {}: {error}; running without the lock",
                path.display()
            );
            return None;
        }
    };
    // `fnstrip --check` holds it for an instant to see whether anyone else does.
    let mut waited = false;
    for attempt in 0.. {
        match file.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if attempt < 10 => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(TryLockError::WouldBlock) => {
                let other = read_holder(&path).map_or_else(
                    || "another fnstrip".to_owned(),
                    |holder| format!("fnstrip {} (PID {})", holder.version, holder.pid),
                );
                eprintln!(
                    "fnstrip: {other} is already the renderer; waiting for it to exit \
                     (only one can draw the bar)"
                );
                if let Err(error) = file.lock() {
                    eprintln!(
                        "fnstrip: {}: {error}; running without the lock",
                        path.display()
                    );
                    return None;
                }
                waited = true;
                break;
            }
            Err(TryLockError::Error(error)) => {
                eprintln!(
                    "fnstrip: {}: {error}; running without the lock",
                    path.display()
                );
                return None;
            }
        }
    }
    if waited {
        eprintln!("fnstrip: the other renderer exited; starting");
    }
    let written = file
        .set_len(0)
        .and_then(|()| file.rewind())
        .and_then(|()| writeln!(file, "{} {version}", process::id()));
    if let Err(error) = written {
        eprintln!("fnstrip: {}: {error}", path.display());
    }
    Some(Instance { _file: file })
}

/// The running renderer, if one holds the lock.
#[must_use]
pub fn holder() -> Option<Holder> {
    holder_at(&lock_path()?)
}

fn holder_at(path: &Path) -> Option<Holder> {
    let file = File::open(path).ok()?;
    match file.try_lock_shared() {
        Err(TryLockError::WouldBlock) => read_holder(path),
        // Nobody holds it (dropping the file lets go again), or it can't be locked.
        Ok(()) | Err(TryLockError::Error(_)) => None,
    }
}

fn read_holder(path: &Path) -> Option<Holder> {
    parse_holder(&fs::read_to_string(path).ok()?)
}

fn parse_holder(text: &str) -> Option<Holder> {
    let mut words = text.split_whitespace();
    let pid = words.next()?.parse().ok()?;
    let version = words.next()?.to_owned();
    Some(Holder { pid, version })
}

/// `fnstrip --restart` asks the running renderer to restart by creating this file in
/// `$XDG_RUNTIME_DIR`; the renderer removes it and restarts.
const RESTART_TRIGGER: &str = "fnstrip-restart";

#[must_use]
pub fn restart_trigger_path() -> Option<PathBuf> {
    lock_path().map(|path| path.with_file_name(RESTART_TRIGGER))
}

/// True once per `fnstrip --restart` request (the renderer polls this).
#[must_use]
pub fn take_restart_request() -> bool {
    restart_trigger_path().is_some_and(|path| fs::remove_file(path).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_holder_is_known_while_it_holds_the_lock() {
        let path = env::temp_dir().join(format!("fnstrip-lock-test-{}", process::id()));
        let _ = fs::remove_file(&path);
        assert_eq!(holder_at(&path), None);
        let instance = acquire_at(&path, "9.9.9").unwrap();
        assert_eq!(
            holder_at(&path),
            Some(Holder {
                pid: process::id(),
                version: "9.9.9".to_owned()
            })
        );
        drop(instance);
        // Let go: the file stays, but nobody holds it. (A program another test starts just then
        // has a copy of the open file, and so the lock, for an instant.)
        for _ in 0..100 {
            if holder_at(&path).is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(holder_at(&path), None);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn reads_what_the_holder_writes() {
        assert_eq!(
            parse_holder("4123 0.3.0\n"),
            Some(Holder {
                pid: 4123,
                version: "0.3.0".to_owned()
            })
        );
        assert_eq!(parse_holder(""), None);
        assert_eq!(parse_holder("x 0.3.0"), None);
    }
}
