//! Whether the computer is locked, so the bar can lock with it (see `locked_bar`).
//!
//! Asked, on a thread of its own, of the first of these that can say:
//! - the `locked_status` command, if the config has one;
//! - Hyprland, over its socket (whichever program locks the screen);
//! - logind's `LockedHint`, which some desktops set as they lock.
//!
//! The bar follows the answers, which come every second or so. That's not enough to guard what
//! a tap runs, as the screen may have locked since the last one: [`LockWatch::refuses`] asks
//! again and waits for the answer.
//!
//! When nothing can say, the bar isn't locked. But once something has, no answer counts as
//! locked: a lock that can be opened by breaking the question is none.

use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::config::LockedStatus;

/// How often to ask while unlocked, and while locked (an unlock should show at once).
const UNLOCKED_INTERVAL: Duration = Duration::from_secs(1);
const LOCKED_INTERVAL: Duration = Duration::from_millis(250);
/// How long a tap waits for a fresh answer; none by then counts as locked.
const FRESH_WAIT: Duration = Duration::from_millis(600);
/// How long Hyprland, busctl or the command may take.
const ANSWER_TIMEOUT: Duration = Duration::from_millis(500);
/// Hyprland's list of layers is the longest answer.
const MAX_ANSWER: u64 = 256 * 1_024;
/// This many unanswered questions in a row lock the bar (one alone only refuses taps).
const MAX_UNANSWERED: u32 = 2;
/// How often the locked bar's battery level is read.
const BATTERY_INTERVAL: Duration = Duration::from_secs(10);
/// Hyprland is gone once none has run for this long (it can come back after a crash).
const GONE: Duration = Duration::from_secs(15);
/// The clocks drift apart by more than this only when the computer slept (or its time was set).
const SLEPT: Duration = Duration::from_secs(1);

/// What answers the question.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Source {
    Command,
    Hyprland,
    Logind,
}

/// The locked bar's facts, read while it shows.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Facts {
    pub(crate) time: String,
    /// The charge in percent, and whether it's on power.
    pub(crate) battery: Option<(u8, bool)>,
}

#[derive(Debug, Default)]
#[allow(clippy::struct_excessive_bools, reason = "independent facts")]
struct State {
    /// Questions asked by taps, and the latest that has its answer.
    asked: u64,
    answered: u64,
    /// The latest answer.
    locked: bool,
    /// There has been an answer.
    known: bool,
    /// Questions without an answer since the last one.
    unanswered: u32,
    /// The latest question is taking too long.
    overdue: bool,
    facts: Facts,
    closed: bool,
}

impl State {
    fn take(&mut self, answer: &Result<bool, String>) {
        self.overdue = false;
        match answer {
            Ok(locked) => {
                if self.known && self.unanswered > 0 {
                    eprintln!("fnstrip: lock: it's known again whether the screen is locked");
                }
                self.locked = *locked;
                self.known = true;
                self.unanswered = 0;
            }
            Err(error) => {
                if self.unanswered == 0 {
                    eprintln!(
                        "fnstrip: lock: can't tell whether the screen is locked ({error}); {}",
                        if self.known {
                            "the bar counts it as locked until it can"
                        } else {
                            "the bar stays unlocked"
                        }
                    );
                }
                self.unanswered = self.unanswered.saturating_add(1);
            }
        }
    }

    /// What the bar shows.
    const fn locked(&self) -> bool {
        self.known && (self.locked || self.overdue || self.unanswered >= MAX_UNANSWERED)
    }

    /// Whether a tap may run something, going by the latest answer.
    const fn refuses(&self) -> bool {
        self.known && (self.locked || self.overdue || self.unanswered > 0)
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Handle to the thread that asks. Dropped, it ends.
pub(crate) struct LockWatch {
    shared: Arc<Shared>,
}

impl LockWatch {
    /// None if the config turned it off, or there's no thread to be had.
    pub(crate) fn start(status: &LockedStatus, clock: &str) -> Option<Self> {
        let mut asker = Asker::new(status.clone())?;
        Self::with(clock, move || asker.ask())
    }

    pub(crate) fn with(
        clock: &str,
        ask: impl FnMut() -> Result<bool, String> + Send + 'static,
    ) -> Option<Self> {
        let shared = Arc::new(Shared::default());
        let worker = Arc::clone(&shared);
        let clock = clock.to_owned();
        let spawned = thread::Builder::new()
            .name("fnstrip-lock".into())
            .spawn(move || watch(&worker, &clock, ask));
        if let Err(error) = spawned {
            eprintln!("fnstrip: lock: not watching the lock screen: {error}");
            return None;
        }
        Some(Self { shared })
    }

    /// Whether the bar is to show as locked.
    pub(crate) fn locked(&self) -> bool {
        self.shared.state().locked()
    }

    /// Asks now, and waits for the answer: whether the computer is locked, or may be.
    pub(crate) fn refuses(&self) -> bool {
        let deadline = Instant::now() + FRESH_WAIT;
        let mut state = self.shared.state();
        state.asked += 1;
        let question = state.asked;
        self.shared.changed.notify_all();
        while state.answered < question {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                state.overdue = true;
                if state.known {
                    eprintln!("fnstrip: lock: no answer in time whether the screen is locked");
                }
                return state.refuses();
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        state.refuses()
    }

    pub(crate) fn facts(&self) -> Facts {
        self.shared.state().facts.clone()
    }
}

impl Drop for LockWatch {
    fn drop(&mut self) {
        self.shared.state().closed = true;
        self.shared.changed.notify_all();
    }
}

fn watch(shared: &Shared, clock: &str, mut ask: impl FnMut() -> Result<bool, String>) {
    let mut minute = None;
    let mut battery_read: Option<Instant> = None;
    loop {
        // Only questions asked before this one is put get its answer.
        let question = shared.state().asked;
        let answer = ask();
        // Before the bar hears of it, so it never shows the time it last locked.
        if answer == Ok(true) || shared.state().locked() {
            let now = crate::custom::now() / 60;
            if minute != Some(now) {
                minute = Some(now);
                let time = time(clock);
                shared.state().facts.time = time;
            }
            if battery_read.is_none_or(|at| at.elapsed() >= BATTERY_INTERVAL) {
                battery_read = Some(Instant::now());
                let battery = crate::meters::battery_charge();
                shared.state().facts.battery = battery;
            }
        }
        let locked = {
            let mut state = shared.state();
            state.take(&answer);
            state.answered = question;
            shared.changed.notify_all();
            state.locked()
        };
        let deadline = Instant::now()
            + if locked {
                LOCKED_INTERVAL
            } else {
                UNLOCKED_INTERVAL
            };
        let mut state = shared.state();
        while !state.closed && state.asked == question {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                break;
            }
            state = shared
                .changed
                .wait_timeout(state, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if state.closed {
            return;
        }
    }
}

/// The time as `date` writes it in `format`: it knows the time zone and the language.
fn time(format: &str) -> String {
    if format.is_empty() {
        return String::new();
    }
    Command::new("date")
        .arg(format!("+{format}"))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_default()
}

/// Notices that the computer has slept: its clock went on, and the monotonic one didn't.
pub(crate) struct SleepWatch {
    started: (Instant, SystemTime),
}

impl SleepWatch {
    pub(crate) fn new() -> Self {
        Self {
            started: (Instant::now(), SystemTime::now()),
        }
    }

    /// True once after each sleep (or a change of the clock, which does no harm).
    pub(crate) fn slept(&mut self) -> bool {
        self.slept_at(Instant::now(), SystemTime::now())
    }

    fn slept_at(&mut self, now: Instant, clock: SystemTime) -> bool {
        let expected = self.started.1 + now.saturating_duration_since(self.started.0);
        let apart = clock
            .duration_since(expected)
            .unwrap_or_else(|earlier| earlier.duration());
        if apart <= SLEPT {
            return false;
        }
        self.started = (now, clock);
        true
    }
}

// ---- Asking ------------------------------------------------------------------------------

struct Asker {
    /// `locked_status`, if it's a command.
    command: Option<String>,
    /// Hyprland has answered, so from then on only Hyprland's answer counts.
    hyprland: bool,
    /// Since when no Hyprland is running, though one has answered.
    gone: Option<Instant>,
}

impl Asker {
    fn new(status: LockedStatus) -> Option<Self> {
        let command = match status {
            LockedStatus::Off => return None,
            LockedStatus::Auto => None,
            LockedStatus::Command(command) => Some(command),
        };
        Some(Self {
            command,
            hyprland: false,
            gone: None,
        })
    }

    fn ask(&mut self) -> Result<bool, String> {
        if let Some(command) = &self.command {
            return ask_command(command, None);
        }
        match ask_hyprland() {
            Some(locked) => {
                self.hyprland = true;
                self.gone = None;
                Ok(locked)
            }
            None if self.expects_hyprland(hyprland_runs(), Instant::now()) => {
                Err("Hyprland doesn't answer".to_owned())
            }
            None => ask_logind(),
        }
    }

    /// Whether Hyprland still has to say, though it didn't. Not once it's been gone for a while:
    /// another desktop runs then, which would find the bar locked for good.
    fn expects_hyprland(&mut self, runs: bool, now: Instant) -> bool {
        if !self.hyprland {
            return false;
        }
        if runs {
            self.gone = None;
            return true;
        }
        let since = *self.gone.get_or_insert(now);
        if now.saturating_duration_since(since) < GONE {
            return true;
        }
        eprintln!("fnstrip: lock: Hyprland is gone; asking logind instead");
        self.hyprland = false;
        self.gone = None;
        false
    }
}

/// Asks once, for the setup check; commands are looked up on `search`.
pub(crate) fn test(
    status: &LockedStatus,
    search: &std::ffi::OsStr,
) -> Option<(Source, Result<bool, String>)> {
    Some(match status {
        LockedStatus::Off => return None,
        LockedStatus::Command(command) => (Source::Command, ask_command(command, Some(search))),
        LockedStatus::Auto => match ask_hyprland() {
            Some(locked) => (Source::Hyprland, Ok(locked)),
            None => (Source::Logind, ask_logind()),
        },
    })
}

/// Exit status 0: locked, as `status` says "on". One that can't be run, is killed or takes too
/// long is no answer.
pub(crate) fn ask_command(command: &str, search: Option<&std::ffi::OsStr>) -> Result<bool, String> {
    let mut shell = Command::new("sh");
    crate::desktop_env::give(&mut shell);
    if let Some(search) = search {
        shell.env("PATH", search);
    }
    let mut child = shell
        .arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|error| format!("sh: {error}"))?;
    let deadline = Instant::now() + ANSWER_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return match status.code() {
                    Some(0) => Ok(true),
                    Some(126 | 127) | None => Err(format!("`{command}`: {status}")),
                    Some(_) => Ok(false),
                };
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            Ok(None) | Err(_) => {
                crate::custom::kill_group(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("`{command}` takes too long"));
            }
        }
    }
}

/// None: no Hyprland that can say (its `locked` request is newer than some).
fn ask_hyprland() -> Option<bool> {
    hyprland("j/locked", |answer| parse_hyprland(&answer))
}

/// Whether one runs at all, answering or not.
pub(crate) fn hyprland_runs() -> bool {
    hyprland_sockets()
        .iter()
        .any(|socket| UnixStream::connect(socket).is_ok())
}

/// Sends a request to the Hyprland whose answer `read` can use, the bar's own first.
pub(crate) fn hyprland<T>(request: &str, read: impl Fn(String) -> Option<T>) -> Option<T> {
    hyprland_sockets()
        .iter()
        .find_map(|socket| read(request_at(socket, request)?))
}

fn hyprland_sockets() -> Vec<PathBuf> {
    let Some(directory) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return Vec::new();
    };
    let directory = PathBuf::from(directory).join("hypr");
    let own = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").map(|own| directory.join(own));
    // The bar's service can start before Hyprland, or outlive it: then it's the newest one.
    let mut others: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .filter(|(_, path)| Some(path) != own.as_ref())
        .collect();
    others.sort_by_key(|(started, _)| std::cmp::Reverse(*started));
    own.into_iter()
        .chain(others.into_iter().map(|(_, path)| path))
        .map(|instance| instance.join(".socket.sock"))
        .collect()
}

fn request_at(socket: &Path, request: &str) -> Option<String> {
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(ANSWER_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(ANSWER_TIMEOUT)).ok()?;
    stream.write_all(request.as_bytes()).ok()?;
    let mut answer = String::new();
    stream.take(MAX_ANSWER).read_to_string(&mut answer).ok()?;
    Some(answer)
}

/// `{"locked": true}`, however it's spaced.
fn parse_hyprland(answer: &str) -> Option<bool> {
    let (_, value) = answer.split_once("\"locked\"")?;
    let value = value.trim_start().strip_prefix(':')?.trim_start();
    if value.starts_with("true") {
        Some(true)
    } else if value.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn ask_logind() -> Result<bool, String> {
    let output = Command::new("busctl")
        .args(["--system", "--timeout=1", "get-property"])
        .args([
            "org.freedesktop.login1",
            "/org/freedesktop/login1/session/auto",
        ])
        .args(["org.freedesktop.login1.Session", "LockedHint"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("busctl: {error}"))?;
    match String::from_utf8_lossy(&output.stdout).trim() {
        "b true" => Ok(true),
        "b false" => Ok(false),
        _ => Err("logind doesn't answer".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};

    #[test]
    fn reads_hyprlands_answer() {
        assert_eq!(parse_hyprland("{\n    \"locked\": true\n}\n"), Some(true));
        assert_eq!(parse_hyprland("{\"locked\":false}"), Some(false));
        assert_eq!(parse_hyprland("unknown request"), None);
        assert_eq!(parse_hyprland("{\"locked\": maybe}"), None);
    }

    /// The bar's service can outlive Hyprland, into a session of another desktop.
    #[test]
    fn a_hyprland_thats_gone_doesnt_lock_the_bar_for_good() {
        let mut asker = Asker::new(LockedStatus::Auto).unwrap();
        let start = Instant::now();
        assert!(!asker.expects_hyprland(false, start), "never had one");
        asker.hyprland = true;
        assert!(asker.expects_hyprland(true, start), "busy");
        assert!(asker.expects_hyprland(false, start + GONE), "just gone");
        assert!(asker.expects_hyprland(true, start + GONE * 2), "back");
        assert!(asker.expects_hyprland(false, start + GONE * 3));
        assert!(!asker.expects_hyprland(false, start + GONE * 4));
        assert!(!asker.expects_hyprland(false, start + GONE * 4));
    }

    #[test]
    fn a_commands_exit_status_says_whether_its_locked() {
        assert_eq!(ask_command("true", None), Ok(true));
        assert_eq!(ask_command("exit 1", None), Ok(false));
        assert!(ask_command("fnstrip-no-such-command", None).is_err());
        let started = Instant::now();
        assert!(ask_command("sleep 5", None).is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn no_answer_counts_as_locked_only_once_there_has_been_one() {
        let failed = Err("test".to_owned());
        let mut state = State::default();
        for _ in 0..5 {
            state.take(&failed);
            assert!(!state.locked() && !state.refuses());
        }
        state.take(&Ok(false));
        assert!(!state.locked() && !state.refuses());
        // One miss refuses taps; the bar doesn't flicker for it.
        state.take(&failed);
        assert!(!state.locked() && state.refuses());
        state.take(&failed);
        assert!(state.locked() && state.refuses());
        state.take(&Ok(false));
        assert!(!state.locked() && !state.refuses());
        state.take(&Ok(true));
        assert!(state.locked() && state.refuses());
    }

    /// The gap this is for: the screen locked just after it was last asked.
    #[test]
    fn a_tap_gets_a_fresh_answer() {
        // 0: unlocked, 1: locked, 2: hangs.
        static ANSWER: AtomicU8 = AtomicU8::new(0);
        let watch = LockWatch::with("", || match ANSWER.load(Ordering::SeqCst) {
            2 => {
                thread::sleep(Duration::from_secs(2));
                Ok(false)
            }
            answer => Ok(answer == 1),
        })
        .unwrap();
        assert!(!watch.refuses());
        ANSWER.store(1, Ordering::SeqCst);
        assert!(watch.refuses() && watch.locked());
        ANSWER.store(0, Ordering::SeqCst);
        assert!(!watch.refuses() && !watch.locked());
        ANSWER.store(2, Ordering::SeqCst);
        assert!(watch.refuses() && watch.locked());
    }

    #[test]
    fn a_sleep_shows_as_the_clocks_drifting_apart() {
        let mut watch = SleepWatch::new();
        let (start, clock) = watch.started;
        let after = |seconds| Duration::from_secs(seconds);
        assert!(!watch.slept_at(start + after(60), clock + after(60)));
        assert!(watch.slept_at(start + after(61), clock + after(3_600)));
        assert!(!watch.slept_at(start + after(62), clock + after(3_601)));
    }
}
