//! Notices the config file, or a row in `rows/`, changing while fnstrip runs, so the bar can say so (the About
//! page, with Restart to apply it).
//!
//! A thread looks at the file's modification time and size once a second (std has no file
//! notifications, and this crate has no `unsafe`). A change counts once the file has held
//! still for one look, so an editor saving in steps is one change.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

const INTERVAL: Duration = Duration::from_secs(1);

/// Set when the file has changed since the bar last looked (see [`take_change`]).
static CHANGED: AtomicBool = AtomicBool::new(false);

/// What a look sees: each file there is, with its time and size.
type Stamp = Vec<(PathBuf, SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let rows = crate::config::all_row_files(path);
    std::iter::once(path.to_owned())
        .chain(rows)
        .filter_map(|file| {
            let metadata = std::fs::metadata(&file).ok()?;
            Some((file, metadata.modified().ok()?, metadata.len()))
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_row_added_edited_or_removed_is_a_change() {
        let directory = std::env::temp_dir().join(format!("fnstrip-watch-{}", std::process::id()));
        let rows = directory.join("rows");
        fs::create_dir_all(&directory).unwrap();
        let config = directory.join("config.toml");
        let mut looks = vec![stamp(&config)];
        let mut look = || looks.push(stamp(&config));
        fs::write(&config, "").unwrap();
        look();
        // Also when the folder itself is new.
        fs::create_dir(&rows).unwrap();
        fs::write(rows.join("radio.toml"), "a").unwrap();
        look();
        fs::write(rows.join("radio.toml"), "ab").unwrap();
        look();
        fs::rename(rows.join("radio.toml"), rows.join("radio.toml.off")).unwrap();
        look();
        fs::create_dir(rows.join("agents")).unwrap();
        fs::write(rows.join("agents/claude.toml"), "a").unwrap();
        look();
        let still = stamp(&config);
        fs::remove_dir_all(&directory).unwrap();
        for pair in looks.windows(2) {
            assert_ne!(pair[0], pair[1]);
        }
        assert_eq!(looks.last(), Some(&still));
    }
}
