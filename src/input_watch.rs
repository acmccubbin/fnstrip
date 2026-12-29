//! Whether anything else was pressed while Fn was down. `T1Bridge` tells of Fn and of touches on
//! the bar, not of the keyboard, so Fn held for Page Down looks like Fn held by itself.
//!
//! The desktop can say that there was input (Wayland's `ext-idle-notify-v1`, which idle timers
//! use): only when, not which key, or whether it was the keyboard at all or the mouse. It's asked
//! at a press of Fn, over a connection of its own that ends with the press, so nothing wakes up
//! for typing. Fn held down repeats, as any key does, and that's input as well: a steady beat, until
//! another key breaks it. A desktop without it, or that doesn't answer, leaves Fn as it is.
//!
//! `dim_after` asks the same question for as long as fnstrip runs, with a longer wait: [`IdleWatch`].

use std::env;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// The desktop calls it idle after this long without input, and says when there's some again.
const QUIET: Duration = Duration::from_millis(20);
/// It can say so this much late.
const LATE: Duration = Duration::from_millis(40);
/// Fn itself is input to the desktop, and it can hear of its release before fnstrip does. What
/// comes this shortly before the release counts as that.
const RELEASE: Duration = Duration::from_millis(60);
/// Input sooner than this after Fn isn't Fn repeating: no keyboard is set to repeat so soon.
const REPEAT_DELAY: Duration = Duration::from_millis(150);
/// A beat slower than this isn't a key repeating (14 times a second; usual are 25 to 60).
const SLOWEST_BEAT: Duration = Duration::from_millis(70);
/// A silence longer than this ends one whose beat isn't known.
const UNKNOWN_BEAT: Duration = Duration::from_millis(100);
/// A message longer than this isn't one that's expected here.
const MAX_MESSAGE: usize = 4096;
/// How long after losing the desktop to look for it again.
const RECONNECT: Duration = Duration::from_secs(5);

const NOTIFIER: &str = "ext_idle_notifier_v1";
const SEAT: &str = "wl_seat";

// The objects, numbered as the protocol wants it: the display is 1, and then in the order made.
const DISPLAY: u32 = 1;
const REGISTRY: u32 = 2;
const LISTED: u32 = 3;
const SEAT_ID: u32 = 4;
const NOTIFIER_ID: u32 = 5;
const NOTIFICATION: u32 = 6;

/// What the desktop said during one press of Fn, in time since it was asked.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Seen {
    /// It ignores what keeps the screen on, such as a playing video: no word means input.
    sure: bool,
    /// It was quiet right after the press.
    quiet_first: bool,
    /// It was quiet at some time.
    quiet: bool,
    /// The first input after the press.
    first: Option<Duration>,
    /// It's quiet now: the last input was then.
    last: Option<Duration>,
    /// The shortest and the longest silence between two inputs since the first. A repeat faster
    /// than [`QUIET`] has none.
    shortest: Option<Duration>,
    longest: Duration,
}

impl Seen {
    fn idled(&mut self, at: Duration) {
        let last = at.saturating_sub(QUIET);
        if !self.quiet {
            self.quiet = true;
            self.quiet_first = at <= QUIET + LATE;
            if !self.quiet_first {
                self.first = Some(last);
            }
        }
        self.last = Some(last);
    }

    fn resumed(&mut self, at: Duration) {
        let last = self.last.take();
        if self.first.is_none() {
            self.first = Some(at);
        } else if let Some(last) = last {
            let silence = at.saturating_sub(last);
            self.shortest = Some(
                self.shortest
                    .map_or(silence, |shortest| shortest.min(silence)),
            );
            self.longest = self.longest.max(silence);
        }
    }

    /// Whether there was input other than Fn. `held`: how long Fn was down; `tap`: it was so
    /// short that it's a tap otherwise.
    ///
    /// A tap must not get lost because the pointer was moving or a last letter was let go: there it
    /// takes quiet, and then a key.
    fn other_input(self, held: Duration, tap: bool) -> bool {
        let Some(until) = held.checked_sub(RELEASE) else {
            return false;
        };
        let Some(first) = self.first.filter(|first| *first <= until) else {
            return !tap && self.sure && !self.quiet && until > QUIET + LATE;
        };
        if !self.quiet_first {
            return !tap;
        }
        first < REPEAT_DELAY || !self.beats_until(held)
    }

    /// Since the first input, it's a steady beat to the end, as Fn repeating is. Another key stops
    /// that: it repeats itself, but only after the same wait as Fn did.
    fn beats_until(self, end: Duration) -> bool {
        let limit = match self.shortest {
            Some(beat) if beat > SLOWEST_BEAT => return false,
            Some(beat) => beat * 2 + Duration::from_millis(10),
            None => UNKNOWN_BEAT,
        };
        let silence = self
            .last
            .map_or(Duration::ZERO, |last| end.saturating_sub(last));
        self.longest.max(silence) <= limit
    }
}

#[derive(Default)]
struct Shared {
    seen: Seen,
    asked: Option<Instant>,
    stream: Option<UnixStream>,
    over: bool,
}

/// One press of Fn, watched. Dropped, it ends.
pub(crate) struct InputWatch {
    shared: Arc<Mutex<Shared>>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl InputWatch {
    pub(crate) fn start() -> Option<Self> {
        // Tests don't ask the desktop they run on.
        if cfg!(test) {
            return None;
        }
        Self::with(socket)
    }

    #[cfg(test)]
    fn on(path: PathBuf) -> Option<Self> {
        Self::with(move || Some(path))
    }

    /// `find`: where the desktop is. It's asked on the thread, as it may have to wait.
    fn with(find: impl FnOnce() -> Option<PathBuf> + Send + 'static) -> Option<Self> {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let theirs = Arc::clone(&shared);
        thread::Builder::new()
            .name("fnstrip-input".into())
            .spawn(move || {
                // No answer is an answer: Fn works as it does without this.
                if let Some(path) = find() {
                    let _ = watch(&path, &theirs);
                }
            })
            .ok()?;
        Some(Self { shared })
    }

    /// Whether there was input other than Fn, now that it's released after `held`.
    pub(crate) fn other_input(&self, held: Duration, tap: bool) -> bool {
        let shared = lock(&self.shared);
        // Whichever is shorter: asked late, the release came sooner after it.
        let held = shared
            .asked
            .map_or(Duration::ZERO, |asked| asked.elapsed().min(held));
        shared.seen.other_input(held, tap)
    }

    /// One that has seen input `at` after the press, or none.
    #[cfg(test)]
    pub(crate) fn having_seen(at: Option<Duration>) -> Self {
        let seen = Seen {
            sure: true,
            quiet_first: true,
            quiet: true,
            first: at,
            last: at,
            ..Seen::default()
        };
        let shared = Shared {
            seen,
            asked: Instant::now().checked_sub(Duration::from_secs(60)),
            ..Shared::default()
        };
        Self {
            shared: Arc::new(Mutex::new(shared)),
        }
    }
}

impl Drop for InputWatch {
    fn drop(&mut self) {
        let mut shared = lock(&self.shared);
        shared.over = true;
        if let Some(stream) = shared.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

/// Whether there's been no input for a while, for as long as fnstrip runs.
pub(crate) struct IdleWatch {
    idle: Arc<AtomicBool>,
}

impl IdleWatch {
    /// Never idle on a desktop that can't say, rather than dark under someone who's typing.
    pub(crate) fn start(after: Duration) -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        Self::with(socket, after)
    }

    /// `find` is asked again and again: the bar's service can start before the desktop, or outlive it.
    fn with(find: impl Fn() -> Option<PathBuf> + Send + 'static, after: Duration) -> Option<Self> {
        let idle = Arc::new(AtomicBool::new(false));
        let theirs = Arc::downgrade(&idle);
        let tell = move |now: bool| {
            theirs
                .upgrade()
                .map(|idle| idle.store(now, Ordering::Relaxed))
                .is_some()
        };
        thread::Builder::new()
            .name("fnstrip-idle".into())
            .spawn(move || {
                loop {
                    let ended = find()
                        .ok_or(std::io::ErrorKind::NotFound.into())
                        .and_then(UnixStream::connect)
                        .and_then(|mut stream| {
                            listen(&mut stream, after, |heard| {
                                tell(heard == Heard::Idle);
                            })
                        });
                    if !tell(false) {
                        return;
                    }
                    if ended.is_ok() {
                        eprintln!(
                            "fnstrip: dim_after: your desktop can't say when there's no input, so \
                             the bar doesn't dim"
                        );
                        return;
                    }
                    // It went away, or isn't there yet.
                    thread::sleep(RECONNECT);
                }
            })
            .map_err(|error| eprintln!("fnstrip: dim_after: {error}"))
            .ok()?;
        Some(Self { idle })
    }

    pub(crate) fn idle(&self) -> bool {
        self.idle.load(Ordering::Relaxed)
    }

    /// One that says what the test tells it.
    #[cfg(test)]
    pub(crate) fn saying(idle: &Arc<AtomicBool>) -> Self {
        Self {
            idle: Arc::clone(idle),
        }
    }
}

/// Whether the desktop can say that there was input, for the setup check.
pub(crate) fn available() -> bool {
    let Some(watch) = InputWatch::with(socket) else {
        return false;
    };
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(500) {
        if lock(&watch.shared).asked.is_some() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

/// The desktop's socket.
fn socket() -> Option<PathBuf> {
    let own = env::var_os("WAYLAND_DISPLAY").filter(|name| !name.is_empty());
    let directory = env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    desktop_in(Path::new(&directory), own.as_deref().map(Path::new))
}

/// `own`, which is `WAYLAND_DISPLAY`, in `directory` unless it's a full path. The bar's service is
/// often started before the desktop, and then doesn't have it: then it's the first desktop there that
/// answers. One that runs in a window of another came later.
fn desktop_in(directory: &Path, own: Option<&Path>) -> Option<PathBuf> {
    let mut found: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(b"wayland-")
        })
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_socket()))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    found.sort();
    own.map(|own| directory.join(own))
        .into_iter()
        .chain(found.into_iter().map(|(_, path)| path))
        .find(|path| UnixStream::connect(path).is_ok())
}

fn watch(path: &Path, shared: &Mutex<Shared>) -> std::io::Result<()> {
    let mut stream = UnixStream::connect(path)?;
    {
        let mut shared = lock(shared);
        if shared.over {
            return Ok(());
        }
        shared.stream = Some(stream.try_clone()?);
    }
    listen(&mut stream, QUIET, |heard| {
        let mut shared = lock(shared);
        let at = shared.asked.map_or(Duration::ZERO, |asked| asked.elapsed());
        match heard {
            Heard::Asked { sure } => {
                shared.seen.sure = sure;
                shared.asked = Some(Instant::now());
            }
            Heard::Idle => shared.seen.idled(at),
            Heard::Input => shared.seen.resumed(at),
            // What was seen so far may be wrong.
            Heard::Error => shared.seen = Seen::default(),
        }
    })
}

/// What [`listen`] tells.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Heard {
    /// The desktop can say, and is being asked now. `sure`: see [`Seen::sure`].
    Asked {
        sure: bool,
    },
    Idle,
    Input,
    Error,
}

/// Has the desktop say when there's been no input for `quiet`, and when there's some again, until the
/// connection ends. `Ok`: it can't say, or took it as a mistake.
fn listen(
    stream: &mut UnixStream,
    quiet: Duration,
    mut tell: impl FnMut(Heard),
) -> std::io::Result<()> {
    // The list of what the desktop has, and a word when that's all.
    let mut request = message(DISPLAY, 1, &[Word(REGISTRY)]);
    request.extend(message(DISPLAY, 0, &[Word(LISTED)]));
    stream.write_all(&request)?;
    let (mut seat, mut notifier) = (None, None);
    loop {
        let (object, event, body) = read_message(stream)?;
        match (object, event) {
            (REGISTRY, 0) => match global(&body) {
                Some((name, SEAT, _)) => seat = seat.or(Some(name)),
                Some((name, NOTIFIER, version)) => notifier = Some((name, version.min(2))),
                _ => {}
            },
            (LISTED, 0) => {
                let (Some(seat), Some((notifier, version))) = (seat, notifier) else {
                    return Ok(());
                };
                let quiet = u32::try_from(quiet.as_millis()).unwrap_or(u32::MAX);
                let bind = |name, interface, version, id| {
                    let parts = [Word(name), Text(interface), Word(version), Word(id)];
                    message(REGISTRY, 0, &parts)
                };
                let mut request = bind(seat, SEAT, 1, SEAT_ID);
                request.extend(bind(notifier, NOTIFIER, version, NOTIFIER_ID));
                // Version 2 has one that a playing video doesn't hold up.
                let kind = if version >= 2 { 2 } else { 1 };
                let parts = [Word(NOTIFICATION), Word(quiet), Word(SEAT_ID)];
                request.extend(message(NOTIFIER_ID, kind, &parts));
                tell(Heard::Asked { sure: version >= 2 });
                stream.write_all(&request)?;
            }
            (NOTIFICATION, 0) => tell(Heard::Idle),
            (NOTIFICATION, 1) => tell(Heard::Input),
            (DISPLAY, 0) => {
                tell(Heard::Error);
                return Ok(());
            }
            _ => {}
        }
    }
}

enum Part<'a> {
    Word(u32),
    Text(&'a str),
}
use Part::{Text, Word};

/// A request: the object, then size and opcode in one word, then the parts, all in words.
fn message(object: u32, opcode: u32, parts: &[Part]) -> Vec<u8> {
    let mut body = Vec::new();
    for part in parts {
        match part {
            Word(word) => body.extend(word.to_ne_bytes()),
            Text(text) => {
                // Its length counts the zero at its end, but not what fills up the word.
                let length = text.len() + 1;
                body.extend(u32::try_from(length).unwrap_or(0).to_ne_bytes());
                body.extend(text.as_bytes());
                body.resize(body.len() + 1 + (length.next_multiple_of(4) - length), 0);
            }
        }
    }
    let size = u32::try_from(8 + body.len()).unwrap_or(0);
    let mut bytes = object.to_ne_bytes().to_vec();
    bytes.extend((size << 16 | opcode).to_ne_bytes());
    bytes.extend(body);
    bytes
}

fn read_message(stream: &mut impl Read) -> std::io::Result<(u32, u32, Vec<u8>)> {
    let mut head = [0; 8];
    stream.read_exact(&mut head)?;
    let (object, rest) = (word(&head, 0), word(&head, 4));
    let (Some(object), Some(rest)) = (object, rest) else {
        return Err(std::io::ErrorKind::InvalidData.into());
    };
    let size = (rest >> 16) as usize;
    if !(8..=MAX_MESSAGE).contains(&size) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; size - 8];
    stream.read_exact(&mut body)?;
    Ok((object, rest & 0xffff, body))
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at + 4)?;
    Some(u32::from_ne_bytes(bytes.try_into().ok()?))
}

/// What the desktop lists: a number to ask for it by, its name and its version.
fn global(body: &[u8]) -> Option<(u32, &str, u32)> {
    let length = word(body, 4)? as usize;
    let end = 8_usize.checked_add(length)?;
    let text = std::str::from_utf8(body.get(8..end.checked_sub(1)?)?).ok()?;
    let version = word(body, end.next_multiple_of(4))?;
    Some((word(body, 0)?, text, version))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn seen(events: &[(u64, bool)]) -> Seen {
        let mut seen = Seen {
            sure: true,
            ..Seen::default()
        };
        for &(at, idle) in events {
            if idle {
                seen.idled(ms(at));
            } else {
                seen.resumed(ms(at));
            }
        }
        seen
    }

    /// What the desktop says for input at these times.
    fn inputs(times: impl IntoIterator<Item = u64>, end: u64) -> Seen {
        let mut seen = seen(&[]);
        let mut last = 0;
        for at in times.into_iter().chain([end]) {
            if at - last > 20 {
                seen.idled(ms(last + 20));
                if at < end {
                    seen.resumed(ms(at));
                }
            }
            last = at;
        }
        seen
    }

    /// Fn from `from` on, repeating after `delay` every `beat`, until `to`.
    fn repeat(from: u64, delay: u64, beat: usize, to: u64) -> impl Iterator<Item = u64> {
        (from + delay..to).step_by(beat)
    }

    /// Recorded with Hyprland on a MacBookPro13,3 (250 ms, then 40 a second): Fn held three times by
    /// itself or with the down arrow, and tapped.
    #[test]
    fn recorded_presses_are_told_apart() {
        for held in [2_376, 2_796] {
            assert!(!inputs(repeat(0, 248, 25, held), held).other_input(ms(held), false));
        }
        let arrow = repeat(0, 248, 25, 1_024).chain([1_085, 1_874, 1_929]);
        assert!(inputs(arrow, 2_847).other_input(ms(2_847), false));
        assert!(!inputs([], 60).other_input(ms(60), true));
    }

    #[test]
    fn a_key_breaks_the_beat_at_any_speed_and_time() {
        // As people set it, from slow to fast; the last two are too fast to hear single beats.
        for (delay, beat) in [
            (600, 40),
            (660, 30),
            (400, 33),
            (250, 25),
            (200, 22),
            (200, 16),
            (180, 10),
        ] {
            for held in [810, 1_000, 1_501, 3_000] {
                let alone = inputs(repeat(0, delay, beat, held), held);
                assert!(!alone.other_input(ms(held), false), "{delay} {beat} {held}");
                // Released as a beat comes, which the desktop hears first.
                let mut late = alone;
                late.resumed(ms(held - 2));
                assert!(!late.other_input(ms(held), false), "{delay} {beat} {held}");
                // A key tapped for 90 ms, at any time but the very end.
                for key in (70..held - 200).step_by(7) {
                    let tapped = repeat(0, delay, beat, key).chain([key, key + 90]);
                    let seen = inputs(tapped, held);
                    assert!(
                        seen.other_input(ms(held), false),
                        "{delay} {beat} {held} {key}: {seen:?}"
                    );
                    // Held to the end, it repeats itself.
                    let kept = repeat(0, delay, beat, key)
                        .chain([key])
                        .chain(repeat(key, delay, beat, held));
                    let seen = inputs(kept, held);
                    assert!(
                        seen.other_input(ms(held), false),
                        "{delay} {beat} {held} {key}: {seen:?}"
                    );
                }
            }
            // A slow tap, in which Fn begins to repeat, is a tap.
            for held in [80, 250, 300] {
                let tap = inputs(repeat(0, delay, beat, held), held);
                assert!(!tap.other_input(ms(held), true), "{delay} {beat} {held}");
            }
        }
        // A beat that's late once, as when the desktop is busy.
        let busy = repeat(0, 250, 25, 700).chain(repeat(705, 25, 25, 1_000));
        assert!(!inputs(busy, 1_000).other_input(ms(1_000), false));
    }

    #[test]
    fn a_desktop_that_does_not_repeat_fn_is_understood_too() {
        let quiet = (21, true);
        assert!(!seen(&[quiet]).other_input(ms(1_000), false));
        assert!(!seen(&[quiet, (995, false)]).other_input(ms(1_000), false));
        assert!(!seen(&[quiet, (941, false)]).other_input(ms(1_000), false));
        assert!(seen(&[quiet, (70, false)]).other_input(ms(1_000), false));
        assert!(inputs([500, 590], 1_000).other_input(ms(1_000), false));
        assert!(inputs([300, 380, 500, 590], 1_000).other_input(ms(1_000), false));
        // So soon after Fn that it wasn't quiet first, or without a pause at all.
        assert!(seen(&[(110, true)]).other_input(ms(1_000), false));
        assert!(seen(&[]).other_input(ms(1_000), false));
    }

    #[test]
    fn a_tap_only_yields_to_a_key_after_quiet() {
        let quiet = (21, true);
        assert!(!seen(&[quiet]).other_input(ms(90), true));
        assert!(!seen(&[quiet, (88, false)]).other_input(ms(90), true));
        assert!(!seen(&[quiet, (22, false)]).other_input(ms(50), true));
        // Fn and Page Down, quickly.
        assert!(seen(&[quiet, (70, false)]).other_input(ms(180), true));
        // The pointer moving all the while, or a letter let go just after.
        assert!(!seen(&[]).other_input(ms(250), true));
        assert!(!seen(&[(90, true), (150, false)]).other_input(ms(250), true));
    }

    #[test]
    fn a_desktop_that_cannot_say_changes_nothing() {
        let silent = Seen::default();
        for held in [0, 90, 1_000, 60_000] {
            assert!(!silent.other_input(ms(held), false));
            assert!(!silent.other_input(ms(held), true));
        }
    }

    #[test]
    fn messages_are_whole_words() {
        let bytes = message(2, 0, &[Word(7), Text("wl_seat"), Word(1), Word(4)]);
        assert_eq!(bytes.len(), 8 + 4 + 4 + 8 + 4 + 4);
        for name in ["", "a", "ab", "abc", "abcd", SEAT, NOTIFIER] {
            let bytes = message(REGISTRY, 0, &[Word(25), Text(name), Word(2)]);
            assert_eq!(bytes.len() % 4, 0);
            let (object, opcode, body) = read_message(&mut bytes.as_slice()).unwrap();
            assert_eq!((object, opcode), (REGISTRY, 0));
            assert_eq!(global(&body), Some((25, name, 2)), "{name}");
            // Cut short anywhere, it's nothing, not a crash.
            for end in 0..body.len() {
                assert_eq!(global(&body[..end]), None);
                assert!(read_message(&mut &bytes[..end]).is_err());
            }
        }
        let mut huge = 1_u32.to_ne_bytes().to_vec();
        huge.extend(u32::MAX.to_ne_bytes());
        assert!(read_message(&mut huge.as_slice()).is_err());
        let long = [1_u32.to_ne_bytes(), u32::MAX.to_ne_bytes()].concat();
        assert_eq!(global(&long), None);
    }

    /// With the desktop this runs on; Hyprland's `force_idle` is its input.
    #[test]
    #[ignore = "asks the Hyprland it runs on; keep your hands off the keys and the trackpad"]
    fn hyprland_tells_input_from_none() {
        assert!(available());
        for (key, tap) in [(false, false), (true, false), (false, true), (true, true)] {
            for _ in 0..5 {
                let watch = InputWatch::on(socket().unwrap()).unwrap();
                let pressed = Instant::now();
                thread::sleep(ms(70));
                if key {
                    let told = std::process::Command::new("hyprctl")
                        .args(["dispatch", "hl.dsp.force_idle(0)"])
                        .output();
                    assert!(told.unwrap().status.success());
                }
                thread::sleep(ms(if tap { 130 } else { 900 }));
                assert_eq!(watch.other_input(pressed.elapsed(), tap), key, "tap: {tap}");
            }
        }
    }

    /// As the bar's service is after a start of the computer: it began before the desktop, so
    /// nobody told it `WAYLAND_DISPLAY`.
    #[test]
    fn the_desktop_is_found_without_being_told() {
        let folder = env::temp_dir().join(format!("fnstrip-desktops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(desktop_in(&folder, None), None, "not there yet");
        assert_eq!(desktop_in(&folder.join("none"), None), None);
        // What a crashed one left behind, its lock, and other programs' sockets.
        drop(UnixListener::bind(folder.join("wayland-0")).unwrap());
        std::fs::write(folder.join("wayland-1.lock"), "").unwrap();
        let _other = UnixListener::bind(folder.join("pipewire-0")).unwrap();
        assert_eq!(desktop_in(&folder, None), None);
        let _desktop = UnixListener::bind(folder.join("wayland-1")).unwrap();
        thread::sleep(ms(20));
        let _nested = UnixListener::bind(folder.join("wayland-2")).unwrap();
        let first = Some(folder.join("wayland-1"));
        assert_eq!(desktop_in(&folder, None), first);
        for (own, found) in [("wayland-2", "wayland-2"), ("wayland-0", "wayland-1")] {
            let own = Some(Path::new(own));
            assert_eq!(desktop_in(&folder, own), Some(folder.join(found)));
        }
        let full = folder.join("wayland-2");
        assert_eq!(desktop_in(Path::new(""), Some(&full)), Some(full.clone()));
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Run it with and without `WAYLAND_DISPLAY`.
    #[test]
    #[ignore = "asks the Hyprland it runs on; keep your hands off the keys and the trackpad"]
    fn hyprland_tells_when_its_idle() {
        let watch = IdleWatch::with(socket, Duration::from_secs(1)).unwrap();
        let becomes = |idle: bool| {
            let since = Instant::now();
            while since.elapsed() < Duration::from_secs(15) {
                if watch.idle() == idle {
                    return true;
                }
                thread::sleep(ms(10));
            }
            false
        };
        assert!(becomes(true));
        let told = std::process::Command::new("hyprctl")
            .args(["dispatch", "hl.dsp.force_idle(0)"])
            .output();
        assert!(told.unwrap().status.success());
        assert!(becomes(false) && becomes(true));
    }

    /// With a stand-in for the desktop, and then one that can't say.
    #[test]
    fn idle_lasts_until_input_or_the_end_of_the_desktop() {
        for knows in [true, false] {
            let path = env::temp_dir().join(format!("fnstrip-idle-{knows}-{}", std::process::id()));
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path).unwrap();
            let place = path.clone();
            let find = move || Some(place.clone());
            let watch = IdleWatch::with(find, Duration::from_secs(60)).unwrap();
            let (mut stream, _) = listener.accept().unwrap();
            for _ in 0..2 {
                read_message(&mut stream).unwrap();
            }
            let notifier = if knows { NOTIFIER } else { "other" };
            for (name, interface) in [(1, SEAT), (2, notifier)] {
                let parts = [Word(name), Text(interface), Word(2)];
                stream.write_all(&message(REGISTRY, 0, &parts)).unwrap();
            }
            stream.write_all(&message(LISTED, 0, &[Word(0)])).unwrap();
            if knows {
                read_message(&mut stream).unwrap();
                read_message(&mut stream).unwrap();
                let (_, _, body) = read_message(&mut stream).unwrap();
                assert_eq!(word(&body, 4), Some(60_000));
                for event in [0, 1, 0] {
                    assert_eq!(watch.idle(), event == 1);
                    stream
                        .write_all(&message(NOTIFICATION, event, &[]))
                        .unwrap();
                    thread::sleep(ms(100));
                }
                assert!(watch.idle());
            }
            drop(stream);
            thread::sleep(ms(100));
            assert!(!watch.idle());
            let _ = std::fs::remove_file(&path);
        }
    }

    /// The whole exchange, with a stand-in for the desktop.
    #[test]
    fn it_asks_the_desktop_and_leaves_with_the_press() {
        let path = env::temp_dir().join(format!("fnstrip-input-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let desktop = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            assert_eq!(read_message(&mut stream).unwrap().0, DISPLAY);
            assert_eq!(read_message(&mut stream).unwrap().0, DISPLAY);
            for (name, interface, version) in [(1, SEAT, 9), (3, "other", 1), (25, NOTIFIER, 2)] {
                let parts = [Word(name), Text(interface), Word(version)];
                stream.write_all(&message(REGISTRY, 0, &parts)).unwrap();
            }
            stream.write_all(&message(LISTED, 0, &[Word(0)])).unwrap();
            let (_, _, body) = read_message(&mut stream).unwrap();
            assert_eq!((word(&body, 16), word(&body, 20)), (Some(1), Some(SEAT_ID)));
            let (_, _, body) = read_message(&mut stream).unwrap();
            assert_eq!(word(&body, 0), Some(25));
            let (object, kind, body) = read_message(&mut stream).unwrap();
            assert_eq!((object, kind), (NOTIFIER_ID, 2));
            assert_eq!(word(&body, 4), Some(20));
            stream.write_all(&message(NOTIFICATION, 0, &[])).unwrap();
            thread::sleep(ms(30));
            stream.write_all(&message(NOTIFICATION, 1, &[])).unwrap();
            // The connection ends with the press.
            assert!(read_message(&mut stream).is_err());
        });
        let watch = InputWatch::on(path.clone()).unwrap();
        thread::sleep(ms(300));
        assert!(watch.other_input(ms(10_000), false));
        assert!(!watch.other_input(ms(10), false), "after the release");
        drop(watch);
        desktop.join().unwrap();
        let _ = std::fs::remove_file(&path);
        // Nobody there: no input that it knows of.
        let nobody = InputWatch::on(path).unwrap();
        thread::sleep(ms(30));
        assert!(!nobody.other_input(ms(1_000), false));
    }
}
