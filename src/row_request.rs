//! `fnstrip --row NAME`: shows a row from outside, for a script or a keybinding. The command asks
//! the running renderer by a file in `$XDG_RUNTIME_DIR`, and it answers in another, so a name that
//! isn't there or a locked screen is said where it was asked.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use crate::{instance, stop};

/// How often the renderer looks for a request. The command looks for the answer more often.
pub(crate) const POLL: Duration = Duration::from_millis(100);
const ANSWER_POLL: Duration = Duration::from_millis(20);
/// The renderer may be waiting for a slow desktop.
const ANSWER_WAIT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Request {
    /// The command's process: once that's gone, nobody waits for an answer.
    process: u32,
    /// The row to show; none: back to the bar as it is without one.
    pub(crate) row: Option<String>,
}

fn directory() -> Option<PathBuf> {
    instance::lock_path()?.parent().map(Path::to_owned)
}

fn request_file(directory: &Path) -> PathBuf {
    directory.join("fnstrip-row")
}

/// One for each command, so that two at once don't take each other's.
fn answer_file(directory: &Path, process: u32) -> PathBuf {
    directory.join(format!("fnstrip-row-answer.{process}"))
}

/// Whole or not at all, as the other side may be reading.
fn write(path: &Path, process: u32, text: &str) -> Result<(), String> {
    let new = path.with_file_name(format!("fnstrip-row-new.{process}"));
    fs::write(&new, text)
        .and_then(|()| fs::rename(&new, path))
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn parse(text: &str) -> Option<Request> {
    let (process, row) = text.split_once('\n')?;
    Some(Request {
        process: process.parse().ok()?,
        row: (!row.is_empty()).then(|| row.to_owned()),
    })
}

// ---- The renderer's side -------------------------------------------------------------------

/// The request that waits, once.
pub(crate) fn take() -> Option<Request> {
    take_in(&directory()?)
}

fn take_in(directory: &Path) -> Option<Request> {
    let path = request_file(directory);
    let text = fs::read_to_string(&path).ok()?;
    fs::remove_file(&path).ok()?;
    parse(&text).filter(|request| running(request.process))
}

fn running(process: u32) -> bool {
    Path::new("/proc").join(process.to_string()).exists()
}

/// Tells the command that it's done, or why not.
pub(crate) fn answer(request: &Request, outcome: &Result<(), String>) {
    if let Some(directory) = directory() {
        answer_in(&directory, request, outcome);
    }
}

fn answer_in(directory: &Path, request: &Request, outcome: &Result<(), String>) {
    let path = answer_file(directory, request.process);
    let text = outcome.as_ref().err().map_or("", String::as_str);
    if let Err(error) = write(&path, request.process, text) {
        eprintln!("fnstrip: --row: {error}");
    }
}

// ---- The command's side --------------------------------------------------------------------

/// `fnstrip --row [NAME]`. Says nothing if it worked, as it's for scripts.
///
/// # Errors
///
/// What went wrong: fnstrip doesn't run or answer, there's no such row, or the screen is locked.
pub fn run(row: Option<&str>) -> Result<(), String> {
    let Some(holder) = instance::holder() else {
        return Err(if stop::stopped() {
            "it's stopped; to start it: fnstrip --start".to_owned()
        } else {
            "the bar isn't running (fnstrip --check says why)".to_owned()
        });
    };
    let directory = directory().ok_or("no XDG_RUNTIME_DIR, so no way to reach the bar")?;
    ask(&directory, std::process::id(), row, ANSWER_WAIT)?.unwrap_or_else(|| {
        Err(format!(
            "fnstrip {} (PID {}) didn't answer; it may be older than 0.9.0 (fnstrip --restart runs \
             the installed one)",
            holder.version, holder.pid
        ))
    })
}

/// None: no answer in time.
#[allow(
    clippy::type_complexity,
    reason = "the answer, if one came, if it could be asked"
)]
fn ask(
    directory: &Path,
    process: u32,
    row: Option<&str>,
    wait: Duration,
) -> Result<Option<Result<(), String>>, String> {
    let request = request_file(directory);
    let answer = answer_file(directory, process);
    let _ = fs::remove_file(&answer);
    let text = format!("{process}\n{}", row.unwrap_or_default());
    write(&request, process, &text)?;
    let mut waited = Duration::ZERO;
    while waited < wait {
        thread::sleep(ANSWER_POLL);
        waited += ANSWER_POLL;
        if let Ok(problem) = fs::read_to_string(&answer) {
            let _ = fs::remove_file(&answer);
            return Ok(Some(if problem.is_empty() {
                Ok(())
            } else {
                Err(problem)
            }));
        }
        // Another command's came right after, and its row is the one to show.
        if fs::read_to_string(&request).is_ok_and(|now| now != text) {
            return Ok(Some(Err(
                "another --row came right after this one".to_owned()
            )));
        }
    }
    // Not to be found by a renderer that starts later.
    let _ = fs::remove_file(&request);
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("fnstrip-row-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        folder
    }

    /// Answers the next request as the renderer would, and says what it was.
    fn answer_next(folder: &Path, outcome: Result<(), String>) -> thread::JoinHandle<Request> {
        let folder = folder.to_owned();
        thread::spawn(move || {
            loop {
                if let Some(request) = take_in(&folder) {
                    answer_in(&folder, &request, &outcome);
                    return request;
                }
                thread::sleep(Duration::from_millis(5));
            }
        })
    }

    #[test]
    fn a_request_is_answered_and_leaves_no_files() {
        let folder = folder("asked");
        let me = std::process::id();
        for (row, outcome) in [
            (Some("radio"), Ok(())),
            (Some("agents/claude"), Err("no such row".to_owned())),
            (None, Ok(())),
        ] {
            let renderer = answer_next(&folder, outcome.clone());
            assert_eq!(ask(&folder, me, row, WAIT), Ok(Some(outcome)));
            assert_eq!(renderer.join().unwrap().row.as_deref(), row);
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        }
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_request_nobody_waits_for_is_dropped() {
        let folder = folder("old");
        // Without an answer, the command takes it back.
        let soon = Duration::from_millis(60);
        assert_eq!(ask(&folder, std::process::id(), Some("a"), soon), Ok(None));
        assert_eq!(take_in(&folder), None);
        // Its command was killed: no process has this number.
        fs::write(request_file(&folder), format!("{}\nradio", u32::MAX)).unwrap();
        assert_eq!(take_in(&folder), None);
        assert!(!request_file(&folder).exists());
        for odd in ["", "radio", "x\nradio"] {
            fs::write(request_file(&folder), odd).unwrap();
            assert_eq!(take_in(&folder), None, "{odd:?}");
        }
        let _ = fs::remove_dir_all(&folder);
    }
}
