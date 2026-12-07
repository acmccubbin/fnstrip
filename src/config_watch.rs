//! Notices the config file changing while fnstrip runs, so the bar can say so (the About
//! page, with Restart to apply it).
//!
//! A thread looks at the file's modification time and size once a second (std has no file
//! notifications, and this crate has no `unsafe`). A change counts once the file has held
//! still for one look, so an editor saving in steps is one change.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

const INTERVAL: Duration = Duration::from_secs(1);

/// Set when the file has changed since the bar last looked (see [`take_change`]).
static CHANGED: AtomicBool = AtomicBool::new(false);

/// What a look at the file sees: `None` while there's no file.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// Starts watching the config file (once per process).
pub(crate) fn start() {
    let Some(path) = crate::config::config_path() else {
        return;
    };
    let spawned = thread::Builder::new()
        .name("fnstrip-config-watch".into())
        .spawn(move || {
            let mut known = stamp(&path);
            let mut pending: Option<Stamp> = None;
            loop {
                thread::sleep(INTERVAL);
                let now = stamp(&path);
                pending = match pending {
                    // Still as it was last time: settled.
                    Some(previous) if previous == now => {
                        known = now;
                        CHANGED.store(true, Ordering::Relaxed);
                        None
                    }
                    _ if now != known => Some(now),
                    _ => None,
                };
            }
        });
    if let Err(error) = spawned {
        eprintln!("fnstrip: not watching the config for changes: {error}");
    }
}

/// True once per settled change of the config file.
pub(crate) fn take_change() -> bool {
    CHANGED.swap(false, Ordering::Relaxed)
}
