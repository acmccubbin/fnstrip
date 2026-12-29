//! Production built-in renderer for the first private Touch Bar cutover.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{ErrorKind, Read as _};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use t1_platform::diagnostics::{Component, Outcome, Record, Stage, emit};
use t1_platform::frame_memfd::RendererFrame;
use t1_platform::seqpacket::{self, SeqPacketClient, SeqPacketError};
use t1_touchbar_hw::digitizer::DisplayDimensions;
use t1_touchbar_hw::packet::MAX_PACKET_LENGTH;
use t1_touchbar_hw::wire::{
    self, AncillaryMetadata, ClientMessage, Envelope, ErrorCode, FeatureBits, Hello, HelloAck,
    InputContact, KeyCode, RegisterBuffer, ServiceMessage, StepDirection as WireStepDirection,
    SubmitFrame, TapKeys, WireInputFrame,
};

use crate::about::{AboutButton, AboutPage, Tone};
use crate::activity::Activity;
use crate::bar_saver::{BarSaver, SaverWatch};
use crate::brightness::{self, Light};
use crate::config::{Config, Press, SaverArt};
use crate::desktop_provider::{DesktopAction, DesktopCapabilities, DesktopProvider, DesktopState};
use crate::dimming::{self, Dimming};
use crate::extras::{Extras, LiveFaces};
use crate::framebuffer::Xrgb8888Frame;
use crate::gesture::{DisplayContact, GestureEngine, GestureSettings};
use crate::input_watch::{IdleWatch, InputWatch};
use crate::intro::Intro;
use crate::lock::{Facts, LockWatch, SleepWatch};
use crate::locked_bar::{self, Opening, Padlock};
use crate::measure::Frames;
use crate::media::MediaWatch;
use crate::overlay_state::{OverlayState, OverlayWatcher};
use crate::row_request;
use crate::saver_choice::{self, Choice};
use crate::saver_page::{SaverButton, SaverPage};
use crate::stock_slice::{
    FunctionKey, Layer, LevelButtons, Menu, SliderKind, SliderSpot, StepDirection, StockAction,
    StockBar, StockCapabilities, StockLevels,
};
use crate::theme::Theme;
use crate::touch_id_overlay::TouchIdOverlay;

const BUFFER_ID: u32 = 1;
const FIRST_FRAME_ID: u64 = 1;
const MAX_PENDING_REQUESTS: usize = 64;
const SEND_ATTEMPTS: usize = 64;
const SEND_RETRY_DELAY: Duration = Duration::from_millis(2);
const RECEIVE_RETRY_DELAY: Duration = Duration::from_millis(5);
/// With nothing moving or touched, how long to wait for the hardware service before looking at
/// everything else (the desktop, Touch ID, the meters). Touches and Fn end the wait at once.
const IDLE_WAIT: Duration = Duration::from_millis(50);
/// The panel's driver loses frames, sometimes for seconds on end (`appletbdrm: Failed to send
/// message`): with memory in small pieces, it can't get one that USB can send a whole frame
/// from. The service doesn't say so, but a lost frame comes back sooner than USB 2 could have
/// carried it, at no more than this many bytes a second. It's then sent again every
/// [`LOST_RETRY_SOON`], and after [`LOST_IN_A_ROW`], every [`LOST_RETRY`].
const USB_BYTES_PER_SECOND: u64 = 53_248_000;
const LOST_IN_A_ROW: u32 = 100;
const LOST_RETRY_SOON: Duration = Duration::from_millis(8);
const LOST_RETRY: Duration = Duration::from_millis(250);
/// A loss that took longer to hear of goes unnoticed, and on a bar that then stays still, such
/// as one just back from dark, the old picture would stay. So the last frame is sent again
/// anyway, this long after the one before.
const REPEATS: [Duration; 4] = [
    Duration::from_millis(300),
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(10),
];
const INITIAL_RECONNECT_DELAY: Duration = Duration::from_millis(50);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(2);
const VOLUME_STEP_PERCENT: u8 = 6;
/// The keyboard backlight's level when its icon turns it on with no earlier level to restore.
const KEYBOARD_ON_DEFAULT: u8 = 50;
/// Brightness and keyboard backlight levels are re-read this often (the keyboard's keys
/// change them too). Levels read or reported this soon after a slider set one are ignored
/// (the set lands late, and the reports lag a drag).
const LIGHT_POLL_INTERVAL: Duration = Duration::from_millis(500);
const LIGHT_SETTLE: Duration = Duration::from_secs(1);
/// The bar can hear this much late that the screen is off. The keyboard light set by its slider
/// in that time came after the desktop turned it off, so it's turned off again.
const DARK_NEWS: Duration = Duration::from_secs(3);
/// How often a touch tells the desktop that the computer is in use (see `activity`).
const ACTIVITY_INTERVAL: Duration = Duration::from_secs(1);
/// A touch that hasn't moved in this long is something lying on the bar.
const TOUCH_STILL: Duration = Duration::from_secs(30);
const HOLD_REPEAT_DELAY: Duration = Duration::from_millis(350);
const HOLD_REPEAT_INTERVAL: Duration = Duration::from_millis(90);
const OVERLAY_FADE_DURATION: Duration = Duration::from_millis(150);
const ENROLLMENT_PROGRESS_DURATION: Duration = Duration::from_millis(220);
/// Double-tap Fn opens the extras layer, which stays until Fn is pressed again: the first
/// Fn press must be a short untouched tap, and the second press must start within the gap
/// after it.
const FN_TAP_MAX: Duration = Duration::from_millis(300);
const FN_DOUBLE_TAP_GAP: Duration = Duration::from_millis(300);
/// Holding the second press of a double-tap this long shows the menu of rows:
/// longer than any tap, so a plain double-tap never flashes it.
const FN_MENU_HOLD: Duration = Duration::from_millis(350);
/// A button of yours held this long runs its `hold_command`.
const BUTTON_HOLD: Duration = Duration::from_millis(500);
/// A second tap within this of the first runs its `double_tap_command`.
const BUTTON_DOUBLE_TAP_GAP: Duration = Duration::from_millis(300);
/// Fn held by itself this long keeps its row once it's let go (`fn_hold = "stay"`): what someone
/// who counts to one gets to, at the least.
const FN_STAY_HOLD: Duration = Duration::from_millis(800);
/// How to add rows, which the menu links to while there are none.
/// Where the About page's wordmark leads.
const HOME_PAGE: &str = "https://www.mccubbin.info/fnstrip/";
const ADD_ROWS_PAGE: &str = "https://www.mccubbin.info/fnstrip/#add-rows";
/// The About page ignores touches for this long after it opens by itself (the config changed), as a
/// finger may just be on its way to something else.
const ABOUT_PAUSE: Duration = Duration::from_millis(700);
/// When a tap opened a page, or ended a screensaver, it's over or nearly so, and only a bounce is
/// to be ignored.
const PAGE_PAUSE: Duration = Duration::from_millis(150);
/// Live extras faces (camera picture, mic spectrum) redraw at most this often (~25 fps:
/// enough to show they're working).
const LIVE_FACE_INTERVAL: Duration = Duration::from_millis(40);
/// Stock frames are submitted at most this often (~40 fps); touches in between land in the
/// next frame, so dragging a slider doesn't queue a frame per input report.
const STOCK_FRAME_INTERVAL: Duration = Duration::from_millis(25);
const SAVER_TRIAL_INTERVAL: Duration = Duration::from_millis(300);
/// The bar's screensaver can run for hours: smooth enough, for about half the work.
const SAVER_FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// While the startup animation plays, poll the hardware socket more often so a released
/// buffer is reused quickly (the socket is non-blocking and std has no poll).
const INTRO_POLL_DELAY: Duration = Duration::from_millis(1);
/// How often to look for `fnstrip --restart`'s request.
const RESTART_TRIGGER_POLL: Duration = Duration::from_millis(500);
/// The startup animation draws full frames into up to two buffers, uncapped: about 95 fps
/// for full frames, against about 70 with one.
const INTRO_BUFFERS: u32 = 2;

/// Static, redaction-safe failure from one hardware-service connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BuiltinRendererError {
    ConnectionUnavailable,
    Transport,
    Protocol,
    Negotiation,
    Frame,
    Gesture,
    ServiceRejected,
}

impl fmt::Display for BuiltinRendererError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ConnectionUnavailable => "Touch Bar hardware service is unavailable",
            Self::Transport => "Touch Bar hardware connection was lost",
            Self::Protocol => "Touch Bar hardware protocol failed",
            Self::Negotiation => "Touch Bar display negotiation failed",
            Self::Frame => "Touch Bar frame setup failed",
            Self::Gesture => "Touch Bar input sequence failed",
            Self::ServiceRejected => "Touch Bar hardware request was rejected",
        })
    }
}

impl std::error::Error for BuiltinRendererError {}

/// The config's settings each new session takes on.
#[derive(Clone, Copy)]
#[allow(clippy::struct_excessive_bools, reason = "independent on/off settings")]
struct Settings {
    function_row_first: bool,
    level_buttons: LevelButtons,
    theme: Theme,
    fahrenheit: bool,
}

/// A touch on the About or the Screensaver page: the button it started on, if any.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PageTouch<Button> {
    started_on: Option<Button>,
}

/// How a session ended without an error.
enum SessionEnd {
    /// Restart fnstrip (the About page, or `fnstrip --restart`).
    Restart,
}

/// One row of extras buttons: its worker, and its buttons' live faces (each row keeps its
/// own, so its meters have their history when it shows).
struct ExtrasRow {
    name: String,
    extras: Extras,
    faces: LiveFaces,
}

/// Runs the built-in renderer and reconnects forever with capped backoff.
///
/// t1bridge's launcher starts a renderer once: if it exits, t1bridge draws its own bar until
/// the service restarts. So a crash (a panic in here) restarts fnstrip in place, as the
/// About page's Restart does, unless it keeps crashing.
///
/// # Panics
///
/// Goes on with a panic from the renderer once there have been [`MAX_CRASH_RESTARTS`]
/// restarts within [`CRASH_WINDOW`], so t1bridge's own bar takes over.
pub fn run_forever(provider_path: Option<&Path>) -> ! {
    let mut provider = provider_path.and_then(DesktopProvider::start);
    let config = Config::load();
    crate::config_watch::start();
    let settings = Settings {
        function_row_first: config.function_row_first,
        level_buttons: config.level_buttons,
        theme: config.theme,
        fahrenheit: config.fahrenheit,
    };
    let rows = start_rows(&config);
    let at_login = config.all_rows().flat_map(|(_, extras)| extras);
    crate::extras::run_at_login(
        at_login
            .filter_map(|extra| extra.at_login.clone())
            .collect(),
    );
    // Once per start, not on every reconnect (such as after sleep).
    let mut intro_pending = config.startup_animation;
    let watchers = Watchers {
        lock: LockWatch::start(&config.locked_status, &config.locked_clock).map(Arc::new),
        activity: Activity::start(&config.touch_activity).map(Arc::new),
        saver: SaverWatch::start(config.screensaver_status.clone()).map(Arc::new),
        idle: config.dim_after.and_then(IdleWatch::start).map(Arc::new),
    };
    let mut media = MediaWatch::start().map(Arc::new);
    let mut delay = INITIAL_RECONNECT_DELAY;
    loop {
        let session = AssertUnwindSafe(|| {
            t1_platform::diagnostics::observe(
                t1_platform::diagnostics::Component::Renderer,
                t1_platform::diagnostics::Stage::RendererConnect,
                || {
                    run_once(
                        provider.as_ref(),
                        &rows,
                        settings,
                        &config,
                        &mut intro_pending,
                        media.as_ref(),
                        &watchers,
                    )
                },
            )
        });
        // `Ok`: a restart that was asked for; `Err`: a crash.
        let end = match catch_unwind(session) {
            Ok(Ok(SessionEnd::Restart)) => Some(Ok(())),
            Ok(Err(error)) => {
                eprintln!("t1-touchbar: {error}; reconnecting");
                None
            }
            Err(panic) => Some(Err(panic)),
        };
        match end {
            None => {}
            Some(end) => {
                // The connection is closed (it went with the session). Stop the helpers
                // this process runs, so none is left behind, then start afresh.
                drop(provider.take());
                if let Some(media) = media.take() {
                    media.stop();
                }
                wait_for_children(CHILDREN_GRACE);
                let crashes = end.map_or_else(
                    |panic| {
                        let before = std::env::var(CRASHES_VARIABLE).unwrap_or_default();
                        let Some(crashes) = crashes_with(&before, crate::custom::now()) else {
                            eprintln!(
                                "fnstrip: crashed again after {MAX_CRASH_RESTARTS} restarts; \
                                 leaving the bar to T1Bridge (please report this: \
                                 https://github.com/acmccubbin/fnstrip/issues)"
                            );
                            resume_unwind(panic)
                        };
                        eprintln!("fnstrip: crashed (the message above says where)");
                        Some(crashes)
                    },
                    |()| None,
                );
                restart(crashes.as_deref());
                // Still here: carry on as before.
                provider = provider_path.and_then(DesktopProvider::start);
                media = MediaWatch::start().map(Arc::new);
                delay = INITIAL_RECONNECT_DELAY;
                continue;
            }
        }
        thread::sleep(delay);
        delay = next_reconnect_delay(delay);
    }
}

/// The About page's status line, and its tone: see [`RendererSession::about_page`].
fn about_status(running: Option<&Config>) -> (String, Tone) {
    let replaced = std::fs::read_link("/proc/self/exe")
        .is_ok_and(|exe| exe.to_string_lossy().ends_with(" (deleted)"));
    if replaced {
        return (
            "A new fnstrip is installed: Restart to run it".to_owned(),
            Tone::Restart,
        );
    }
    let (on_disk, problems) = Config::read();
    if let Some(first) = problems.first() {
        let more = match problems.len() {
            1 => String::new(),
            count => format!(" (and {} more)", count - 1),
        };
        let file = first.path.file_stem().unwrap_or_default();
        return (
            format!("{}: {}{more}", file.to_string_lossy(), first.message),
            Tone::Warn,
        );
    }
    if running.is_some_and(|running| *running != on_disk) {
        return (
            "The config has changed: Restart to apply it".to_owned(),
            Tone::Restart,
        );
    }
    let buttons = match on_disk.all_rows().map(|(_, extras)| extras.len()).sum() {
        1 => "1 button".to_owned(),
        count => format!("{count} buttons"),
    };
    let buttons = match on_disk.rows.len() {
        0 => buttons,
        more => format!("{buttons} in {} rows", more + 1),
    };
    match crate::doctor::startup_findings().as_slice() {
        [] => (format!("config ✓ · {buttons} · setup ✓"), Tone::Good),
        [only] => (format!("config ✓ · setup: {only}"), Tone::Warn),
        [first, rest @ ..] => (
            format!("config ✓ · setup: {first} (and {} more)", rest.len()),
            Tone::Warn,
        ),
    }
}

fn xrgb_frame(
    dimensions: DisplayDimensions,
    stride: u32,
    pixels: &mut [u8],
) -> Result<Xrgb8888Frame<'_>, BuiltinRendererError> {
    Xrgb8888Frame::new(dimensions.width(), dimensions.height(), stride, pixels)
        .map_err(|_| BuiltinRendererError::Frame)
}

fn next_reconnect_delay(delay: Duration) -> Duration {
    delay.saturating_mul(2).min(MAX_RECONNECT_DELAY)
}

/// How long a restart waits for helper commands that are running to finish.
const CHILDREN_GRACE: Duration = Duration::from_secs(3);

/// Waits up to `grace` until this process has no child processes left (each helper
/// thread reaps its own when it ends). After `exec`, nothing would reap them.
fn wait_for_children(grace: Duration) {
    let deadline = std::time::Instant::now() + grace;
    loop {
        let left = child_processes();
        if left.is_empty() {
            return;
        }
        if std::time::Instant::now() >= deadline {
            eprintln!("fnstrip: restarting with child processes still running: {left:?}");
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// This process's children (from `/proc`, by parent PID), as "PID name".
fn child_processes() -> Vec<String> {
    let me = std::process::id().to_string();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .bytes()
                .all(|byte| byte.is_ascii_digit())
        })
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("stat")).ok())
        .filter_map(|stat| {
            // "PID (name) STATE PPID …"; the name may hold spaces and parentheses.
            let (head, tail) = stat.rsplit_once(')')?;
            let parent = tail.split_whitespace().nth(1)?;
            (parent == me).then(|| head.replacen(" (", " ", 1))
        })
        .collect()
}

/// A crashing renderer restarts itself at most this many times in [`CRASH_WINDOW`] seconds.
const MAX_CRASH_RESTARTS: usize = 3;
const CRASH_WINDOW: u64 = 30 * 60;
/// Hands the times of the crashes so far (Unix seconds, separated by commas) to the restarted
/// fnstrip.
const CRASHES_VARIABLE: &str = "FNSTRIP_CRASHES";

/// The crashes in `before` that still count, with one more at `now`; None if there have been
/// too many to restart again.
fn crashes_with(before: &str, now: u64) -> Option<String> {
    let mut recent: Vec<u64> = before
        .split(',')
        .filter_map(|time| time.parse().ok())
        .filter(|time| now.saturating_sub(*time) < CRASH_WINDOW)
        .collect();
    if recent.len() >= MAX_CRASH_RESTARTS {
        return None;
    }
    recent.push(now);
    let recent: Vec<String> = recent.iter().map(u64::to_string).collect();
    Some(recent.join(","))
}

/// Replaces this process with a fresh fnstrip (same PID, so t1bridge's launcher carries on):
/// it reads the config again and, if a new fnstrip was installed, runs that. It's started
/// the way t1bridge started this one (through its renderer link). Returns only if that
/// fails, and then this one carries on. `crashes`: the crashes so far, if it's for one.
fn restart(crashes: Option<&str>) {
    use std::os::unix::process::CommandExt as _;
    eprintln!("fnstrip: restarting");
    let program = std::env::args_os()
        .next()
        .filter(|program| !program.is_empty())
        .unwrap_or_else(|| "fnstrip".into());
    let mut command = std::process::Command::new(&program);
    command.args(["--render", "--restarted"]);
    if let Some(crashes) = crashes {
        command.env(CRASHES_VARIABLE, crashes);
    }
    let error = command.exec();
    eprintln!(
        "fnstrip: couldn't restart ({}: {error}); carrying on",
        Path::new(&program).display()
    );
}

/// Every row of extras buttons, and after them the menu.
fn start_rows(config: &Config) -> Vec<(String, Extras)> {
    config
        .all_rows()
        .map(|(name, extras)| (name.to_owned(), extras.to_vec()))
        .chain([(config.menu_name().to_owned(), config.menu_buttons())])
        .map(|(name, extras)| {
            let started = Extras::start(&name, extras);
            (name, started)
        })
        .collect()
}

/// The threads that know about the desktop, which outlive a connection to the hardware.
struct Watchers {
    lock: Option<Arc<LockWatch>>,
    activity: Option<Arc<Activity>>,
    saver: Option<Arc<SaverWatch>>,
    idle: Option<Arc<IdleWatch>>,
}

fn run_once(
    provider: Option<&DesktopProvider>,
    rows: &[(String, Extras)],
    settings: Settings,
    config: &Config,
    intro_pending: &mut bool,
    media: Option<&Arc<MediaWatch>>,
    watchers: &Watchers,
) -> Result<SessionEnd, BuiltinRendererError> {
    let NegotiatedConnection {
        mut connection,
        request_ids,
        ack,
        features,
    } = negotiate_default_features()?;
    let dimensions = DisplayDimensions::new(ack.width, ack.height)
        .map_err(|_| BuiltinRendererError::Negotiation)?;
    let mut session = RendererSession::new(
        dimensions,
        request_ids,
        stock_capabilities(features, ack.minor),
    )?;
    session.set_function_row_first(settings.function_row_first);
    session.set_level_buttons(settings.level_buttons);
    session.set_theme(settings.theme);
    session.running_config = Some(config.clone());
    session.set_rows(rows, settings.fahrenheit);
    session.set_menu(config);
    session.media = media.cloned();
    session.max_buffers = ack.max_buffers;
    session.lock.clone_from(&watchers.lock);
    session.activity.clone_from(&watchers.activity);
    session.dark_with_screen = config.dark_with_screen;
    session.dimming = Dimming::new(
        config.bar_brightness,
        config.dim_brightness,
        config.dim_after,
    );
    session.idle_watch.clone_from(&watchers.idle);
    session.saver_watch.clone_from(&watchers.saver);
    session.saver_saved = saver_choice::path();
    session.saver_choice = session
        .saver_saved
        .as_ref()
        .and_then(|path| Choice::made_on_the_bar(config, path))
        .unwrap_or_else(|| Choice::of(config));
    session.follow_saver_choice();
    // Before anything shows: this may be a restart, or a reconnect after sleep, while locked.
    session.check_lock();
    session.register(&connection)?;
    if std::mem::take(intro_pending) && !session.locked {
        session.intro = Some(Intro::new(dimensions.width(), dimensions.height()));
    }
    let overlay_watcher = OverlayWatcher::start();
    let clock = Instant::now();

    let mut trigger_polled = Duration::ZERO;
    let mut row_polled = Duration::ZERO;
    let mut sleep = SleepWatch::new();
    loop {
        crate::record::poll();
        // It may have locked on its way to sleep, after it was last asked.
        if sleep.slept() {
            session.check_lock();
        }
        session.advance(clock.elapsed(), &connection, provider)?;
        if clock.elapsed().saturating_sub(trigger_polled) >= RESTART_TRIGGER_POLL {
            trigger_polled = clock.elapsed();
            session.restart_requested |= crate::instance::take_restart_request();
        }
        if session.restart_requested {
            return Ok(SessionEnd::Restart);
        }
        if clock.elapsed().saturating_sub(row_polled) >= row_request::POLL {
            row_polled = clock.elapsed();
            if let Some(request) = row_request::take() {
                row_request::answer(&request, &session.show_row(request.row.as_deref()));
            }
        }
        if let Some(state) = provider.and_then(DesktopProvider::take_latest) {
            session.set_desktop_state(state);
            session.submit_if_ready(&connection)?;
        }
        if let Some(observation) = overlay_watcher.take_latest() {
            let overlay = observation.overlay();
            session.set_overlay(
                overlay.map(|overlay| overlay.state),
                overlay.and_then(|overlay| overlay.enrollment_progress),
            );
            session.submit_if_ready(&connection)?;
        }
        session.sync_extras_visibility();
        session.submit_if_ready(&connection)?;
        if let Some(envelope) = connection.try_receive_service(Some(dimensions))? {
            session.handle_with_provider(envelope, &connection, provider)?;
        } else if session.intro.is_some() {
            thread::sleep(INTRO_POLL_DELAY);
        } else if session.is_idle() {
            if let Some(envelope) = connection.wait_for_service(Some(dimensions), IDLE_WAIT)? {
                // The wait may have been long: holds are timed from now.
                session.now = clock.elapsed();
                session.handle_with_provider(envelope, &connection, provider)?;
            }
        } else {
            thread::sleep(RECEIVE_RETRY_DELAY);
        }
    }
}

struct HardwareConnection {
    /// A seqpacket socket: std has no type for those, but a stream's does what's needed here.
    descriptor: UnixStream,
    /// Set up to wait (see [`HardwareConnection::wait_for_service`]) for at most this long.
    wait: Option<Duration>,
    receive_buffer: Vec<u8>,
}

impl HardwareConnection {
    fn new(descriptor: OwnedFd) -> Self {
        Self {
            descriptor: UnixStream::from(descriptor),
            wait: None,
            receive_buffer: vec![0; MAX_PACKET_LENGTH],
        }
    }

    fn client(&self) -> SeqPacketClient<'_> {
        SeqPacketClient::new(self.descriptor.as_fd())
    }

    fn send_request(
        &self,
        envelope: &Envelope<ClientMessage>,
        dimensions: Option<DisplayDimensions>,
        descriptor: Option<BorrowedFd<'_>>,
    ) -> Result<(), BuiltinRendererError> {
        let packet = wire::encode_client(envelope, dimensions)
            .map_err(|_| BuiltinRendererError::Protocol)?;
        for _ in 0..SEND_ATTEMPTS {
            match self.client().send_with_fd(&packet, descriptor) {
                Ok(()) => return Ok(()),
                Err(SeqPacketError::WouldBlock | SeqPacketError::Interrupted) => {
                    thread::sleep(SEND_RETRY_DELAY);
                }
                Err(_) => return Err(BuiltinRendererError::Transport),
            }
        }
        Err(BuiltinRendererError::Transport)
    }

    fn receive_service(
        &mut self,
        dimensions: Option<DisplayDimensions>,
    ) -> Result<Envelope<ServiceMessage>, BuiltinRendererError> {
        loop {
            let client = SeqPacketClient::new(self.descriptor.as_fd());
            match client.receive(&mut self.receive_buffer) {
                Ok(length) => {
                    return wire::decode_service(
                        &self.receive_buffer[..length],
                        AncillaryMetadata::default(),
                        dimensions,
                    )
                    .map_err(|_| BuiltinRendererError::Protocol);
                }
                Err(SeqPacketError::WouldBlock | SeqPacketError::Interrupted) => {
                    thread::sleep(RECEIVE_RETRY_DELAY);
                }
                Err(_) => return Err(BuiltinRendererError::Transport),
            }
        }
    }

    fn try_receive_service(
        &mut self,
        dimensions: Option<DisplayDimensions>,
    ) -> Result<Option<Envelope<ServiceMessage>>, BuiltinRendererError> {
        let client = SeqPacketClient::new(self.descriptor.as_fd());
        match client.receive(&mut self.receive_buffer) {
            Ok(length) => wire::decode_service(
                &self.receive_buffer[..length],
                AncillaryMetadata::default(),
                dimensions,
            )
            .map(Some)
            .map_err(|_| BuiltinRendererError::Protocol),
            Err(SeqPacketError::WouldBlock | SeqPacketError::Interrupted) => Ok(None),
            Err(_) => Err(BuiltinRendererError::Transport),
        }
    }

    /// The next message, sleeping until it comes or `timeout` passes. `SeqPacketClient` (as of
    /// t1bridge 0.1.12) can't wait, so this reads the socket itself: one read is one packet.
    /// Its own sends and receives never wait, whatever the socket's mode.
    fn wait_for_service(
        &mut self,
        dimensions: Option<DisplayDimensions>,
        timeout: Duration,
    ) -> Result<Option<Envelope<ServiceMessage>>, BuiltinRendererError> {
        if self.wait != Some(timeout) {
            self.descriptor
                .set_nonblocking(false)
                .and_then(|()| self.descriptor.set_read_timeout(Some(timeout)))
                .map_err(|_| BuiltinRendererError::Transport)?;
            self.wait = Some(timeout);
        }
        match (&self.descriptor).read(&mut self.receive_buffer) {
            // Closed: the service never sends an empty packet.
            Ok(0) => Err(BuiltinRendererError::Transport),
            Ok(length) => wire::decode_service(
                &self.receive_buffer[..length],
                AncillaryMetadata::default(),
                dimensions,
            )
            .map(Some)
            .map_err(|_| BuiltinRendererError::Protocol),
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(_) => Err(BuiltinRendererError::Transport),
        }
    }
}

struct NegotiatedConnection {
    connection: HardwareConnection,
    request_ids: RequestIds,
    ack: HelloAck,
    features: FeatureBits,
}

enum HelloOutcome {
    Accepted(NegotiatedConnection),
    Unsupported,
}

fn negotiate_default_features() -> Result<NegotiatedConnection, BuiltinRendererError> {
    negotiate_default_features_with(|features| {
        Ok(match connect_and_hello(features)? {
            HelloOutcome::Accepted(connection) => Some(connection),
            HelloOutcome::Unsupported => None,
        })
    })?
    .ok_or(BuiltinRendererError::Negotiation)
}

fn negotiate_default_features_with<Connection, Error>(
    mut connect: impl FnMut(FeatureBits) -> Result<Option<Connection>, Error>,
) -> Result<Option<Connection>, Error> {
    let base = FeatureBits::INITIAL_SERVICE | FeatureBits::TOUCH_ID_CANCELLATION;
    let optional = FeatureBits::DISPLAY_BRIGHTNESS | FeatureBits::KEYBOARD_BACKLIGHT;
    if let Some(connection) = connect(base | optional)? {
        return Ok(Some(connection));
    }

    let mut supported = base;
    for feature in [
        FeatureBits::DISPLAY_BRIGHTNESS,
        FeatureBits::KEYBOARD_BACKLIGHT,
    ] {
        if connect(base | feature)?.is_some() {
            supported = supported | feature;
        }
    }
    connect(supported)
}

fn connect_and_hello(features: FeatureBits) -> Result<HelloOutcome, BuiltinRendererError> {
    let descriptor =
        seqpacket::connect_touchbar().map_err(|_| BuiltinRendererError::ConnectionUnavailable)?;
    let mut connection = HardwareConnection::new(descriptor);
    let mut request_ids = RequestIds::new();
    let request_id = request_ids.next(&BTreeMap::new())?;
    connection.send_request(
        &Envelope {
            request_id,
            message: ClientMessage::Hello(Hello {
                minor: wire::PROTOCOL_MINOR,
                required_features: features,
            }),
        },
        None,
        None,
    )?;
    let response = connection.receive_service(None)?;
    if response.request_id != request_id {
        return Err(BuiltinRendererError::Protocol);
    }
    match response.message {
        ServiceMessage::HelloAck(ack) => Ok(HelloOutcome::Accepted(NegotiatedConnection {
            connection,
            request_ids,
            ack,
            features,
        })),
        ServiceMessage::Error(ErrorCode::UnsupportedFeature) => Ok(HelloOutcome::Unsupported),
        ServiceMessage::Error(_) => Err(BuiltinRendererError::ServiceRejected),
        _ => Err(BuiltinRendererError::Protocol),
    }
}

fn stock_capabilities(features: FeatureBits, protocol_minor: u16) -> StockCapabilities {
    let mut capabilities = StockCapabilities::default();
    if protocol_minor >= 1 && features.contains(FeatureBits::DISPLAY_BRIGHTNESS) {
        capabilities = capabilities | StockCapabilities::DISPLAY_BRIGHTNESS;
    }
    if protocol_minor >= 1 && features.contains(FeatureBits::KEYBOARD_BACKLIGHT) {
        capabilities = capabilities | StockCapabilities::KEYBOARD_BACKLIGHT;
    }
    capabilities
}

fn desktop_stock_capabilities(state: DesktopState) -> StockCapabilities {
    let mut capabilities = StockCapabilities::default();
    if state.capabilities.contains(DesktopCapabilities::AUDIO) {
        capabilities = capabilities | StockCapabilities::AUDIO;
    }
    if state.capabilities.contains(DesktopCapabilities::MEDIA) {
        capabilities = capabilities | StockCapabilities::MEDIA;
    }
    capabilities
}

/// The keyboard icon's tap: from `current`, the level to set and the level to restore next.
/// On (above 0): off, remembering the level. Off: back to the remembered level, or a default.
fn keyboard_toggle(current: u8, restore: Option<u8>) -> (u8, Option<u8>) {
    if current > 0 {
        (0, Some(current))
    } else {
        (restore.unwrap_or(KEYBOARD_ON_DEFAULT), restore)
    }
}

/// What runs only while the computer is unlocked: everything but Esc, the F-keys (which a
/// keyboard has too) and the levels.
const fn blocked_while_locked(action: StockAction) -> bool {
    match action {
        StockAction::Extra(_)
        | StockAction::Back
        | StockAction::About
        | StockAction::AddRows
        | StockAction::MediaPrevious
        | StockAction::MediaPlayPause
        | StockAction::MediaNext => true,
        StockAction::Escape
        | StockAction::Function(_)
        | StockAction::StepDisplayBrightness(_)
        | StockAction::StepKeyboardBacklight(_)
        | StockAction::ToggleMute
        | StockAction::ToggleKeyboardBacklight
        | StockAction::StepVolume(_)
        | StockAction::SetLevel(..) => false,
    }
}

fn dispatch_desktop(provider: Option<&DesktopProvider>, action: DesktopAction) {
    if let Some(provider) = provider {
        let _ = provider.dispatch(action);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PendingRequest {
    Register,
    RegisterSpare { buffer_id: u32 },
    Submit { frame_id: u64 },
    TapKeys,
    CancelTouchId,
    HardwareAction(Option<DesktopAction>),
}

/// What a name in `opens` or `fnstrip --row` shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Target {
    /// A row of buttons, by its place.
    Row(usize),
    Controls,
    Function,
}

/// A row and a button of it.
type RowButton = (usize, usize);

/// What `hold_command` and `double_tap_command` need to know, in session time.
#[derive(Clone, Copy, Debug, Default)]
struct Presses {
    /// The button under a finger, and since when.
    down: Option<(RowButton, Duration)>,
    /// A tapped button that may get a second tap, and until when.
    waiting: Option<(RowButton, Duration)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct InFlightFrame {
    frame_id: u64,
    acknowledged: bool,
}

/// An extra frame buffer, registered the first time the startup
/// animation asks for more than one and only ever used by it, so the stock bar keeps
/// upstream's single-buffer flow.
struct SpareBuffer {
    id: u32,
    frame: RendererFrame,
    registered: bool,
    in_flight: Option<InFlightFrame>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BufferSlot {
    Primary,
    Spare(usize),
}

#[allow(clippy::struct_excessive_bools)] // independent flags, not a state machine
struct RendererSession {
    dimensions: DisplayDimensions,
    stride: u32,
    byte_length: u64,
    stock: StockBar,
    hardware_capabilities: StockCapabilities,
    desktop_state: DesktopState,
    pending_desktop_state: Option<DesktopState>,
    display_off: bool,
    levels: StockLevels,
    touch_id: TouchIdOverlay,
    overlay_state: Option<OverlayState>,
    /// Its ✕ was tapped on a locked bar: no prompt shows until the next lock, or until the
    /// screen has been off.
    prompt_hidden: bool,
    overlay_visual_state: Option<OverlayState>,
    overlay_opacity: u8,
    overlay_start_opacity: u8,
    overlay_target_opacity: u8,
    overlay_last_update: Duration,
    enrollment_progress: Option<u8>,
    enrollment_progress_start: u16,
    enrollment_progress_visual: u16,
    enrollment_progress_target: u16,
    enrollment_progress_last_update: Duration,
    now: Duration,
    input: InputInterpreter,
    frame: RendererFrame,
    registered: bool,
    dirty: bool,
    in_flight: Option<InFlightFrame>,
    next_frame_id: u64,
    request_ids: RequestIds,
    pending: BTreeMap<u32, PendingRequest>,
    /// The rows of extras buttons, in the order Fn shows them, and the current one.
    rows: Vec<ExtrasRow>,
    row: usize,
    extras_visible: bool,
    /// The speakers' spectrum, on the controls row.
    speakers: LiveFaces,
    live_faces_drawn: Duration,
    /// Watches whether media plays, for the play/pause button (none in tests).
    media: Option<Arc<MediaWatch>>,
    /// Started on the first change from their sliders.
    display_light: Option<brightness::Setter>,
    keyboard_light: Option<brightness::Setter>,
    /// The keyboard backlight's last level above 0, for its icon to turn it back on to.
    keyboard_restore: Option<u8>,
    lights_polled: Option<Duration>,
    lights_set_at: Option<Duration>,
    /// The keyboard light's level as its slider last set it, and when.
    keyboard_set: Option<(Duration, u8)>,
    /// The level the keyboard light gets back once the screen is on.
    keyboard_dark: Option<u8>,
    /// The current press of Fn, watched for keys.
    fn_watch: Option<InputWatch>,
    presses: Presses,
    activity: Option<Arc<Activity>>,
    /// The bar's screensaver, whether it's on, and what says when it's time.
    saver: BarSaver,
    saver_choice: Choice,
    /// Where a choice made on the bar is kept (nowhere in tests).
    saver_saved: Option<PathBuf>,
    /// It plays because it was tapped on the Screensaver page.
    saver_played: bool,
    /// That page while it shows, the touch on it, and whether it goes back to the About page.
    saver_page: Option<SaverPage>,
    saver_touch: Option<PageTouch<SaverButton>>,
    saver_from_about: bool,
    saver_watch: Option<Arc<SaverWatch>>,
    /// The effects being tried, and when that was last looked at.
    saver_trial: (Option<String>, Duration),
    /// Counts for `fnstrip --measure`, while that runs.
    measured: Option<Frames>,
    /// Since when it's been due.
    saver_since: Option<Duration>,
    /// A touch or Fn ended the bar's; the next one comes with the desktop's next.
    saver_dismissed: bool,
    dimming: Dimming,
    idle_watch: Option<Arc<IdleWatch>>,
    /// The `dark_with_screen` setting.
    dark_with_screen: bool,
    /// Reads a light's level.
    light: fn(Light) -> Option<u8>,
    /// Asks the kernel whether the screen is off, for desktops that don't say.
    screen: fn() -> Option<bool>,
    screen_polled: Option<Duration>,
    /// Whether the screen is off: the kernel's answer, and the desktop provider's.
    kernel_off: Option<bool>,
    provider_off: Option<bool>,
    /// The touches on the bar now, whatever they do, and when they last changed.
    touches: Vec<InputContact>,
    touches_changed: Duration,
    /// When the desktop was last told of a touch.
    activity_told: Option<Duration>,
    volume_set_at: Option<Duration>,
    /// When the last stock frame was submitted (see [`STOCK_FRAME_INTERVAL`]).
    stock_submitted: Option<Duration>,
    /// How many of [`REPEATS`] the frame that shows has had.
    repeated: usize,
    /// The next frame goes out even if it's the same.
    repeating: bool,
    /// When the stock frame in flight was sent, by the real clock.
    sent: Option<Instant>,
    /// How many frames were lost since one last got through.
    lost: u32,
    /// From `HelloAck`: how many buffers the service lets us register.
    max_buffers: u32,
    spares: Vec<SpareBuffer>,
    /// The startup animation, while it plays.
    intro: Option<Intro>,
    /// The stock frame the animation last drew over, for the frames it draws into a spare
    /// buffer (the primary one, where the stock bar renders, may be in flight then).
    intro_base: Vec<u8>,
    /// The clock reading of the animation's last frame (a repeat would be the same frame).
    intro_drawn: Option<Duration>,
    /// What the panel shows after our last stock frame, to send only what changed.
    /// `None` after the startup animation drew, or before the first frame: send it whole.
    shown: Option<Vec<u8>>,
    /// The About page, while it shows.
    about: Option<AboutPage>,
    /// The touch on the About page, while it lasts.
    about_touch: Option<PageTouch<AboutButton>>,
    /// The About page ignores touches until then: see [`ABOUT_PAUSE`].
    about_ready_at: Duration,
    /// The config this process started with, to tell whether the file has changed.
    running_config: Option<Config>,
    /// Restart fnstrip once this session winds down.
    restart_requested: bool,
    /// Says whether the computer is locked (none in most tests, or if turned off).
    lock: Option<Arc<LockWatch>>,
    /// The computer is locked, so the locked bar shows and nothing else can be used.
    locked: bool,
    lock_facts: Facts,
    /// When a tap on something blocked last shook the padlock.
    shaken_at: Option<Duration>,
    /// The padlock springs open, and the row comes back.
    opening: Option<OpeningBar>,
}

/// The bar unlocking: from when the padlock is seen to open, once a Touch ID prompt over it has
/// faded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OpeningBar {
    Waiting,
    Since(Duration),
}

impl RendererSession {
    #[allow(clippy::too_many_lines, reason = "one line per field")]
    fn new(
        dimensions: DisplayDimensions,
        request_ids: RequestIds,
        capabilities: StockCapabilities,
    ) -> Result<Self, BuiltinRendererError> {
        let stride = dimensions
            .width()
            .checked_mul(4)
            .ok_or(BuiltinRendererError::Negotiation)?;
        let byte_length = u64::from(stride)
            .checked_mul(u64::from(dimensions.height()))
            .ok_or(BuiltinRendererError::Negotiation)?;
        let frame = RendererFrame::new(byte_length).map_err(|_| BuiltinRendererError::Frame)?;
        let touch_id = TouchIdOverlay::new(dimensions.width(), dimensions.height());
        let stock = StockBar::new(dimensions.width(), dimensions.height(), capabilities)
            .map_err(|_| BuiltinRendererError::Negotiation)?;
        let input = InputInterpreter::new(dimensions, stock)?;
        let saver_choice = Choice::of(&Config::default());
        Ok(Self {
            dimensions,
            stride,
            byte_length,
            stock,
            hardware_capabilities: capabilities,
            desktop_state: DesktopState::default(),
            pending_desktop_state: None,
            display_off: false,
            levels: StockLevels::default(),
            touch_id,
            overlay_state: None,
            prompt_hidden: false,
            overlay_visual_state: None,
            overlay_opacity: 0,
            overlay_start_opacity: 0,
            overlay_target_opacity: 0,
            overlay_last_update: Duration::ZERO,
            enrollment_progress: None,
            enrollment_progress_start: 0,
            enrollment_progress_visual: 0,
            enrollment_progress_target: 0,
            enrollment_progress_last_update: Duration::ZERO,
            now: Duration::ZERO,
            input,
            frame,
            registered: false,
            dirty: true,
            in_flight: None,
            next_frame_id: FIRST_FRAME_ID,
            request_ids,
            pending: BTreeMap::new(),
            rows: Vec::new(),
            row: 0,
            extras_visible: false,
            speakers: LiveFaces::default(),
            media: None,
            live_faces_drawn: Duration::ZERO,
            display_light: None,
            keyboard_light: None,
            keyboard_restore: None,
            lights_polled: None,
            light: brightness::read,
            lights_set_at: None,
            keyboard_set: None,
            keyboard_dark: None,
            fn_watch: None,
            activity: None,
            saver: BarSaver::new(saver_choice.look.clone(), dimensions.width()),
            saver_choice,
            saver_saved: None,
            saver_played: false,
            saver_page: None,
            saver_touch: None,
            saver_from_about: false,
            saver_watch: None,
            saver_trial: (None, Duration::ZERO),
            measured: None,
            saver_since: None,
            saver_dismissed: false,
            dimming: Dimming::new(100, 40, None),
            idle_watch: None,
            dark_with_screen: true,
            // Tests don't depend on the screen of the computer they run on.
            screen: if cfg!(test) {
                || None
            } else {
                crate::screen::off
            },
            screen_polled: None,
            kernel_off: None,
            provider_off: None,
            touches: Vec::new(),
            touches_changed: Duration::ZERO,
            activity_told: None,
            presses: Presses::default(),
            volume_set_at: None,
            stock_submitted: None,
            repeated: REPEATS.len(),
            repeating: false,
            sent: None,
            lost: 0,
            max_buffers: 1,
            spares: Vec::new(),
            intro: None,
            intro_base: Vec::new(),
            intro_drawn: None,
            shown: None,
            about: None,
            about_touch: None,
            about_ready_at: Duration::ZERO,
            running_config: None,
            restart_requested: false,
            lock: None,
            locked: false,
            lock_facts: Facts::default(),
            shaken_at: None,
            opening: None,
        })
    }

    fn register(&mut self, connection: &HardwareConnection) -> Result<(), BuiltinRendererError> {
        let request_id = self.allocate_request(PendingRequest::Register)?;
        let message = Envelope {
            request_id,
            message: ClientMessage::RegisterBuffer(RegisterBuffer {
                buffer_id: BUFFER_ID,
                stride: self.stride,
                byte_length: self.byte_length,
            }),
        };
        if let Err(error) = connection.send_request(
            &message,
            Some(self.dimensions),
            Some(self.frame.descriptor()),
        ) {
            self.pending.remove(&request_id);
            return Err(error);
        }
        Ok(())
    }

    #[cfg(test)]
    fn handle(
        &mut self,
        envelope: Envelope<ServiceMessage>,
        connection: &HardwareConnection,
    ) -> Result<(), BuiltinRendererError> {
        self.handle_with_provider(envelope, connection, None)
    }

    fn handle_with_provider(
        &mut self,
        envelope: Envelope<ServiceMessage>,
        connection: &HardwareConnection,
        provider: Option<&DesktopProvider>,
    ) -> Result<(), BuiltinRendererError> {
        match envelope.message {
            ServiceMessage::Ack => self.handle_ack(envelope.request_id, connection, provider),
            ServiceMessage::Error(code) => self.handle_error(envelope.request_id, code, connection),
            ServiceMessage::FrameReleased(release) => {
                if envelope.request_id != 0 {
                    return Err(BuiltinRendererError::Protocol);
                }
                let slot = if release.buffer_id == BUFFER_ID {
                    &mut self.in_flight
                } else {
                    &mut self
                        .spares
                        .iter_mut()
                        .find(|spare| spare.id == release.buffer_id)
                        .ok_or(BuiltinRendererError::Protocol)?
                        .in_flight
                };
                let Some(in_flight) = *slot else {
                    return Err(BuiltinRendererError::Protocol);
                };
                if !in_flight.acknowledged || release.frame_id != in_flight.frame_id {
                    return Err(BuiltinRendererError::Protocol);
                }
                *slot = None;
                if crate::record::active() {
                    crate::record::event(&format!("release {}", release.frame_id));
                }
                if release.buffer_id == BUFFER_ID
                    && let Some(sent) = self.sent.take()
                {
                    self.frame_came_back(sent.elapsed());
                }
                self.submit_if_ready(connection)
            }
            ServiceMessage::InputFrame(frame) => {
                if envelope.request_id != 0 {
                    return Err(BuiltinRendererError::Protocol);
                }
                let outcome = self.observe_input(frame)?;
                self.dirty |= outcome.redraw;
                if outcome.blocked {
                    self.shake();
                }
                for action in outcome.actions {
                    self.dispatch(action, connection, provider)?;
                }
                if outcome.cancel_touch_id {
                    self.send_cancel_touch_id(connection)?;
                }
                self.apply_pending_desktop_state();
                self.submit_if_ready(connection)
            }
            ServiceMessage::HelloAck(_) => Err(BuiltinRendererError::Protocol),
        }
    }

    fn handle_ack(
        &mut self,
        request_id: u32,
        connection: &HardwareConnection,
        provider: Option<&DesktopProvider>,
    ) -> Result<(), BuiltinRendererError> {
        let pending = self
            .pending
            .remove(&request_id)
            .ok_or(BuiltinRendererError::Protocol)?;
        match pending {
            PendingRequest::Register if !self.registered => {
                self.registered = true;
                self.submit_if_ready(connection)
            }
            PendingRequest::RegisterSpare { buffer_id } => {
                if let Some(spare) = self.spares.iter_mut().find(|spare| spare.id == buffer_id) {
                    spare.registered = true;
                }
                self.submit_if_ready(connection)
            }
            PendingRequest::Submit { frame_id } => {
                let Some(in_flight) = self
                    .in_flight
                    .iter_mut()
                    .chain(
                        self.spares
                            .iter_mut()
                            .filter_map(|spare| spare.in_flight.as_mut()),
                    )
                    .find(|in_flight| in_flight.frame_id == frame_id)
                else {
                    return Err(BuiltinRendererError::Protocol);
                };
                if in_flight.acknowledged {
                    return Err(BuiltinRendererError::Protocol);
                }
                in_flight.acknowledged = true;
                Ok(())
            }
            PendingRequest::HardwareAction(feedback) => {
                if let Some(feedback) = feedback {
                    dispatch_desktop(provider, feedback);
                }
                Ok(())
            }
            PendingRequest::CancelTouchId => {
                emit(Record::new(
                    Component::Renderer,
                    Stage::TouchIdCancel,
                    Outcome::Ok,
                    None,
                ));
                Ok(())
            }
            PendingRequest::TapKeys => Ok(()),
            PendingRequest::Register => Err(BuiltinRendererError::Protocol),
        }
    }

    fn handle_error(
        &mut self,
        request_id: u32,
        _code: ErrorCode,
        _connection: &HardwareConnection,
    ) -> Result<(), BuiltinRendererError> {
        let pending = self
            .pending
            .remove(&request_id)
            .ok_or(BuiltinRendererError::Protocol)?;
        if matches!(pending, PendingRequest::CancelTouchId) {
            emit(Record::new(
                Component::Renderer,
                Stage::TouchIdCancel,
                Outcome::Error,
                None,
            ));
        }
        match pending {
            PendingRequest::TapKeys
            | PendingRequest::CancelTouchId
            | PendingRequest::HardwareAction(_) => {
                eprintln!("t1-touchbar: typed action was rejected");
                Ok(())
            }
            PendingRequest::RegisterSpare { .. } => {
                eprintln!("fnstrip: the service rejected a spare frame buffer");
                Ok(())
            }
            PendingRequest::Register | PendingRequest::Submit { .. } => {
                Err(BuiltinRendererError::ServiceRejected)
            }
        }
    }

    /// Feeds one hardware input frame through the interpreter.
    ///
    /// While the desktop display is off the panel is dark, so contacts are
    /// dropped before interpretation: nothing is pressed, repeated, tapped, or
    /// used to cancel Touch ID. Fn state is still tracked so the row is right
    /// when the display returns. Suppressed touches must end before a fresh
    /// gesture can begin on the restored display.
    fn observe_input(
        &mut self,
        mut frame: WireInputFrame,
    ) -> Result<InputOutcome, BuiltinRendererError> {
        if crate::record::active() {
            let contacts: Vec<String> = frame
                .contacts
                .iter()
                .filter(|contact| contact.tip)
                .map(|contact| format!("{},{}", contact.x, contact.y))
                .collect();
            crate::record::event(&format!(
                "input fn={} touches=[{}]",
                frame.fn_pressed,
                contacts.join(" ")
            ));
        }
        self.note_touches(&frame.contacts);
        if frame.fn_pressed || !self.touches.is_empty() {
            self.dimming.used(self.now);
        }
        // A press of Fn that ends one of these does nothing else.
        let fn_used = frame.fn_pressed
            && !self.input.fn_pressed
            && (self.saver_shows()
                || self.intro.is_some()
                || self.opening.is_some()
                || self.about.is_some()
                || self.saver_page.is_some());
        // Either one brings the bar back, whatever the desktop's screensaver does, and presses
        // nothing. Played by hand, it goes back to the page it was tapped on.
        let mut back_to_page = false;
        if self.saver_shows() {
            let touched = frame.contacts.iter().any(|contact| contact.tip);
            if touched || frame.fn_pressed != self.input.fn_pressed {
                self.saver_dismissed = true;
                self.dirty = true;
                self.input.wait_for_touch_release |= touched;
                back_to_page = std::mem::take(&mut self.saver_played);
                if !touched {
                    // Fn isn't a key to the desktop, and touches have been told.
                    self.tell_activity();
                }
            }
        }
        // A touch or an Fn press skips the startup animation; the touch doesn't press
        // whatever is under it.
        if self.intro.is_some()
            && (frame.fn_pressed != self.input.fn_pressed
                || frame.contacts.iter().any(|contact| contact.tip))
        {
            self.stop_intro(if frame.fn_pressed == self.input.fn_pressed {
                "skipped (touch)"
            } else {
                "skipped (Fn)"
            });
            self.input.wait_for_touch_release |= frame.contacts.iter().any(|contact| contact.tip);
        }
        // So with the padlock opening: the row under the finger isn't there yet.
        if self.opening.is_some()
            && (frame.fn_pressed != self.input.fn_pressed
                || frame.contacts.iter().any(|contact| contact.tip))
        {
            self.opening = None;
            self.dirty = true;
            self.input.wait_for_touch_release |= frame.contacts.iter().any(|contact| contact.tip);
        }
        if back_to_page {
            self.open_saver_page(self.saver_from_about);
        }
        if self.about.is_some() || self.saver_page.is_some() {
            if frame.fn_pressed && !self.input.fn_pressed && !back_to_page {
                self.close_about();
            } else {
                let touch = frame
                    .contacts
                    .iter()
                    .find(|contact| contact.tip)
                    .map(|contact| f64::from(contact.x));
                self.about_touched(touch);
            }
            // Nothing reaches the bar underneath.
            frame.contacts.clear();
        } else if self.display_off || self.input.wait_for_touch_release {
            self.input.wait_for_touch_release = frame.contacts.iter().any(|contact| contact.tip);
            frame.contacts.clear();
        }
        let was_pressed = self.input.fn_pressed;
        if was_pressed && !frame.fn_pressed {
            self.note_other_input(Duration::from_nanos(frame.monotonic_ns));
        }
        let mut outcome = self.input.ingest_at(&frame, self.overlay_state, self.now)?;
        if outcome.cancel_touch_id && self.locked {
            outcome.cancel_touch_id = false;
            self.hide_prompt();
        }
        self.input.fn_taps.used |= fn_used;
        if frame.fn_pressed && !was_pressed && !self.locked {
            self.fn_watch = InputWatch::start();
        }
        self.sync_row();
        self.follow_press();
        Ok(outcome)
    }

    /// Fn is released, at the hardware's time `at`. Used with a key, such as for Page Down, it's
    /// as if used with the bar: neither a tap nor held by itself.
    fn note_other_input(&mut self, at: Duration) {
        let Some(watch) = self.fn_watch.take() else {
            return;
        };
        let held = at.saturating_sub(self.input.fn_taps.pressed_at);
        let other = watch.other_input(held, held <= FN_TAP_MAX);
        self.input.fn_taps.touched |= other;
        if crate::record::active() {
            crate::record::event(&format!("fn held {held:?}, other input: {other}"));
        }
    }

    /// Tells the desktop of a new touch at once, on a dark bar too: it lights the screen.
    fn note_touches(&mut self, contacts: &[InputContact]) {
        let touches: Vec<InputContact> = contacts.iter().filter(|c| c.tip).copied().collect();
        if touches == self.touches {
            return;
        }
        let new = self.touches.is_empty();
        self.touches = touches;
        self.touches_changed = self.now;
        if new {
            self.tell_activity();
        }
    }

    /// Goes on telling it while the touch lasts. Once the screen is off, only a new touch
    /// counts: it may have been turned off on purpose.
    fn advance_activity(&mut self) {
        if !self.touches.is_empty()
            && !self.display_off
            && self.now.saturating_sub(self.touches_changed) < TOUCH_STILL
            && self
                .activity_told
                .is_none_or(|told| self.now.saturating_sub(told) >= ACTIVITY_INTERVAL)
        {
            self.tell_activity();
        }
    }

    /// Dims the bar when nobody's using the computer, and brings its light back.
    fn advance_dimming(&mut self) {
        if !self.touches.is_empty() || self.input.fn_pressed {
            self.dimming.used(self.now);
        }
        let idle = self.idle_watch.as_ref().is_some_and(|watch| watch.idle());
        self.dirty |= self.dimming.advance(self.now, idle);
    }

    fn tell_activity(&mut self) {
        self.activity_told = Some(self.now);
        if let Some(activity) = &self.activity {
            activity.tell();
        }
    }

    /// With the screen off, the keyboard light is off. The desktop does that, but a slider
    /// still moving under a finger may have turned it on again.
    fn darken_keyboard(&mut self) {
        if let Some((at, level)) = self.keyboard_set.take()
            && level > 0
            && self.now.saturating_sub(at) <= DARK_NEWS
            && let Some(light) = &self.keyboard_light
        {
            light.set(0);
            self.keyboard_dark = Some(level);
        }
    }

    /// The screen is on again: so is the keyboard light, at the level it was last given.
    fn relight_keyboard(&mut self) {
        if let Some(level) = self.keyboard_dark.take()
            && let Some(light) = &self.keyboard_light
        {
            light.set(level);
        }
    }

    /// Shows the menu of rows once Fn has been held long enough.
    fn advance_menu(&mut self) {
        if self.locked {
            return;
        }
        let touching = !self.input.is_idle();
        let pressed = self.input.fn_pressed;
        if self.input.fn_taps.hold(self.now, pressed, touching) {
            self.sync_row();
            self.dirty = true;
        }
    }

    /// Shows the About page, for a tap on something that opens it.
    fn open_about(&mut self) {
        if self.locked || self.display_off || self.overlay_state.is_some() {
            return;
        }
        self.close_about();
        self.stop_intro("stopped (About)");
        self.opening = None;
        self.about = Some(self.about_page());
        self.about_touch = None;
        self.about_ready_at = self.now.saturating_add(PAGE_PAUSE);
        self.dirty = true;
    }

    /// The config file changed: if it now differs from the running config (or has a
    /// mistake), the About page says so, with Restart lit; if it's back to the running one,
    /// an open About page just catches up.
    fn config_changed(&mut self) {
        let page = self.about_page();
        eprintln!("fnstrip: the config file changed: {}", page.status);
        if page.tone == Tone::Good {
            if let Some(open) = self.about.as_mut() {
                open.status = page.status;
                open.tone = page.tone;
                self.dirty = true;
            }
            return;
        }
        // Whatever the finger was doing on the bar ends here.
        self.input.cancel_touches();
        self.open_about();
        self.about_ready_at = self.now.saturating_add(ABOUT_PAUSE);
    }

    fn close_about(&mut self) {
        if self.about.take().is_some() | self.saver_page.take().is_some() {
            self.about_touch = None;
            self.saver_touch = None;
            self.dirty = true;
        }
    }

    /// The About page's facts, as of now: the version, then the first of: a newer fnstrip
    /// installed, a mistake in the config file, a changed config file, something missing
    /// from the setup; or all's well.
    fn about_page(&self) -> AboutPage {
        let (status, tone) = about_status(self.running_config.as_ref());
        AboutPage {
            version: format!("{} · for T1Bridge {}", crate::BUILD, crate::T1BRIDGE),
            status,
            tone,
            pressed: None,
        }
    }

    /// Passes a touch at `x` (None: no touch) to the About page, unless it's too soon after
    /// the page opened, or the finger was already down then.
    fn about_touched(&mut self, touch: Option<f64>) {
        let new = self.about_touch.is_none() && self.saver_touch.is_none();
        if touch.is_some() && new && self.now < self.about_ready_at {
            self.input.wait_for_touch_release = true;
        }
        if !self.input.wait_for_touch_release {
            self.about_input(touch);
        } else if touch.is_none() {
            self.input.wait_for_touch_release = false;
            let settled = self.now.saturating_add(PAGE_PAUSE);
            self.about_ready_at = self.about_ready_at.max(settled);
        }
    }

    /// A touch on the About page at `x` (None: no touch). A button acts when the finger
    /// lifts on the one it pressed.
    fn about_input(&mut self, touch: Option<f64>) {
        if self.saver_page.is_some() {
            self.saver_page_input(touch);
            return;
        }
        let stock = self.stock;
        let Some(page) = self.about.as_mut() else {
            return;
        };
        let before = page.pressed;
        match (touch, self.about_touch) {
            (Some(x), None) => {
                let under = page.button_at(stock, x);
                self.about_touch = Some(PageTouch { started_on: under });
                page.pressed = under;
            }
            (Some(x), Some(PageTouch { started_on })) => {
                page.pressed =
                    started_on.filter(|button| page.button_at(stock, x) == Some(*button));
            }
            (None, Some(_)) => {
                self.about_touch = None;
                if let Some(button) = page.pressed.take() {
                    self.dirty = true;
                    self.about_action(button);
                    return;
                }
            }
            (None, None) => {}
        }
        if self
            .about
            .as_ref()
            .is_some_and(|page| page.pressed != before)
        {
            self.dirty = true;
        }
    }

    fn about_action(&mut self, button: AboutButton) {
        // It may have locked while the page showed.
        if button != AboutButton::Done && self.check_lock() {
            return;
        }
        match button {
            AboutButton::Done => self.close_about(),
            // The page stays, for more of its tools.
            AboutButton::Website => crate::browser::open(HOME_PAGE),
            AboutButton::Restart => {
                if let Some(page) = self.about.as_mut() {
                    "Restarting…".clone_into(&mut page.status);
                    page.tone = Tone::Good;
                }
                self.restart_requested = true;
            }
            AboutButton::Screensaver => self.open_saver_page(true),
        }
        self.dirty = true;
    }

    /// Shows the Screensaver page; `from_about`: where its Back goes.
    fn open_saver_page(&mut self, from_about: bool) {
        if self.locked || self.display_off || self.overlay_state.is_some() {
            return;
        }
        let command = self
            .running_config
            .as_ref()
            .is_some_and(|config| config.screensaver_status.is_some());
        self.close_about();
        self.saver_from_about = from_about;
        self.saver_page = Some(SaverPage {
            on: self.saver_choice.on,
            art: self.saver_choice.look.art,
            colours: self.saver_choice.look.colours.name().to_owned(),
            omarchy: crate::bar_saver::effects::available(),
            by_itself: command || crate::lock::hyprland_runs(),
            pressed: None,
        });
        self.about_ready_at = self.now.saturating_add(PAGE_PAUSE);
        self.dirty = true;
    }

    /// As [`Self::about_input`], on the Screensaver page.
    fn saver_page_input(&mut self, touch: Option<f64>) {
        let stock = self.stock;
        let Some(page) = self.saver_page.as_mut() else {
            return;
        };
        let before = page.pressed;
        let mut released = None;
        match (touch, self.saver_touch) {
            (Some(x), None) => {
                page.pressed = page.button_at(stock, x);
                self.saver_touch = Some(PageTouch {
                    started_on: page.pressed,
                });
            }
            (Some(x), Some(PageTouch { started_on })) => {
                page.pressed =
                    started_on.filter(|button| page.button_at(stock, x) == Some(*button));
            }
            (None, Some(_)) => {
                self.saver_touch = None;
                released = page.pressed.take();
            }
            (None, None) => {}
        }
        self.dirty |= page.pressed != before;
        if let Some(button) = released {
            self.saver_action(button);
        }
    }

    fn saver_action(&mut self, button: SaverButton) {
        if self.check_lock() {
            return;
        }
        let config = self.running_config.clone().unwrap_or_default();
        match button {
            SaverButton::Back => {
                self.close_about();
                if self.saver_from_about {
                    self.open_about();
                }
                return;
            }
            SaverButton::Switch => self.saver_choice.on = !self.saver_choice.on,
            SaverButton::Art(art) => self.saver_choice.pick(art, &config),
            // Omarchy's effects have their own.
            SaverButton::Colours if self.saver_choice.look.art == SaverArt::Omarchy => return,
            SaverButton::Colours => self.saver_choice.next_colours(&config),
        }
        if let Some(path) = &self.saver_saved
            && let Err(error) = self.saver_choice.save(&config, path)
        {
            eprintln!(
                "fnstrip: the screensaver chosen on the bar only lasts until a restart: {}: {error}",
                path.display()
            );
        }
        self.follow_saver_choice();
        if let Some(page) = self.saver_page.as_mut() {
            page.on = self.saver_choice.on;
            page.art = self.saver_choice.look.art;
            self.saver_choice
                .look
                .colours
                .name()
                .clone_into(&mut page.colours);
        }
        // Only a tap on one plays it, so that going through the colours is quick.
        if matches!(button, SaverButton::Art(_)) {
            self.set_saver(false);
            self.saver_played = true;
            self.set_saver(true);
        }
        self.dirty = true;
    }

    fn follow_saver_choice(&mut self) {
        self.saver = BarSaver::new(self.saver_choice.look.clone(), self.dimensions.width());
        if let Some(watch) = &self.saver_watch {
            watch.want(self.saver_choice.on);
        }
    }

    /// Asks whether the computer is locked, and waits for the answer, which the bar follows
    /// too. True if a tap may not run anything.
    fn check_lock(&mut self) -> bool {
        let refuses = self.lock.as_ref().is_some_and(|lock| lock.refuses());
        self.sync_lock();
        refuses || self.locked
    }

    /// Follows the watcher's latest answer.
    fn sync_lock(&mut self) {
        let Some(lock) = &self.lock else {
            return;
        };
        let locked = lock.locked();
        if locked {
            let facts = lock.facts();
            if facts != self.lock_facts {
                self.lock_facts = facts;
                self.dirty = true;
            }
        }
        self.set_locked(locked);
    }

    /// Locks the bar: whatever was open on it closes. Unlocked, it's back on the row it showed.
    fn set_locked(&mut self, locked: bool) {
        if self.locked == locked {
            return;
        }
        self.locked = locked;
        self.shaken_at = None;
        self.opening = None;
        self.prompt_hidden = false;
        if locked {
            self.saver_played = false;
            self.close_about();
            self.stop_intro("stopped (locked)");
        } else if !self.display_off {
            self.opening = Some(OpeningBar::Waiting);
        }
        self.input.set_locked(locked);
        self.dirty = true;
        if crate::record::active() {
            crate::record::event(if locked { "locked" } else { "unlocked" });
        }
    }

    /// A tap on something blocked.
    fn shake(&mut self) {
        self.shaken_at = Some(self.now);
        self.dirty = true;
    }

    /// Moves the padlock on, shaking or opening.
    fn advance_lock(&mut self) {
        if let Some(at) = self.shaken_at {
            if Padlock::shaken(self.now.saturating_sub(at)).is_none() {
                self.shaken_at = None;
            }
            self.dirty = true;
        }
        match self.opening {
            None => {}
            Some(_) if self.display_off => self.opening = None,
            Some(OpeningBar::Waiting) => {
                if self.overlay_visual_state.is_none() {
                    self.opening = Some(OpeningBar::Since(self.now));
                    self.dirty = true;
                }
            }
            Some(OpeningBar::Since(at)) => {
                if self.overlay_visual_state.is_some()
                    || Opening::at(self.now.saturating_sub(at)).is_none()
                {
                    self.opening = None;
                }
                self.dirty = true;
            }
        }
    }

    /// Ends the startup animation and logs how it went (`why`: played, skipped, …).
    fn stop_intro(&mut self, why: &str) {
        if let Some(intro) = self.intro.take() {
            let seconds = self.now.saturating_sub(intro.started().unwrap_or(self.now));
            eprintln!(
                "fnstrip: startup animation {why}: {} frames in {:.2} s",
                intro.frames(),
                seconds.as_secs_f64()
            );
            self.intro_base = Vec::new();
            self.intro_drawn = None;
            self.shown = None;
            self.dirty = true;
        }
    }

    /// Registers the spare buffers (once per connection) for the startup animation's
    /// pipelining.
    fn register_spares(
        &mut self,
        connection: &HardwareConnection,
    ) -> Result<(), BuiltinRendererError> {
        if !self.spares.is_empty() {
            return Ok(());
        }
        for buffer_id in 2..=self.max_buffers.min(INTRO_BUFFERS) {
            let frame =
                RendererFrame::new(self.byte_length).map_err(|_| BuiltinRendererError::Frame)?;
            let request_id = self.allocate_request(PendingRequest::RegisterSpare { buffer_id })?;
            let message = Envelope {
                request_id,
                message: ClientMessage::RegisterBuffer(RegisterBuffer {
                    buffer_id,
                    stride: self.stride,
                    byte_length: self.byte_length,
                }),
            };
            if let Err(error) =
                connection.send_request(&message, Some(self.dimensions), Some(frame.descriptor()))
            {
                self.pending.remove(&request_id);
                return Err(error);
            }
            self.spares.push(SpareBuffer {
                id: buffer_id,
                frame,
                registered: false,
                in_flight: None,
            });
        }
        Ok(())
    }

    /// A buffer we may draw into now: the primary one, or while the startup animation plays,
    /// a registered spare.
    fn free_slot(&self) -> Option<BufferSlot> {
        if self.in_flight.is_none() {
            return Some(BufferSlot::Primary);
        }
        if self.intro.is_none() || self.intro_base.is_empty() {
            return None;
        }
        self.spares
            .iter()
            .position(|spare| spare.registered && spare.in_flight.is_none())
            .map(BufferSlot::Spare)
    }

    fn send_keys(
        &mut self,
        keys: &[KeyCode],
        connection: &HardwareConnection,
    ) -> Result<(), BuiltinRendererError> {
        for keys in keys.chunks(wire::MAX_KEYS) {
            let request_id = self.allocate_request(PendingRequest::TapKeys)?;
            let message = Envelope {
                request_id,
                message: ClientMessage::TapKeys(TapKeys {
                    keys: keys.to_vec(),
                }),
            };
            if let Err(error) = connection.send_request(&message, Some(self.dimensions), None) {
                self.pending.remove(&request_id);
                return Err(error);
            }
        }
        Ok(())
    }

    fn send_cancel_touch_id(
        &mut self,
        connection: &HardwareConnection,
    ) -> Result<(), BuiltinRendererError> {
        let request_id = self.allocate_request(PendingRequest::CancelTouchId)?;
        let message = cancellation_request(request_id);
        emit(Record::new(
            Component::Renderer,
            Stage::TouchIdCancel,
            Outcome::Begin,
            None,
        ));
        if let Err(error) = connection.send_request(&message, Some(self.dimensions), None) {
            emit(Record::new(
                Component::Renderer,
                Stage::TouchIdCancel,
                Outcome::Error,
                None,
            ));
            self.pending.remove(&request_id);
            return Err(error);
        }
        Ok(())
    }

    fn dispatch(
        &mut self,
        action: StockAction,
        connection: &HardwareConnection,
        provider: Option<&DesktopProvider>,
    ) -> Result<(), BuiltinRendererError> {
        if crate::record::active() {
            crate::record::event(&format!("action {action:?}"));
        }
        // Whatever the bar shows: this is what keeps a locked computer locked.
        if blocked_while_locked(action) && self.check_lock() {
            if crate::record::active() {
                crate::record::event("refused: locked");
            }
            return Ok(());
        }
        if let Some(key) = action_key(action) {
            return self.send_keys(&[key], connection);
        }
        match action {
            StockAction::StepDisplayBrightness(direction) => {
                let feedback = self
                    .desktop_state
                    .capabilities
                    .contains(DesktopCapabilities::LEVEL_FEEDBACK)
                    .then_some(DesktopAction::ShowDisplayBrightness);
                self.send_hardware_action(
                    ClientMessage::StepDisplayBrightness(wire_step(direction)),
                    feedback,
                    connection,
                )
            }
            StockAction::StepKeyboardBacklight(direction) => {
                let feedback = self
                    .desktop_state
                    .capabilities
                    .contains(DesktopCapabilities::LEVEL_FEEDBACK)
                    .then_some(DesktopAction::ShowKeyboardBacklight);
                self.send_hardware_action(
                    ClientMessage::StepKeyboardBacklight(wire_step(direction)),
                    feedback,
                    connection,
                )
            }
            StockAction::ToggleMute => {
                self.levels.muted = !self.levels.muted;
                self.dirty = true;
                dispatch_desktop(provider, DesktopAction::ToggleMute);
                Ok(())
            }
            StockAction::StepVolume(direction) => {
                self.step_volume(direction, provider);
                Ok(())
            }
            StockAction::MediaPrevious => {
                dispatch_desktop(provider, DesktopAction::MediaPrevious);
                Ok(())
            }
            StockAction::MediaPlayPause => {
                dispatch_desktop(provider, DesktopAction::MediaPlayPause);
                Ok(())
            }
            StockAction::MediaNext => {
                dispatch_desktop(provider, DesktopAction::MediaNext);
                Ok(())
            }
            StockAction::Extra(_)
            | StockAction::Back
            | StockAction::About
            | StockAction::AddRows => {
                self.row_action(action);
                Ok(())
            }
            StockAction::SetLevel(SliderKind::Volume, value) => {
                self.levels.volume = Some(value);
                self.volume_set_at = Some(self.now);
                self.dirty = true;
                dispatch_desktop(provider, DesktopAction::SetVolume(value));
                Ok(())
            }
            StockAction::ToggleKeyboardBacklight => {
                let Some(current) = self.levels.keyboard_backlight else {
                    return Ok(()); // no backlight level known (none, or not read yet)
                };
                let (value, restore) = keyboard_toggle(current, self.keyboard_restore);
                self.keyboard_restore = restore;
                self.set_light(SliderKind::Keyboard, value);
                Ok(())
            }
            StockAction::SetLevel(
                kind @ (SliderKind::Brightness | SliderKind::Keyboard),
                value,
            ) => {
                self.set_light(kind, value);
                Ok(())
            }
            StockAction::Escape | StockAction::Function(_) => unreachable!(),
        }
    }

    /// A tap on the volume's − or + button, or each step while it's held.
    fn step_volume(&mut self, direction: StepDirection, provider: Option<&DesktopProvider>) {
        let Some(current) = self.levels.volume else {
            return; // not known (yet): a step from 0 could be a jump
        };
        let value = match direction {
            StepDirection::Down => current.saturating_sub(VOLUME_STEP_PERCENT),
            StepDirection::Up => current.saturating_add(VOLUME_STEP_PERCENT).min(100),
        };
        self.levels.volume = Some(value);
        self.volume_set_at = Some(self.now);
        self.dirty = true;
        dispatch_desktop(provider, DesktopAction::SetVolume(value));
    }

    /// Sets the display brightness or keyboard backlight from its slider (or icon).
    fn set_light(&mut self, kind: SliderKind, value: u8) {
        if kind == SliderKind::Keyboard && value > 0 {
            self.keyboard_restore = Some(value);
        }
        let (light, level, setter) = match kind {
            SliderKind::Brightness => (
                Light::Display,
                &mut self.levels.display_brightness,
                &mut self.display_light,
            ),
            _ => (
                Light::Keyboard,
                &mut self.levels.keyboard_backlight,
                &mut self.keyboard_light,
            ),
        };
        *level = Some(value);
        setter
            .get_or_insert_with(|| brightness::Setter::start(light))
            .set(value);
        self.lights_set_at = Some(self.now);
        if kind == SliderKind::Keyboard {
            self.keyboard_set = Some((self.now, value));
        }
        self.dirty = true;
    }

    fn send_hardware_action(
        &mut self,
        action: ClientMessage,
        feedback: Option<DesktopAction>,
        connection: &HardwareConnection,
    ) -> Result<(), BuiltinRendererError> {
        let request_id = self.allocate_request(PendingRequest::HardwareAction(feedback))?;
        let message = Envelope {
            request_id,
            message: action,
        };
        if let Err(error) = connection.send_request(&message, Some(self.dimensions), None) {
            self.pending.remove(&request_id);
            return Err(error);
        }
        Ok(())
    }

    fn submit_if_ready(
        &mut self,
        connection: &HardwareConnection,
    ) -> Result<(), BuiltinRendererError> {
        if !self.registered || !self.dirty {
            return Ok(());
        }
        if self.intro.is_some() && self.max_buffers > 1 {
            self.register_spares(connection)?;
        }
        if self.intro.is_some() && self.intro_drawn == Some(self.now) {
            return Ok(());
        }
        if self.intro.is_none()
            && self
                .stock_submitted
                .is_some_and(|at| self.now.saturating_sub(at) < self.frame_interval())
        {
            return Ok(());
        }
        let Some(slot) = self.free_slot() else {
            return Ok(());
        };
        let buffer_id = match slot {
            BufferSlot::Primary => {
                if self.intro.is_some() {
                    self.render_intro(slot)?;
                } else {
                    let drawing = Instant::now();
                    self.render()?;
                    if let Some(frames) = &mut self.measured {
                        frames.drew(drawing.elapsed());
                    }
                    let repeating = std::mem::take(&mut self.repeating);
                    if self.stock_changed() {
                        self.repeated = 0;
                    } else if repeating {
                        if self.lost == 0 {
                            self.repeated += 1;
                        }
                    } else {
                        self.dirty = false;
                        return Ok(());
                    }
                }
                BUFFER_ID
            }
            BufferSlot::Spare(index) => {
                self.render_intro(slot)?;
                self.shown = None;
                self.spares[index].id
            }
        };
        let frame_id = self.take_frame_id();
        if crate::record::active() && slot == BufferSlot::Primary {
            crate::record::frame(frame_id, "full", self.frame.as_mut_slice());
        }
        let request_id = self.allocate_request(PendingRequest::Submit { frame_id })?;
        let message = Envelope {
            request_id,
            message: ClientMessage::SubmitFrame(SubmitFrame {
                buffer_id,
                frame_id,
                // The whole frame.
                damage: Vec::new(),
            }),
        };
        let sent = Instant::now();
        if let Err(error) = connection.send_request(&message, Some(self.dimensions), None) {
            self.pending.remove(&request_id);
            return Err(error);
        }
        if slot == BufferSlot::Primary {
            self.sent = Some(sent);
        }
        let in_flight = Some(InFlightFrame {
            frame_id,
            acknowledged: false,
        });
        match slot {
            BufferSlot::Primary => self.in_flight = in_flight,
            BufferSlot::Spare(index) => self.spares[index].in_flight = in_flight,
        }
        self.stock_submitted = Some(self.now);
        self.dirty = false;
        Ok(())
    }

    /// A startup animation frame into `slot`: over a fresh stock frame in the primary
    /// buffer (kept for later spare frames), or over the last one in a spare.
    fn render_intro(&mut self, slot: BufferSlot) -> Result<(), BuiltinRendererError> {
        let pixels = match slot {
            BufferSlot::Primary => {
                self.compose()?;
                self.intro_base.clear();
                self.intro_base.extend_from_slice(self.frame.as_mut_slice());
                self.frame.as_mut_slice()
            }
            BufferSlot::Spare(index) => {
                let pixels = self.spares[index].frame.as_mut_slice();
                pixels.copy_from_slice(&self.intro_base);
                pixels
            }
        };
        if let Some(intro) = self.intro.as_mut() {
            intro.draw(pixels, self.now);
        }
        dimming::darken(pixels, self.dimming.scale(self.overlay_opacity, false));
        self.intro_drawn = Some(self.now);
        self.shown = None;
        Ok(())
    }

    /// Whether the freshly rendered stock frame differs from what the panel shows, and
    /// records it as shown. Stock frames always go whole (empty damage): the panel stalls
    /// ~1 s (appletbdrm -110) on a few percent of partial updates of every shape we tried,
    /// and never on a full frame.
    fn stock_changed(&mut self) -> bool {
        let next = self.frame.as_mut_slice();
        match &mut self.shown {
            Some(shown) if shown.as_slice() == &*next => false,
            Some(shown) => {
                shown.copy_from_slice(next);
                true
            }
            None => {
                self.shown = Some(next.to_vec());
                true
            }
        }
    }

    /// The stock row for `layer`, with the extras' live faces.
    fn render_rows(
        &mut self,
        layer: Layer,
        levels: StockLevels,
        pressed: Option<StockAction>,
    ) -> Result<(), BuiltinRendererError> {
        self.stock
            .render_pressed(
                &mut xrgb_frame(self.dimensions, self.stride, self.frame.as_mut_slice())?,
                layer,
                levels,
                pressed,
            )
            .map_err(|_| BuiltinRendererError::Frame)?;
        if levels.extras_live != 0 {
            for index in (0..16).filter(|index| levels.extras_live & (1 << index) != 0) {
                if let Some(bounds) = self.stock.extra_bounds(index)
                    && let Some(row) = self.rows.get_mut(self.row)
                {
                    row.faces.draw(
                        self.frame.as_mut_slice(),
                        self.stride as usize,
                        index,
                        bounds,
                        self.dimensions.width(),
                    );
                }
            }
            self.stock
                .render_live_extras(
                    &mut xrgb_frame(self.dimensions, self.stride, self.frame.as_mut_slice())?,
                    levels,
                    pressed,
                )
                .map_err(|_| BuiltinRendererError::Frame)?;
        }
        if layer == Layer::Controls
            && levels.media_live
            && let Some(bounds) = self.stock.play_pause_bounds()
        {
            self.speakers.draw_speakers(
                self.frame.as_mut_slice(),
                self.stride as usize,
                bounds,
                self.dimensions.width(),
            );
            self.stock
                .render_live_media(
                    &mut xrgb_frame(self.dimensions, self.stride, self.frame.as_mut_slice())?,
                    pressed,
                )
                .map_err(|_| BuiltinRendererError::Frame)?;
        }
        Ok(())
    }

    /// The locked bar, whole.
    fn render_locked(&mut self, padlock: Padlock) -> Result<(), BuiltinRendererError> {
        let levels = StockLevels {
            extras_live: 0,
            ..self.levels
        };
        self.render_rows(Layer::Locked, levels, self.input.pressed())?;
        let mut frame = xrgb_frame(self.dimensions, self.stride, self.frame.as_mut_slice())?;
        locked_bar::draw(&mut frame, self.stock, &self.lock_facts, padlock)
            .map_err(|_| BuiltinRendererError::Frame)
    }

    /// What the panel shows: the bar, as bright as it's set to be.
    fn render(&mut self) -> Result<(), BuiltinRendererError> {
        self.compose()?;
        let scale = self.dimming.scale(self.overlay_opacity, self.saver_shows());
        dimming::darken(self.frame.as_mut_slice(), scale);
        Ok(())
    }

    /// The bar as it is, or while it unlocks, a moment of that.
    fn compose(&mut self) -> Result<(), BuiltinRendererError> {
        let opening = match self.opening {
            Some(OpeningBar::Since(at)) if !self.display_off => {
                Opening::at(self.now.saturating_sub(at))
            }
            _ => None,
        };
        match opening {
            None => self.render_bar(),
            Some(Opening::Spring(padlock)) => self.render_locked(padlock),
            Some(Opening::Slide(padlock, along)) => {
                self.render_locked(padlock)?;
                let locked = self.frame.as_mut_slice().to_vec();
                self.render_bar()?;
                locked_bar::slide(
                    self.frame.as_mut_slice(),
                    &locked,
                    self.stride as usize,
                    self.stock.escape_right() as usize,
                    along,
                );
                Ok(())
            }
        }
    }

    fn render_bar(&mut self) -> Result<(), BuiltinRendererError> {
        if self.display_off {
            self.frame.as_mut_slice().fill(0);
            return Ok(());
        }
        if self.saver_shows()
            && let Some(since) = self.saver_since
        {
            let since = self.now.saturating_sub(since);
            let (stride, theme) = (self.stride as usize, self.stock.theme());
            let pixels = self.frame.as_mut_slice();
            self.saver.draw(pixels, stride, since, theme);
            return Ok(());
        }
        if let Some(page) = &self.saver_page
            && self.overlay_visual_state.is_none()
        {
            let mut frame = xrgb_frame(self.dimensions, self.stride, self.frame.as_mut_slice())?;
            return page
                .draw(&mut frame, self.stock, self.stock.theme())
                .map_err(|_| BuiltinRendererError::Frame);
        }
        if let Some(page) = &self.about
            && self.overlay_visual_state.is_none()
        {
            let mut frame = xrgb_frame(self.dimensions, self.stride, self.frame.as_mut_slice())?;
            return page
                .draw(&mut frame, self.stock, self.stock.theme())
                .map_err(|_| BuiltinRendererError::Frame);
        }
        let waiting = self.opening == Some(OpeningBar::Waiting);
        let layer = if waiting {
            Layer::Locked
        } else if self.overlay_visual_state.is_none() {
            self.input.layer()
        } else if self.locked {
            Layer::Locked
        } else {
            Layer::Controls
        };
        let levels = if layer == Layer::Extras {
            self.levels
        } else {
            StockLevels {
                extras_live: 0,
                ..self.levels
            }
        };
        if layer == Layer::Locked {
            let shaken = self
                .shaken_at
                .and_then(|at| Padlock::shaken(self.now.saturating_sub(at)));
            self.render_locked(shaken.unwrap_or_default())?;
        } else {
            self.render_rows(layer, levels, self.input.pressed())?;
        }
        let mut frame = xrgb_frame(self.dimensions, self.stride, self.frame.as_mut_slice())?;
        if self.overlay_opacity > 0 {
            // Locked, the prompt only takes the end by the sensor, where the volume was.
            let left = if layer == Layer::Locked {
                self.stock.lock_right()
            } else {
                self.stock.escape_right()
            };
            if left < self.dimensions.width() {
                frame
                    .blend_rectangle(
                        crate::framebuffer::Rectangle {
                            x: left,
                            y: 0,
                            width: self.dimensions.width() - left,
                            height: self.dimensions.height(),
                        },
                        crate::framebuffer::Rgb {
                            red: 0,
                            green: 0,
                            blue: 0,
                        },
                        self.overlay_opacity,
                    )
                    .map_err(|_| BuiltinRendererError::Frame)?;
            }
        }
        self.touch_id
            .render_with_progress(
                &mut frame,
                self.overlay_visual_state,
                (self.overlay_visual_state == Some(OverlayState::Enrollment))
                    .then_some(self.enrollment_progress_visual),
                self.overlay_opacity,
            )
            .map_err(|_| BuiltinRendererError::Frame)
    }

    /// The volume to show for one the desktop reported: the slider's own while it moves and
    /// shortly after (the desktop's reports lag a drag and would pull the fill back).
    fn reported_volume(&self, reported: Option<u8>) -> Option<u8> {
        let settled = self
            .volume_set_at
            .is_none_or(|set| self.now.saturating_sub(set) >= LIGHT_SETTLE);
        if settled && !self.input.sliding() {
            reported
        } else {
            self.levels.volume
        }
    }

    /// Re-reads the display and keyboard backlight levels for their sliders, unless a
    /// slider is moving or just set one.
    fn poll_lights(&mut self, now: Duration) {
        let due = self
            .lights_polled
            .is_none_or(|polled| now.saturating_sub(polled) >= LIGHT_POLL_INTERVAL);
        let settled = self
            .lights_set_at
            .is_none_or(|set| now.saturating_sub(set) >= LIGHT_SETTLE);
        if !due || !settled || self.display_off || self.input.sliding() {
            return;
        }
        self.lights_polled = Some(now);
        let display = (self.light)(Light::Display);
        let keyboard = (self.light)(Light::Keyboard);
        if (display, keyboard)
            != (
                self.levels.display_brightness,
                self.levels.keyboard_backlight,
            )
        {
            if crate::record::active() {
                crate::record::event(&format!("lights display={display:?} keyboard={keyboard:?}"));
            }
            self.levels.display_brightness = display;
            self.levels.keyboard_backlight = keyboard;
            self.dirty = true;
        }
    }

    /// Sets which row shows with Fn up (the `default_row` setting).
    fn set_function_row_first(&mut self, function_row_first: bool) {
        self.stock = self.stock.with_function_row_first(function_row_first);
        self.input.set_stock(self.stock);
        self.dirty = true;
    }

    /// Which sliders are buttons instead.
    fn set_level_buttons(&mut self, buttons: LevelButtons) {
        self.stock = self.stock.with_level_buttons(buttons);
        self.input.set_stock(self.stock);
        self.dirty = true;
    }

    fn set_theme(&mut self, theme: Theme) {
        self.speakers.set_theme(theme);
        for row in &mut self.rows {
            row.faces.set_theme(theme);
        }
        self.stock = self.stock.with_theme(theme);
        self.input.set_stock(self.stock);
        self.dirty = true;
    }

    /// Adopts the configured rows of extras buttons.
    fn set_rows(&mut self, rows: &[(String, Extras)], fahrenheit: bool) {
        self.rows = rows
            .iter()
            .map(|(name, extras)| {
                let mut faces = LiveFaces::default();
                faces.set_theme(self.stock.theme());
                faces.set_fahrenheit(fahrenheit);
                ExtrasRow {
                    name: name.clone(),
                    extras: extras.clone(),
                    faces,
                }
            })
            .collect();
        self.row = 0;
        let position = |name: &str| self.rows.iter().position(|row| row.name == name);
        let parents: Vec<Option<usize>> = self
            .rows
            .iter()
            .map(|row| position(row.name.rsplit_once('/')?.0))
            .collect();
        self.input.fn_taps.parents = parents;
        self.stock = self.with_row(self.stock);
        self.input.switch_stock(self.stock);
        self.dirty = true;
    }

    /// Which row a double-tap shows, which is the menu (the last: see [`start_rows`]), and
    /// whether holding Fn keeps its row.
    fn set_menu(&mut self, config: &Config) {
        self.input.fn_taps.double_tap = config.double_tap_index();
        self.input.fn_taps.menu = self.rows.len().checked_sub(1);
        self.input.fn_taps.hold_stays = config.fn_hold_stays;
    }

    /// `stock` with the current row's buttons (their layout comes from their icons and
    /// sides).
    fn with_row(&self, stock: StockBar) -> StockBar {
        let menu = |row: &ExtrasRow| {
            if self.input.fn_taps.menu != Some(self.row) {
                Menu::No
            } else if row.extras.buttons().is_empty() {
                Menu::Empty
            } else {
                Menu::Rows
            }
        };
        match self.rows.get(self.row) {
            Some(row) => stock
                .with_menu(menu(row))
                .with_extras(row.extras.icons())
                .with_sides(row.extras.sides())
                .with_back(self.input.fn_taps.parent(self.row).is_some()),
            None => stock,
        }
    }

    /// A tap on something that only a row of extras buttons has.
    fn row_action(&mut self, action: StockAction) {
        match action {
            StockAction::Extra(index) => self.tapped_extra(usize::from(index)),
            StockAction::Back => {
                self.input.fn_taps.row = self.input.fn_taps.parent(self.row);
                self.sync_row();
            }
            StockAction::About => self.open_about(),
            StockAction::AddRows => crate::browser::open(ADD_ROWS_PAGE),
            _ => {}
        }
    }

    /// A tap on the current row's button `index`. With a `double_tap_command` it's the second of
    /// two, or it waits for one.
    fn tapped_extra(&mut self, index: usize) {
        let this = (self.row, index);
        if self.presses.waiting.map(|(tapped, _)| tapped) == Some(this) {
            self.presses.waiting = None;
            self.rows[self.row].extras.run(index, Press::DoubleTap);
            return;
        }
        self.finish_tap();
        if self.has_command(index, Press::DoubleTap) {
            self.presses.waiting = Some((this, self.now.saturating_add(BUTTON_DOUBLE_TAP_GAP)));
        } else {
            self.tap_extra(index);
        }
    }

    fn has_command(&self, index: usize, press: Press) -> bool {
        self.rows
            .get(self.row)
            .and_then(|row| row.extras.buttons().get(index))
            .is_some_and(|button| button.command_for(press).is_some())
    }

    /// The tap that waited for a second one was just a tap.
    fn finish_tap(&mut self) {
        let Some(((row, index), _)) = self.presses.waiting.take() else {
            return;
        };
        if self.check_lock() {
            return;
        }
        if row == self.row {
            self.tap_extra(index);
        } else if let Some(row) = self.rows.get(row) {
            // Fn chose another row meanwhile, so only a command still makes sense.
            row.extras.run(index, Press::Tap);
        }
    }

    /// Notes which button is pressed, and since when.
    fn follow_press(&mut self) {
        let button = match self.input.pressed() {
            Some(StockAction::Extra(index)) if !self.input.gestures.is_dragging() => {
                Some((self.row, usize::from(index)))
            }
            _ => None,
        };
        if self.presses.down.map(|(down, _)| down) != button {
            self.presses.down = button.map(|button| (button, self.now));
        }
    }

    /// Runs the command of a button that's been held long enough, and of a tap that no second
    /// one followed.
    fn advance_presses(&mut self) {
        self.follow_press();
        let down = self.presses.down;
        if let Some((tapped, until)) = self.presses.waiting
            && self.now >= until
            && down.map(|(down, _)| down) != Some(tapped)
        {
            self.finish_tap();
        }
        if let Some(((_, index), since)) = down
            && self.now.saturating_sub(since) >= BUTTON_HOLD
            && self.has_command(index, Press::Hold)
        {
            // A tap before it was one of its own.
            self.finish_tap();
            // Its plate goes dark: that's how the finger knows. Letting go does nothing more.
            self.input.cancel_touches();
            self.presses.down = None;
            self.dirty = true;
            if !self.check_lock()
                && let Some(row) = self.rows.get(self.row)
            {
                row.extras.run(index, Press::Hold);
            }
        }
    }

    /// A tap on the current row's button `index`: opens its row, or runs its command.
    fn tap_extra(&mut self, index: usize) {
        let Some(row) = self.rows.get(self.row) else {
            return;
        };
        let button = row.extras.buttons().get(index);
        let Some(name) = button.and_then(|button| button.opens.as_deref()) else {
            row.extras.run(index, Press::Tap);
            return;
        };
        if let Some(target) = self.row_called(name) {
            // A tap of Fn leaves the F-keys for the row they were opened from.
            self.input.fn_taps.left = self.input.fn_taps.row;
            self.show_target(target);
        } else if name == crate::config::SAVER_ROW {
            self.open_saver_page(false);
        }
    }

    /// The row with this name, or one of the bar's own, unless a row has that name.
    fn row_called(&self, name: &str) -> Option<Target> {
        let row = |name: &str| self.rows.iter().position(|row| row.name == name);
        if let Some(row) = row(name) {
            return Some(Target::Row(row));
        }
        match name {
            crate::config::MENU_ROW => self.input.fn_taps.menu.map(Target::Row),
            crate::config::EXTRAS_ROW => row(crate::config::MAIN_ROW).map(Target::Row),
            crate::config::CONTROLS_ROW => Some(Target::Controls),
            crate::config::FUNCTION_ROW => Some(Target::Function),
            _ => None,
        }
    }

    /// Shows it until Fn is tapped. Of the controls and the F-keys, one is there anyway, and the
    /// other shows as it does while Fn is held.
    fn show_target(&mut self, target: Target) {
        let function_first = self.stock.function_row_first();
        let taps = &mut self.input.fn_taps;
        (taps.row, taps.stays) = match target {
            Target::Row(row) => (Some(row), false),
            Target::Controls => (None, function_first),
            Target::Function => (None, !function_first),
        };
        self.sync_row();
        self.dirty = true;
    }

    /// `fnstrip --row`: shows this row, which stays as if Fn or a button had chosen it, or with
    /// none, leaves the one that shows. Not on a locked bar, which keeps the row it had.
    fn show_row(&mut self, name: Option<&str>) -> Result<(), String> {
        if self.check_lock() {
            return Err("the screen is locked, or can't be asked, so the bar is too".to_owned());
        }
        let wanted = name
            .map(|name| {
                self.row_called(name).ok_or_else(|| {
                    let names: Vec<&str> = self.rows.iter().map(|row| row.name.as_str()).collect();
                    format!(
                        "no row called `{name}` (there are: controls, function, {})",
                        crate::config::names_shown(&names)
                    )
                })
            })
            .transpose()?;
        self.close_about();
        // A finger that's down, or a tap of Fn begun before, isn't for what shows now.
        self.input.cancel_touches();
        self.input.fn_taps.stays = false;
        self.input.fn_taps.forget_taps();
        self.input.fn_taps.row = None;
        if let Some(target) = wanted {
            self.show_target(target);
        }
        self.dirty = true;
        Ok(())
    }

    /// Shows the row of extras buttons that Fn or a button chose, if it isn't the current
    /// one. Called before anything is drawn, so the old row never shows in its place.
    fn sync_row(&mut self) {
        let Some(wanted) = self.input.fn_taps.row else {
            return;
        };
        if wanted == self.row || wanted >= self.rows.len() {
            return;
        }
        if self.extras_visible {
            self.extras_visible = false;
            self.rows[self.row].extras.set_visible(false);
        }
        self.row = wanted;
        self.stock = self.with_row(self.stock);
        self.input.switch_stock(self.stock);
        self.dirty = true;
        self.sync_extras_visibility();
    }

    fn set_extras_status(&mut self, status: u16) {
        if self.levels.extras_on != status {
            self.levels.extras_on = status;
            self.dirty = true;
        }
    }

    /// Tells the extras worker whether to keep polling button states, and starts or
    /// stops the live faces' feeds.
    fn sync_extras_visibility(&mut self) {
        if let Some(row) = self.rows.get(self.row) {
            self.set_extras_status(row.extras.status());
        }
        let visible = !self.display_off
            && !self.saver_shows()
            && self.overlay_state.is_none()
            && self.input.layer() == Layer::Extras;
        if visible != self.extras_visible {
            self.extras_visible = visible;
            if let Some(row) = self.rows.get(self.row) {
                row.extras.set_visible(visible);
            }
        }
        let (width, height) = self.stock.extra_size();
        let plate = (width as usize, height as usize);
        let mut live = 0;
        // The hidden rows too: their meters go on sampling.
        for (index, row) in self.rows.iter_mut().enumerate() {
            let current = index == self.row;
            if let Some(faces) = row.extras.faces_since(row.faces.custom_generation()) {
                row.faces.set_custom(faces);
                self.dirty |= current;
            }
            let on = row.extras.status();
            let faces = row
                .faces
                .sync(visible && current, row.extras.buttons(), on, plate);
            if current {
                live = faces;
            }
        }
        if live != self.levels.extras_live {
            self.levels.extras_live = live;
            self.dirty = true;
        }
        if let Some(bars) = self.rows.iter().find_map(|row| row.faces.battery_bars())
            && bars != self.levels.battery_bars
        {
            self.levels.battery_bars = bars;
            self.dirty = true;
        }
        self.sync_media();
    }

    /// Lights the play/pause button while media plays, with the speakers' spectrum.
    fn sync_media(&mut self) {
        let controls = !self.display_off
            && self.overlay_state.is_none()
            && self.input.layer() == Layer::Controls;
        let playing = self.media.as_ref().is_some_and(|media| {
            media.set_watching(controls);
            media.playing()
        });
        let width = self
            .stock
            .play_pause_bounds()
            .map_or(0, |bounds| bounds.width as usize);
        let live = self.speakers.sync_speakers(controls && playing, width);
        if playing != self.levels.playing || live != self.levels.media_live {
            self.levels.playing = playing;
            self.levels.media_live = live;
            self.dirty = true;
        }
    }

    /// A tap on the prompt of a locked bar. A lock screen asks again at once after a cancel, so a
    /// cancel would seem to do nothing, and cost a try. The sensor still unlocks the computer.
    fn hide_prompt(&mut self) {
        self.prompt_hidden = true;
        self.set_overlay(None, None);
        // The finger is still down, and isn't for what's under the prompt.
        self.input.cancel_touches();
    }

    fn set_overlay(&mut self, state: Option<OverlayState>, progress: Option<u8>) {
        let state = state.filter(|_| !self.prompt_hidden);
        let progress = progress.filter(|_| state.is_some());
        if self.overlay_state == state && self.enrollment_progress == progress {
            return;
        }
        let state_changed = self.overlay_state != state;
        self.overlay_state = state;
        self.enrollment_progress = progress;
        self.enrollment_progress_start = self.enrollment_progress_visual;
        self.enrollment_progress_target = u16::from(progress.unwrap_or(0)) * 10;
        self.enrollment_progress_last_update = self.now;
        if state_changed {
            emit(Record::new(
                Component::Renderer,
                Stage::Overlay,
                if state.is_some() {
                    Outcome::Begin
                } else {
                    Outcome::Ok
                },
                None,
            ));
            self.overlay_start_opacity = self.overlay_opacity;
            self.overlay_last_update = self.now;
            match state {
                Some(state) => {
                    self.input.cancel_repeat();
                    self.overlay_visual_state = Some(state);
                    self.overlay_target_opacity = u8::MAX;
                }
                None => self.overlay_target_opacity = 0,
            }
        }
        self.dirty = true;
    }

    fn advance(
        &mut self,
        now: Duration,
        connection: &HardwareConnection,
        provider: Option<&DesktopProvider>,
    ) -> Result<(), BuiltinRendererError> {
        self.now = now;
        self.sync_lock();
        self.poll_screen();
        if let Some(watch) = &self.saver_watch {
            let runs = watch.runs();
            if self.now.saturating_sub(self.saver_trial.1) >= SAVER_TRIAL_INTERVAL {
                self.saver_trial.1 = self.now;
                let request = crate::measure::request();
                let showing = self.saver_shows();
                Frames::follow(&mut self.measured, request.as_ref(), showing);
                let trial = request
                    .and_then(|request| request.words)
                    .or_else(crate::bar_saver::trial);
                if trial != self.saver_trial.0 {
                    match &trial {
                        Some(words) => {
                            self.saver = BarSaver::tried(words, self.dimensions.width());
                        }
                        None => self.follow_saver_choice(),
                    }
                    self.saver_trial.0 = trial;
                    self.set_saver(false);
                }
            }
            self.set_saver(runs || self.saver_trial.0.is_some() || self.saver_played);
        }
        if self.saver_shows() {
            self.dirty = true;
        } else {
            self.saver.rest();
        }
        self.advance_menu();
        self.advance_presses();
        self.advance_dimming();
        self.advance_activity();
        // Once the bar shows: a changed config file waits until then.
        if !self.display_off
            && !self.locked
            && !self.saver_shows()
            && self.overlay_state.is_none()
            && crate::config_watch::take_change()
        {
            self.config_changed();
        }
        self.advance_overlay_fade(now);
        self.advance_enrollment_progress(now);
        self.advance_lock();
        if self.display_off || self.overlay_state.is_some() {
            self.saver_played = false;
            self.close_about();
            self.stop_intro(if self.display_off {
                "stopped (display off)"
            } else {
                "stopped (Touch ID)"
            });
        }
        if let Some(intro) = &self.intro {
            if intro.finished(now) {
                self.stop_intro("played");
            } else {
                self.dirty = true;
            }
        }
        self.poll_lights(now);
        let current = self.rows.get_mut(self.row).map(|row| &mut row.faces);
        let (animating, fresh) = current.map_or((false, false), |faces| {
            (faces.animating(), faces.take_fresh())
        });
        let animate = (animating || self.speakers.animating())
            && now.saturating_sub(self.live_faces_drawn) >= LIVE_FACE_INTERVAL;
        let live = self.levels.extras_live != 0 || self.levels.media_live;
        if live && (animate || fresh) {
            self.live_faces_drawn = now;
            self.dirty = true;
        }
        if !self.display_off
            && !self.input.wait_for_touch_release
            && let Some(action) = self.input.take_repeat(now)
        {
            self.dispatch(action, connection, provider)?;
        }
        self.advance_repeats();
        self.submit_if_ready(connection)
    }

    /// The least time between two stock frames.
    const fn frame_interval(&self) -> Duration {
        if self.lost > 0 && self.lost < LOST_IN_A_ROW {
            LOST_RETRY_SOON
        } else if self.saver_shows() {
            SAVER_FRAME_INTERVAL
        } else {
            STOCK_FRAME_INTERVAL
        }
    }

    /// A whole stock frame came back from the service, this long after it was sent.
    fn frame_came_back(&mut self, after: Duration) {
        let bytes = u64::from(self.dimensions.width()) * u64::from(self.dimensions.height()) * 3;
        let least = Duration::from_micros(bytes * 1_000_000 / USB_BYTES_PER_SECOND);
        if let Some(frames) = &mut self.measured {
            frames.sent(after < least);
        }
        self.lost = if after < least {
            self.lost.saturating_add(1)
        } else {
            0
        };
    }

    /// Sends the frame that shows again when that's due (see [`REPEATS`]).
    fn advance_repeats(&mut self) {
        let wait = match self.lost {
            0 => REPEATS.get(self.repeated).copied(),
            1..LOST_IN_A_ROW => Some(LOST_RETRY_SOON),
            _ => Some(LOST_RETRY),
        };
        if let Some(wait) = wait
            && self
                .stock_submitted
                .is_some_and(|at| self.now.saturating_sub(at) >= wait)
        {
            self.repeating = true;
            self.dirty = true;
        }
    }

    /// Nothing is moving, touched or waiting to be drawn, so nothing is due within
    /// [`IDLE_WAIT`] that can't be that much later.
    fn is_idle(&self) -> bool {
        let faces = self.rows.get(self.row).map(|row| &row.faces);
        let live = self.levels.extras_live != 0 || self.levels.media_live;
        !self.dirty
            && (self.lost == 0 || self.lost >= LOST_IN_A_ROW)
            && self.intro.is_none()
            && !self.saver_shows()
            && self.shaken_at.is_none()
            && self.opening.is_none()
            && self.input.is_idle()
            && self.input.repeat.is_none()
            && self.presses.waiting.is_none()
            && !self.dimming.fading()
            // Held, it may show the menu.
            && !self.input.fn_pressed
            && self.overlay_opacity == self.overlay_target_opacity
            && self.enrollment_progress_visual == self.enrollment_progress_target
            && !(live && (self.speakers.animating() || faces.is_some_and(LiveFaces::animating)))
    }

    fn advance_overlay_fade(&mut self, now: Duration) {
        if self.overlay_opacity == self.overlay_target_opacity {
            // Gone before it began to show: there's nothing to fade.
            if self.overlay_opacity == 0 && self.overlay_visual_state.take().is_some() {
                self.dirty = true;
            }
            return;
        }
        let elapsed = now.saturating_sub(self.overlay_last_update);
        let duration_nanos = OVERLAY_FADE_DURATION.as_nanos().max(1);
        let progress = elapsed.as_nanos().min(duration_nanos);
        self.overlay_opacity = if self.overlay_target_opacity >= self.overlay_start_opacity {
            let span = self.overlay_target_opacity - self.overlay_start_opacity;
            self.overlay_start_opacity.saturating_add(
                u8::try_from(u128::from(span) * progress / duration_nanos).unwrap_or(span),
            )
        } else {
            let span = self.overlay_start_opacity - self.overlay_target_opacity;
            self.overlay_start_opacity.saturating_sub(
                u8::try_from(u128::from(span) * progress / duration_nanos).unwrap_or(span),
            )
        };
        if self.overlay_opacity == 0 && self.overlay_target_opacity == 0 {
            self.overlay_visual_state = None;
        }
        self.dirty = true;
    }

    fn advance_enrollment_progress(&mut self, now: Duration) {
        if self.enrollment_progress_visual == self.enrollment_progress_target {
            return;
        }
        let elapsed = now.saturating_sub(self.enrollment_progress_last_update);
        let duration_nanos = ENROLLMENT_PROGRESS_DURATION.as_nanos().max(1);
        let progress = elapsed.as_nanos().min(duration_nanos);
        let start = self.enrollment_progress_start;
        let target = self.enrollment_progress_target;
        self.enrollment_progress_visual = if target >= start {
            start.saturating_add(
                u16::try_from(u128::from(target - start) * progress / duration_nanos)
                    .unwrap_or(target - start),
            )
        } else {
            start.saturating_sub(
                u16::try_from(u128::from(start - target) * progress / duration_nanos)
                    .unwrap_or(start - target),
            )
        };
        self.dirty = true;
    }

    /// The desktop's screensaver started or ended.
    fn set_saver(&mut self, runs: bool) {
        if runs == self.saver_since.is_some() {
            return;
        }
        self.saver_since = runs.then_some(self.now);
        self.saver_dismissed = false;
        self.dirty = true;
        if self.saver_shows() {
            self.close_about();
            self.input.cancel_touches();
        }
        if crate::record::active() {
            crate::record::event(if runs { "saver on" } else { "saver off" });
        }
    }

    /// Whether the bar shows its screensaver. A dark screen, the lock and a Touch ID prompt come
    /// first, and so does the startup animation.
    const fn saver_shows(&self) -> bool {
        self.saver_since.is_some()
            && !self.saver_dismissed
            && !self.display_off
            && !self.locked
            && self.opening.is_none()
            && self.overlay_visual_state.is_none()
            && self.intro.is_none()
    }

    fn poll_screen(&mut self) {
        if self
            .screen_polled
            .is_none_or(|polled| self.now.saturating_sub(polled) >= LIGHT_POLL_INTERVAL)
        {
            self.screen_polled = Some(self.now);
            self.kernel_off = (self.screen)();
            self.follow_screen();
        }
    }

    /// Goes dark and lights up with the screen, going by the desktop provider, or if it doesn't
    /// say, by the kernel. That's immediate, even under an active touch: a dark panel must not
    /// keep showing controls.
    fn follow_screen(&mut self) {
        let off = self.provider_off.or(self.kernel_off);
        let dark = self.dark_with_screen && off == Some(true);
        if self.display_off != dark {
            self.display_off = dark;
            if dark {
                self.prompt_hidden = false;
                self.input.cancel_touches();
            }
            self.dirty = true;
        }
        match off {
            Some(true) => self.darken_keyboard(),
            Some(false) => self.relight_keyboard(),
            // Nobody says, as Hyprland for a moment around a change.
            None => {}
        }
    }

    fn set_desktop_state(&mut self, state: DesktopState) {
        if crate::record::active() {
            crate::record::event(&format!(
                "desktop volume={:?} muted={}",
                state.volume, state.muted
            ));
        }
        self.provider_off = state
            .capabilities
            .contains(DesktopCapabilities::DISPLAY_POWER)
            .then_some(state.display_off);
        self.follow_screen();
        if self.desktop_state == state && self.pending_desktop_state.is_none() {
            let volume = self.reported_volume(state.volume);
            if self.levels.volume != volume || self.levels.muted != state.muted {
                self.levels.volume = volume;
                self.levels.muted = state.muted;
                self.dirty = true;
            }
            return;
        }
        if !self.input.is_idle() {
            self.pending_desktop_state = Some(state);
            return;
        }
        self.apply_desktop_state(state);
    }

    fn apply_pending_desktop_state(&mut self) {
        if !self.input.is_idle() {
            return;
        }
        let Some(state) = self.pending_desktop_state.take() else {
            return;
        };
        self.apply_desktop_state(state);
    }

    fn apply_desktop_state(&mut self, state: DesktopState) {
        let capabilities = self.hardware_capabilities | desktop_stock_capabilities(state);
        let stock = self.with_row(self.stock.with_capabilities(capabilities));
        self.stock = stock;
        self.input.set_stock(stock);
        self.levels.volume = self.reported_volume(state.volume);
        self.levels.muted = state.muted;
        self.desktop_state = state;
        self.pending_desktop_state = None;
        self.dirty = true;
    }

    fn allocate_request(&mut self, kind: PendingRequest) -> Result<u32, BuiltinRendererError> {
        if self.pending.len() >= MAX_PENDING_REQUESTS {
            return Err(BuiltinRendererError::Protocol);
        }
        let request_id = self.request_ids.next(&self.pending)?;
        self.pending.insert(request_id, kind);
        Ok(request_id)
    }

    fn take_frame_id(&mut self) -> u64 {
        let current = self.next_frame_id;
        self.next_frame_id = self.next_frame_id.wrapping_add(1);
        if self.next_frame_id == 0 {
            self.next_frame_id = 1;
        }
        current
    }
}

const fn wire_step(direction: StepDirection) -> WireStepDirection {
    match direction {
        StepDirection::Down => WireStepDirection::Down,
        StepDirection::Up => WireStepDirection::Up,
    }
}

const fn cancellation_request(request_id: u32) -> Envelope<ClientMessage> {
    Envelope {
        request_id,
        message: ClientMessage::CancelTouchId,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct RequestIds {
    next: u32,
}

impl RequestIds {
    const fn new() -> Self {
        Self { next: 1 }
    }

    fn next(
        &mut self,
        pending: &BTreeMap<u32, PendingRequest>,
    ) -> Result<u32, BuiltinRendererError> {
        for _ in 0..=MAX_PENDING_REQUESTS {
            let candidate = self.next;
            self.next = self.next.wrapping_add(1);
            if self.next == 0 {
                self.next = 1;
            }
            if candidate != 0 && !pending.contains_key(&candidate) {
                return Ok(candidate);
            }
        }
        Err(BuiltinRendererError::Protocol)
    }
}

#[derive(Debug, Eq, PartialEq)]
struct InputOutcome {
    redraw: bool,
    actions: Vec<StockAction>,
    cancel_touch_id: bool,
    /// A new touch on something that's blocked while locked.
    blocked: bool,
}

struct InputInterpreter {
    stock: StockBar,
    touch_id: TouchIdOverlay,
    gestures: GestureEngine,
    fn_pressed: bool,
    fn_taps: FnTaps,
    wait_for_touch_release: bool,
    pressed: Option<StockAction>,
    repeat: Option<RepeatState>,
    suppress_tap: Option<StockAction>,
    slider: Option<SliderTouch>,
    /// Only the locked bar shows (and the F-keys while Fn is held).
    locked: bool,
}

/// A touch on a level slider (controls row): it sets the level under the finger until
/// released; on the volume slider's icon it is a mute button instead.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SliderTouch {
    kind: SliderKind,
    /// Started on the volume icon, and still on it.
    on_icon: bool,
    /// The last level sent.
    level: Option<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct RepeatState {
    action: StockAction,
    next_at: Duration,
    fired: bool,
}

impl InputInterpreter {
    fn new(dimensions: DisplayDimensions, stock: StockBar) -> Result<Self, BuiltinRendererError> {
        let touch_id = TouchIdOverlay::new(dimensions.width(), dimensions.height());
        let drag_distance = (f64::from(dimensions.height()) / 4.0).max(1.0);
        let settings = GestureSettings::new(drag_distance, Duration::MAX, wire::MAX_CONTACTS)
            .map_err(|_| BuiltinRendererError::Gesture)?;
        Ok(Self {
            stock,
            touch_id,
            gestures: GestureEngine::new(settings),
            fn_pressed: false,
            fn_taps: FnTaps::default(),
            wait_for_touch_release: false,
            pressed: None,
            repeat: None,
            suppress_tap: None,
            slider: None,
            locked: false,
        })
    }

    /// True while a touch is moving a slider.
    const fn sliding(&self) -> bool {
        self.slider.is_some()
    }

    /// Handles a frame for the level sliders: a fresh touch on one, or the touch already on
    /// one. `None`: not a slider touch (the normal row handles it).
    fn slider_input(
        &mut self,
        contacts: &[DisplayContact],
        overlay_state: Option<OverlayState>,
    ) -> Option<InputOutcome> {
        let mut actions = Vec::new();
        let level = match (self.slider.as_mut(), contacts.first()) {
            (None, None) => return None,
            (None, Some(contact)) => {
                if self.pressed.is_some()
                    || !self.gestures.is_idle()
                    || self.prompt_covers(*contact, overlay_state)
                    || !matches!(
                        self.layer_under(overlay_state),
                        Layer::Controls | Layer::Locked
                    )
                {
                    return None;
                }
                let (kind, spot) = self.stock.slider_at(*contact)?;
                self.slider = Some(SliderTouch {
                    kind,
                    on_icon: spot == SliderSpot::Icon,
                    level: None,
                });
                match spot {
                    SliderSpot::Icon => None,
                    SliderSpot::Level(level) => Some(level),
                }
            }
            (Some(touch), Some(contact)) if touch.on_icon => {
                touch.on_icon =
                    self.stock.slider_at(*contact) == Some((touch.kind, SliderSpot::Icon));
                None
            }
            (Some(touch), Some(contact)) => {
                Some(self.stock.slider_level_at(touch.kind, contact.x()))
            }
            (Some(touch), None) => {
                if touch.on_icon {
                    actions.push(match touch.kind {
                        SliderKind::Volume => StockAction::ToggleMute,
                        _ => StockAction::ToggleKeyboardBacklight,
                    });
                }
                self.slider = None;
                None
            }
        };
        if let (Some(level), Some(touch)) = (level, self.slider.as_mut())
            && touch.level != Some(level)
        {
            touch.level = Some(level);
            actions.push(StockAction::SetLevel(touch.kind, level));
        }
        Some(InputOutcome {
            redraw: !actions.is_empty(),
            actions,
            cancel_touch_id: false,
            blocked: false,
        })
    }

    #[cfg(test)]
    const fn fn_pressed(&self) -> bool {
        self.fn_pressed
    }

    const fn layer(&self) -> Layer {
        if self.locked {
            if self.fn_pressed {
                Layer::Function
            } else {
                Layer::Locked
            }
        } else if self.fn_taps.row.is_some() {
            Layer::Extras
        } else {
            Layer::from_fn(
                self.fn_pressed || self.fn_taps.stays,
                false,
                self.stock.function_row_first(),
            )
        }
    }

    /// The row a touch lands on. With a prompt on a locked bar, Fn doesn't bring the F-keys.
    const fn layer_under(&self, overlay_state: Option<OverlayState>) -> Layer {
        if self.locked && overlay_state.is_some() {
            Layer::Locked
        } else {
            self.layer()
        }
    }

    /// Whether a Touch ID prompt has this spot: all but Esc, or on a locked bar, only what's
    /// right of the padlock.
    fn prompt_covers(&self, contact: DisplayContact, overlay_state: Option<OverlayState>) -> bool {
        self.touch_id
            .covers_contact(contact, overlay_state, self.fn_pressed)
            && (!self.locked || contact.x() >= f64::from(self.stock.lock_right()))
    }

    const fn pressed(&self) -> Option<StockAction> {
        self.pressed
    }

    fn is_idle(&self) -> bool {
        !self.wait_for_touch_release && self.gestures.is_idle()
    }

    fn set_stock(&mut self, stock: StockBar) {
        debug_assert!(self.is_idle());
        self.stock = stock;
    }

    /// Another row's layout: a touch still down belongs to the old one, and ends here.
    fn switch_stock(&mut self, stock: StockBar) {
        self.cancel_touches();
        self.stock = stock;
    }

    #[cfg(test)]
    fn ingest(
        &mut self,
        frame: &WireInputFrame,
        overlay_state: Option<OverlayState>,
    ) -> Result<InputOutcome, BuiltinRendererError> {
        self.ingest_at(
            frame,
            overlay_state,
            Duration::from_nanos(frame.monotonic_ns),
        )
    }

    // One pass over a frame's contacts; the slider and gesture branches share its state.
    #[allow(clippy::too_many_lines)]
    fn ingest_at(
        &mut self,
        frame: &WireInputFrame,
        overlay_state: Option<OverlayState>,
        now: Duration,
    ) -> Result<InputOutcome, BuiltinRendererError> {
        let mut redraw = self.fn_pressed != frame.fn_pressed;
        // Locked, Fn doesn't choose rows: the one that showed is kept.
        if !self.locked {
            self.fn_taps.observe(
                Duration::from_nanos(frame.monotonic_ns),
                self.fn_pressed,
                frame.fn_pressed,
                frame.contacts.iter().any(|contact| contact.tip),
            );
        }
        if frame.fn_pressed && !self.fn_pressed {
            self.fn_taps.held_from = now;
        }
        self.fn_pressed = frame.fn_pressed;
        let contacts = frame
            .contacts
            .iter()
            .filter(|contact| contact.tip)
            .map(display_contact)
            .collect::<Result<Vec<_>, _>>()?;
        let layer = self.layer_under(overlay_state);
        let under_prompt = overlay_state.is_some()
            && (layer != Layer::Locked
                || self
                    .slider
                    .is_some_and(|touch| touch.kind == SliderKind::Volume));
        if under_prompt || !matches!(layer, Layer::Controls | Layer::Locked) {
            self.slider = None;
        }
        if let Some(mut outcome) = self.slider_input(&contacts, overlay_state) {
            // Keep the gesture engine in step, but the slider takes the touch.
            self.gestures
                .ingest_frame(Duration::from_nanos(frame.monotonic_ns), &contacts)
                .map_err(|_| BuiltinRendererError::Gesture)?;
            outcome.redraw |= redraw;
            return Ok(outcome);
        }
        let pressed = contacts
            .first()
            .filter(|contact| !self.prompt_covers(**contact, overlay_state))
            .and_then(|contact| self.stock.action_at(*contact, layer));
        redraw |= self.pressed != pressed;
        if self.pressed != pressed {
            if pressed.is_none()
                && let Some(repeat) = self.repeat
                && repeat.fired
            {
                self.suppress_tap = Some(repeat.action);
            }
            self.repeat = pressed
                .filter(|action| repeatable(*action))
                .map(|action| RepeatState {
                    action,
                    next_at: now.saturating_add(HOLD_REPEAT_DELAY),
                    fired: false,
                });
        }
        self.pressed = pressed;
        let gestures = self
            .gestures
            .ingest_frame(Duration::from_nanos(frame.monotonic_ns), &contacts)
            .map_err(|_| BuiltinRendererError::Gesture)?;
        let mut actions = Vec::new();
        let mut cancel_touch_id = false;
        let mut blocked = false;
        for gesture in gestures {
            if matches!(
                gesture,
                crate::gesture::Gesture::DragStart(_) | crate::gesture::Gesture::Drag { .. }
            ) {
                self.repeat = None;
                self.suppress_tap = None;
            }
            let cancels =
                self.touch_id
                    .cancellation_for_gesture(gesture, overlay_state, self.fn_pressed);
            if overlay_state.is_some() && matches!(gesture, crate::gesture::Gesture::Press(_)) {
                emit(Record::new(
                    Component::Renderer,
                    Stage::OverlayPress,
                    if cancels { Outcome::Ok } else { Outcome::Error },
                    None,
                ));
            }
            if cancels {
                cancel_touch_id = true;
                continue;
            }
            if let crate::gesture::Gesture::Press(contact) = gesture {
                blocked |= layer == Layer::Locked
                    && !self.prompt_covers(contact, overlay_state)
                    && self.stock.action_at(contact, Layer::Locked).is_none();
            }
            if let crate::gesture::Gesture::Tap(contact) = gesture
                && self.prompt_covers(contact, overlay_state)
            {
                continue;
            }
            let Some(action) = self.stock.action_for_gesture(gesture, layer) else {
                continue;
            };
            if self.suppress_tap == Some(action) {
                self.suppress_tap = None;
                continue;
            }
            if !actions.contains(&action) {
                actions.push(action);
            }
        }
        Ok(InputOutcome {
            redraw,
            actions,
            cancel_touch_id,
            blocked,
        })
    }

    fn take_repeat(&mut self, now: Duration) -> Option<StockAction> {
        let repeat = self.repeat.as_mut()?;
        if now < repeat.next_at || self.pressed != Some(repeat.action) {
            return None;
        }
        repeat.fired = true;
        repeat.next_at = now.saturating_add(HOLD_REPEAT_INTERVAL);
        Some(repeat.action)
    }

    fn cancel_repeat(&mut self) {
        self.repeat = None;
        self.suppress_tap = None;
    }

    /// Locks or unlocks the bar. A touch or a tap of Fn begun before doesn't count after.
    fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
        self.cancel_touches();
        if locked && self.fn_pressed {
            // Its release goes unseen, so it's as if it came now.
            self.fn_taps.go_back();
        }
        self.fn_taps.forget_taps();
    }

    fn cancel_touches(&mut self) {
        self.slider = None;
        self.wait_for_touch_release |= !self.gestures.is_idle();
        self.gestures.cancel_all();
        self.pressed = None;
        self.cancel_repeat();
    }
}

/// Recognises Fn taps, using the hardware's input timestamps: a double-tap shows the extras
/// row (or the one `double_tap` names), and holding it the menu, which stays.
/// One tap goes up from a subrow, and leaves any other row. Held for the F-keys, it goes back
/// to the row it was pressed on, or with `hold_stays`, held by itself, its row stays until a tap.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[allow(clippy::struct_excessive_bools, reason = "independent facts")]
struct FnTaps {
    pressed_at: Duration,
    touched: bool,
    tap_released_at: Option<Duration>,
    /// Quick untouched taps in a row, up to the last release.
    taps: u8,
    /// Taps chained before the current press: 1 = double-tap.
    taps_before_press: u8,
    /// The row of extras that shows: it stays after a double-tap until the next Fn tap.
    row: Option<usize>,
    /// The row that showed before the latest first tap, or before what [`Self::stays`].
    left: Option<usize>,
    /// Fn, held by itself and let go, keeps the row it shows (the `fn_hold` setting).
    hold_stays: bool,
    /// The row that shows while Fn is held shows without it.
    stays: bool,
    /// The current press ended something else, such as the About page.
    used: bool,
    /// The row that a double-tap shows.
    double_tap: usize,
    /// For each row and subrow, the row it's a subrow of.
    parents: Vec<Option<usize>>,
    /// The row that's a menu of the others, if there is one.
    menu: Option<usize>,
    /// When the current press began, in session time (see [`FnTaps::hold`]).
    held_from: Duration,
}

impl FnTaps {
    /// Forgets the taps so far, but not the row.
    fn forget_taps(&mut self) {
        self.touched = true;
        self.tap_released_at = None;
        self.taps = 0;
        self.taps_before_press = 0;
        if !self.stays {
            self.left = None;
        }
    }

    /// Back to the row that Fn was pressed on, unless another shows by now.
    fn go_back(&mut self) {
        if self.row.is_none() && !self.stays {
            self.row = self.left;
        }
    }

    /// The row that `row` is a subrow of.
    fn parent(&self, row: usize) -> Option<usize> {
        self.parents.get(row).copied().flatten()
    }

    /// Called often, at session time `now`: shows the menu once the second press of a
    /// double-tap has been held for [`FN_MENU_HOLD`] with no finger on the bar. It stays, as
    /// any row does, until a name is tapped or Fn is pressed. True if the row changed.
    fn hold(&mut self, now: Duration, pressed: bool, touching: bool) -> bool {
        let held = pressed
            && !self.touched
            && !touching
            && self.taps_before_press % 2 == 1
            && now.saturating_sub(self.held_from) >= FN_MENU_HOLD;
        // Once in a press, so a name tapped while Fn is still down keeps its row.
        if self.menu.is_none() || !held {
            return false;
        }
        self.taps_before_press = 0;
        self.row = self.menu;
        true
    }

    /// `at`: the input's hardware timestamp.
    fn observe(&mut self, at: Duration, was_pressed: bool, pressed: bool, touching: bool) {
        match (was_pressed, pressed) {
            (false, true) => {
                let chained = self
                    .tap_released_at
                    .is_some_and(|released| at.saturating_sub(released) <= FN_DOUBLE_TAP_GAP);
                self.taps_before_press = if chained { self.taps } else { 0 };
                // Every second tap of a quick series completes a double-tap.
                if self.taps_before_press % 2 == 1 {
                    self.row = Some(self.double_tap);
                    self.stays = false;
                } else if !self.stays {
                    self.left = self.row.take();
                }
                self.used = false;
                self.tap_released_at = None;
                self.pressed_at = at;
                self.touched = touching;
            }
            (true, true) => self.touched |= touching,
            (true, false) => {
                let held = at.saturating_sub(self.pressed_at);
                let was_tap = !self.touched && held <= FN_TAP_MAX;
                self.taps = if was_tap {
                    self.taps_before_press.saturating_add(1)
                } else {
                    0
                };
                if !was_tap {
                    self.stays |= self.hold_stays
                        && self.row.is_none()
                        && !self.touched
                        && !self.used
                        && held >= FN_STAY_HOLD;
                    self.go_back();
                } else if self.stays {
                    if !self.used {
                        self.stays = false;
                        self.go_back();
                    }
                } else if self.taps == 1 && self.row.is_none() {
                    // One tap in a subrow goes up to its row, and another leaves that.
                    self.row = self.left.and_then(|left| self.parent(left));
                }
                self.tap_released_at = was_tap.then_some(at);
                self.taps_before_press = 0;
            }
            (false, false) => {}
        }
    }
}

const fn repeatable(action: StockAction) -> bool {
    matches!(
        action,
        StockAction::StepDisplayBrightness(_)
            | StockAction::StepKeyboardBacklight(_)
            | StockAction::StepVolume(_)
    )
}

fn display_contact(contact: &InputContact) -> Result<DisplayContact, BuiltinRendererError> {
    DisplayContact::new(
        u32::from(contact.id),
        f64::from(contact.x),
        f64::from(contact.y),
    )
    .map_err(|_| BuiltinRendererError::Gesture)
}

const fn action_key(action: StockAction) -> Option<KeyCode> {
    Some(match action {
        StockAction::Escape => KeyCode::Escape,
        StockAction::Function(FunctionKey::F1) => KeyCode::F1,
        StockAction::Function(FunctionKey::F2) => KeyCode::F2,
        StockAction::Function(FunctionKey::F3) => KeyCode::F3,
        StockAction::Function(FunctionKey::F4) => KeyCode::F4,
        StockAction::Function(FunctionKey::F5) => KeyCode::F5,
        StockAction::Function(FunctionKey::F6) => KeyCode::F6,
        StockAction::Function(FunctionKey::F7) => KeyCode::F7,
        StockAction::Function(FunctionKey::F8) => KeyCode::F8,
        StockAction::Function(FunctionKey::F9) => KeyCode::F9,
        StockAction::Function(FunctionKey::F10) => KeyCode::F10,
        StockAction::Function(FunctionKey::F11) => KeyCode::F11,
        StockAction::Function(FunctionKey::F12) => KeyCode::F12,
        StockAction::StepDisplayBrightness(_)
        | StockAction::StepKeyboardBacklight(_)
        | StockAction::ToggleMute
        | StockAction::ToggleKeyboardBacklight
        | StockAction::StepVolume(_)
        | StockAction::MediaPrevious
        | StockAction::MediaPlayPause
        | StockAction::MediaNext
        | StockAction::Extra(_)
        | StockAction::Back
        | StockAction::About
        | StockAction::AddRows
        | StockAction::SetLevel(..) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    use crate::config::{RowConfig, RowSettings};

    mod display_power;
    mod locked;

    fn dimensions() -> DisplayDimensions {
        DisplayDimensions::new(130, 20).expect("valid synthetic dimensions")
    }

    fn session() -> RendererSession {
        RendererSession::new(
            dimensions(),
            RequestIds { next: 2 },
            StockCapabilities::default(),
        )
        .expect("renderer session")
    }

    fn new_interpreter() -> InputInterpreter {
        let dimensions = dimensions();
        let stock = StockBar::new(
            dimensions.width(),
            dimensions.height(),
            StockCapabilities::default(),
        )
        .unwrap();
        InputInterpreter::new(dimensions, stock).expect("input interpreter")
    }

    fn inert_connection() -> HardwareConnection {
        let (connection, _peer) = UnixStream::pair().expect("synthetic descriptor pair");
        HardwareConnection::new(OwnedFd::from(connection))
    }

    /// `function_row`: whether the frame should show Esc + F1–F12. With the default
    /// `default_row` that is Fn held; upstream's tests are written by row.
    fn input(monotonic_ns: u64, function_row: bool, contacts: Vec<InputContact>) -> WireInputFrame {
        raw_input(monotonic_ns, function_row, contacts)
    }

    fn raw_input(
        monotonic_ns: u64,
        fn_pressed: bool,
        contacts: Vec<InputContact>,
    ) -> WireInputFrame {
        WireInputFrame {
            monotonic_ns,
            fn_pressed,
            contacts,
        }
    }

    fn contact(id: u8, x: u32, y: u32) -> InputContact {
        InputContact {
            id,
            tip: true,
            in_range: true,
            x,
            y,
        }
    }

    #[test]
    fn a_chosen_side_survives_a_desktop_change() {
        let (config, problems) = Config::parse("[[extras]]\nicon = \"cpu\"\nside = \"left\"\n");
        assert!(problems.is_empty(), "{problems:?}");
        let mut session = RendererSession::new(
            DisplayDimensions::new(2_170, 60).unwrap(),
            RequestIds::new(),
            StockCapabilities::default(),
        )
        .unwrap();
        session.set_rows(
            &[("main".to_owned(), Extras::start("main", config.extras))],
            false,
        );
        let chosen = session.stock.extra_bounds(0).unwrap();
        session.apply_desktop_state(DesktopState::default());
        assert_eq!(session.stock.extra_bounds(0), Some(chosen));
    }

    #[test]
    fn crashes_restart_three_times_in_half_an_hour() {
        let mut crashes = String::new();
        for now in [1000, 1010, 1020] {
            crashes = crashes_with(&crashes, now).unwrap();
        }
        assert_eq!(crashes, "1000,1010,1020");
        assert_eq!(crashes_with(&crashes, 1030), None);
        // The first one no longer counts.
        assert_eq!(
            crashes_with(&crashes, 1000 + CRASH_WINDOW).as_deref(),
            Some("1010,1020,2800")
        );
        assert_eq!(crashes_with("junk", 5).as_deref(), Some("5"));
    }

    #[test]
    fn a_touch_skips_the_intro_without_pressing_anything() {
        let mut session = session();
        session.intro = Some(Intro::new(130, 20));
        let outcome = session
            .observe_input(input(1, false, vec![contact(1, 10, 10)]))
            .unwrap();
        assert!(session.intro.is_none());
        assert!(outcome.actions.is_empty());
        assert!(session.input.wait_for_touch_release);
        session.observe_input(input(2, false, Vec::new())).unwrap();
        assert!(!session.input.wait_for_touch_release);
    }

    #[test]
    fn the_intro_draws_into_a_spare_while_the_primary_buffer_is_in_flight() {
        let mut session = session();
        session.spares.push(SpareBuffer {
            id: 2,
            frame: RendererFrame::new(session.byte_length).unwrap(),
            registered: true,
            in_flight: None,
        });
        session.in_flight = Some(InFlightFrame {
            frame_id: 1,
            acknowledged: true,
        });
        // The stock bar never uses the spare.
        assert_eq!(session.free_slot(), None);
        session.intro = Some(Intro::new(130, 20));
        // Not before a stock frame exists to draw over.
        assert_eq!(session.free_slot(), None);
        session.intro_base = vec![0; 130 * 20 * 4];
        assert_eq!(session.free_slot(), Some(BufferSlot::Spare(0)));
        session.stop_intro("stopped (test)");
        assert_eq!(session.free_slot(), None);
    }

    #[test]
    fn fn_skips_the_intro() {
        let mut session = session();
        session.intro = Some(Intro::new(130, 20));
        session
            .observe_input(raw_input(1, true, Vec::new()))
            .unwrap();
        assert!(session.intro.is_none());
    }

    #[test]
    fn the_intro_ends_by_itself() {
        let mut session = session();
        let mut intro = Intro::new(130, 20);
        intro.draw(&mut vec![0; 130 * 20 * 4], Duration::ZERO);
        session.intro = Some(intro);
        session
            .advance(Duration::from_millis(100), &inert_connection(), None)
            .unwrap();
        assert!(session.intro.is_some());
        session
            .advance(crate::intro::DURATION, &inert_connection(), None)
            .unwrap();
        assert!(session.intro.is_none());
    }

    #[test]
    fn hello_requires_render_input_keys_and_touch_id_cancellation() {
        let encoded = wire::encode_client(
            &Envelope {
                request_id: 1,
                message: ClientMessage::Hello(Hello {
                    minor: wire::PROTOCOL_MINOR,
                    required_features: FeatureBits::INITIAL_SERVICE
                        | FeatureBits::TOUCH_ID_CANCELLATION,
                }),
            },
            None,
        )
        .expect("encode hello");
        let decoded = wire::decode_client(&encoded, AncillaryMetadata::default(), None)
            .expect("decode hello");
        let ClientMessage::Hello(hello) = decoded.message else {
            panic!("hello message expected");
        };
        assert_eq!(hello.required_features.bits(), 0x27);
    }

    #[test]
    fn feature_negotiation_keeps_the_first_complete_connection() {
        let base = FeatureBits::INITIAL_SERVICE | FeatureBits::TOUCH_ID_CANCELLATION;
        let all = base | FeatureBits::DISPLAY_BRIGHTNESS | FeatureBits::KEYBOARD_BACKLIGHT;
        let mut calls = Vec::new();

        let accepted = negotiate_default_features_with(|required| {
            calls.push(required);
            Ok::<_, ()>(Some(required))
        })
        .expect("feature probe succeeds");

        assert_eq!(accepted, Some(all));
        assert_eq!(calls, [all]);
    }

    #[test]
    fn feature_negotiation_discovers_optional_controls_independently() {
        let base = FeatureBits::INITIAL_SERVICE | FeatureBits::TOUCH_ID_CANCELLATION;
        let display = FeatureBits::DISPLAY_BRIGHTNESS;
        let keyboard = FeatureBits::KEYBOARD_BACKLIGHT;
        let supported = base | display;
        let mut calls = Vec::new();

        let accepted = negotiate_default_features_with(|required| {
            calls.push(required);
            Ok::<_, ()>(supported.contains(required).then_some(required))
        })
        .expect("feature probes succeed");

        assert_eq!(accepted, Some(supported));
        assert_eq!(
            calls,
            [
                base | display | keyboard,
                base | display,
                base | keyboard,
                supported
            ]
        );
    }

    #[test]
    fn feature_negotiation_rejects_a_service_missing_the_base_contract() {
        let base = FeatureBits::INITIAL_SERVICE | FeatureBits::TOUCH_ID_CANCELLATION;
        let display = FeatureBits::DISPLAY_BRIGHTNESS;
        let keyboard = FeatureBits::KEYBOARD_BACKLIGHT;
        let mut calls = Vec::new();

        let accepted = negotiate_default_features_with(|required| {
            calls.push(required);
            Ok::<_, ()>(None::<FeatureBits>)
        })
        .expect("unsupported probes are valid responses");

        assert_eq!(accepted, None);
        assert_eq!(
            calls,
            [
                base | display | keyboard,
                base | display,
                base | keyboard,
                base
            ]
        );
    }

    #[test]
    fn negotiated_root_features_enable_only_matching_surface_controls() {
        let base = FeatureBits::INITIAL_SERVICE | FeatureBits::TOUCH_ID_CANCELLATION;
        assert_eq!(stock_capabilities(base, 1), StockCapabilities::default());
        assert_eq!(
            stock_capabilities(base | FeatureBits::DISPLAY_BRIGHTNESS, 1),
            StockCapabilities::DISPLAY_BRIGHTNESS
        );
        assert_eq!(
            stock_capabilities(base | FeatureBits::KEYBOARD_BACKLIGHT, 1),
            StockCapabilities::KEYBOARD_BACKLIGHT
        );
        assert_eq!(
            stock_capabilities(
                base | FeatureBits::DISPLAY_BRIGHTNESS | FeatureBits::KEYBOARD_BACKLIGHT,
                0
            ),
            StockCapabilities::default()
        );
    }

    #[test]
    fn provider_state_changes_only_provider_controls_and_levels() {
        let mut session = RendererSession::new(
            dimensions(),
            RequestIds { next: 2 },
            StockCapabilities::DISPLAY_BRIGHTNESS,
        )
        .expect("renderer session");
        let state = DesktopState {
            capabilities: DesktopCapabilities::AUDIO | DesktopCapabilities::MEDIA,
            volume: Some(61),
            muted: true,
            display_off: false,
        };
        session.set_desktop_state(state);
        assert_eq!(session.desktop_state, state);
        assert_eq!(session.levels.volume, Some(61));
        assert!(session.levels.muted);
        assert_eq!(
            session.stock,
            StockBar::new(
                dimensions().width(),
                dimensions().height(),
                StockCapabilities::DISPLAY_BRIGHTNESS
                    | StockCapabilities::AUDIO
                    | StockCapabilities::MEDIA,
            )
            .unwrap()
        );

        session.set_desktop_state(DesktopState::default());
        assert_eq!(session.levels.volume, None);
        assert!(!session.levels.muted);
        assert_eq!(
            session.stock,
            StockBar::new(
                dimensions().width(),
                dimensions().height(),
                StockCapabilities::DISPLAY_BRIGHTNESS,
            )
            .unwrap()
        );
    }

    #[test]
    fn unchanged_provider_state_corrects_optimistic_audio_levels() {
        let mut session = session();
        let state = DesktopState {
            capabilities: DesktopCapabilities::AUDIO,
            volume: Some(42),
            muted: false,
            display_off: false,
        };
        session.set_desktop_state(state);
        session.levels.volume = Some(87);
        session.levels.muted = true;
        session.dirty = false;

        session.set_desktop_state(state);

        assert_eq!(session.desktop_state, state);
        assert_eq!(session.levels.volume, Some(42));
        assert!(!session.levels.muted);
        assert!(session.dirty);
    }

    #[test]
    fn provider_layout_change_waits_for_active_touch_to_end() {
        let mut session = session();
        session
            .input
            .ingest(&input(1, false, vec![contact(1, 60, 10)]), None)
            .expect("start active touch");
        let state = DesktopState {
            capabilities: DesktopCapabilities::AUDIO,
            volume: Some(50),
            muted: false,
            display_off: false,
        };
        session.set_desktop_state(state);
        assert_eq!(session.desktop_state, DesktopState::default());
        assert_eq!(session.pending_desktop_state, Some(state));

        session
            .input
            .ingest(&input(2, false, Vec::new()), None)
            .expect("finish active touch");
        session.apply_pending_desktop_state();
        assert_eq!(session.desktop_state, state);
        assert_eq!(session.pending_desktop_state, None);
    }

    #[test]
    fn brightness_steps_map_to_typed_wire_directions() {
        assert_eq!(wire_step(StepDirection::Down), WireStepDirection::Down);
        assert_eq!(wire_step(StepDirection::Up), WireStepDirection::Up);
    }

    #[test]
    fn reconnect_backoff_doubles_and_stays_capped() {
        let mut delay = INITIAL_RECONNECT_DELAY;
        let expected = [100, 200, 400, 800, 1_600, 2_000, 2_000];
        for expected_millis in expected {
            delay = next_reconnect_delay(delay);
            assert_eq!(delay, Duration::from_millis(expected_millis));
        }
    }

    #[test]
    fn production_session_renders_initial_escape_and_fn_redraw() {
        let mut session = session();
        assert_eq!(session.stride, 520);
        assert_eq!(session.byte_length, 10_400);
        assert_eq!(session.frame.as_mut_slice().len(), 10_400);
        session.render().expect("render initial Escape frame");
        let initial = session.frame.as_mut_slice().to_vec();
        assert!(initial.iter().any(|byte| *byte != 0));

        session
            .input
            .ingest(&raw_input(1, true, Vec::new()), None)
            .expect("accept Fn transition");
        session.render().expect("render controls row");
        assert_ne!(session.frame.as_mut_slice(), initial);
    }

    #[test]
    fn cosmetic_overlay_transitions_dirty_and_change_the_frame_only_on_state_change() {
        let mut session = session();
        session.render().expect("render stock frame");
        let stock = session.frame.as_mut_slice().to_vec();
        session.dirty = false;

        session.set_overlay(Some(OverlayState::Enrollment), Some(0));
        assert!(session.dirty);
        session.advance_overlay_fade(OVERLAY_FADE_DURATION);
        session.render().expect("render enrollment overlay");
        let enrollment = session.frame.as_mut_slice().to_vec();
        assert_ne!(enrollment, stock);

        session.dirty = false;
        session.set_overlay(Some(OverlayState::Enrollment), Some(0));
        assert!(!session.dirty);
        session.set_overlay(Some(OverlayState::Success), None);
        assert!(session.dirty);
        session.render().expect("render success overlay");
        assert_ne!(session.frame.as_mut_slice(), enrollment);

        session.dirty = false;
        session.now = OVERLAY_FADE_DURATION;
        session.set_overlay(None, None);
        assert!(session.dirty);
        session.advance_overlay_fade(OVERLAY_FADE_DURATION.saturating_mul(2));
        session.render().expect("remove cosmetic overlay");
        assert_eq!(session.frame.as_mut_slice(), stock);
    }

    #[test]
    fn enrollment_progress_animates_to_each_bounded_target() {
        let mut session = session();
        session.set_overlay(Some(OverlayState::Enrollment), Some(0));
        session.advance_overlay_fade(OVERLAY_FADE_DURATION);
        session.render().expect("render empty progress");
        let empty = session.frame.as_mut_slice().to_vec();

        session.dirty = false;
        session.now = OVERLAY_FADE_DURATION;
        session.set_overlay(Some(OverlayState::Enrollment), Some(60));
        assert!(session.dirty);
        session
            .advance_enrollment_progress(OVERLAY_FADE_DURATION + ENROLLMENT_PROGRESS_DURATION / 2);
        assert!((1..600).contains(&session.enrollment_progress_visual));
        session.render().expect("render partial progress");
        assert_ne!(session.frame.as_mut_slice(), empty);

        session.advance_enrollment_progress(OVERLAY_FADE_DURATION + ENROLLMENT_PROGRESS_DURATION);
        assert_eq!(session.enrollment_progress_visual, 600);
    }

    #[test]
    fn overlay_crossfade_cancels_hidden_control_repeats() {
        let mut session = RendererSession::new(
            dimensions(),
            RequestIds { next: 2 },
            StockCapabilities::DISPLAY_BRIGHTNESS,
        )
        .expect("renderer session");
        session.input.repeat = Some(RepeatState {
            action: StockAction::StepDisplayBrightness(StepDirection::Down),
            next_at: HOLD_REPEAT_DELAY,
            fired: false,
        });
        session.input.pressed = Some(StockAction::StepDisplayBrightness(StepDirection::Down));

        session.set_overlay(Some(OverlayState::Authenticate), None);
        assert_eq!(session.input.repeat, None);
        session.advance_overlay_fade(OVERLAY_FADE_DURATION / 2);
        assert!(session.overlay_opacity > 0 && session.overlay_opacity < u8::MAX);
        session.advance_overlay_fade(OVERLAY_FADE_DURATION);
        assert_eq!(session.overlay_opacity, u8::MAX);

        session.render().expect("render opaque overlay");
        let hidden_control_offset = 20 * 4;
        assert_eq!(
            &session.frame.as_mut_slice()[hidden_control_offset..hidden_control_offset + 4],
            &[0, 0, 0, 0]
        );

        session.now = OVERLAY_FADE_DURATION;
        session.set_overlay(None, None);
        session.advance_overlay_fade(OVERLAY_FADE_DURATION + OVERLAY_FADE_DURATION / 2);
        assert!(session.overlay_opacity > 0 && session.overlay_opacity < u8::MAX);
        session.advance_overlay_fade(OVERLAY_FADE_DURATION.saturating_mul(2));
        assert_eq!(session.overlay_opacity, 0);
        assert_eq!(session.overlay_visual_state, None);
    }

    #[test]
    fn an_idle_wait_ends_with_a_message_the_timeout_or_a_hangup() {
        let (renderer, hardware) =
            t1_platform::seqpacket::pair_for_test().expect("local hardware protocol socket pair");
        let mut connection = HardwareConnection::new(renderer);
        let long = Duration::from_secs(20);
        let short = Duration::from_millis(20);
        let started = Instant::now();
        let nothing = connection.wait_for_service(Some(dimensions()), short);
        assert!(matches!(nothing, Ok(None)));
        assert!(started.elapsed() >= Duration::from_millis(15));

        // Two packets sent together stay two messages, and end the wait early.
        let client = SeqPacketClient::new(hardware.as_fd());
        for timestamp in [1, 2] {
            let frame = wire::encode_service(
                &Envelope {
                    request_id: 0,
                    message: ServiceMessage::InputFrame(input(timestamp, false, Vec::new())),
                },
                Some(dimensions()),
            )
            .expect("encode input frame");
            client.send(&frame).expect("deliver input frame");
        }
        for timestamp in [1, 2] {
            let envelope = connection
                .wait_for_service(Some(dimensions()), long)
                .expect("wait")
                .expect("a message");
            let ServiceMessage::InputFrame(frame) = envelope.message else {
                panic!("not an input frame");
            };
            assert_eq!(frame.monotonic_ns, timestamp);
        }
        // Looking without waiting still doesn't wait.
        let nothing = connection.try_receive_service(Some(dimensions()));
        assert!(matches!(nothing, Ok(None)));

        drop(hardware);
        let gone = connection.wait_for_service(Some(dimensions()), long);
        assert!(matches!(gone, Err(BuiltinRendererError::Transport)));
        assert!(started.elapsed() < long);
    }

    #[test]
    fn only_a_still_untouched_bar_is_idle() {
        let mut session = session();
        assert!(!session.is_idle(), "the first frame isn't drawn yet");
        session.dirty = false;
        assert!(session.is_idle());

        session.input.fn_pressed = true;
        assert!(!session.is_idle(), "Fn is held");
        session.input.fn_pressed = false;
        assert!(session.is_idle());

        session.set_overlay(Some(OverlayState::Authenticate), None);
        session.dirty = false;
        assert!(!session.is_idle(), "the Touch ID prompt is fading in");
        session.overlay_opacity = session.overlay_target_opacity;
        assert!(session.is_idle());
        session.set_overlay(None, None);
        session.overlay_opacity = session.overlay_target_opacity;
        session.dirty = false;

        session
            .input
            .ingest(&input(1, false, vec![contact(1, 60, 10)]), None)
            .expect("press");
        assert!(!session.is_idle(), "a finger is down");
    }

    #[test]
    fn input_socket_routes_one_cancel_and_consumes_ack_without_release_repeat() {
        let (renderer, hardware) =
            t1_platform::seqpacket::pair_for_test().expect("local hardware protocol socket pair");
        let mut connection = HardwareConnection::new(renderer);
        let hardware = SeqPacketClient::new(hardware.as_fd());
        let mut session = session();
        session.set_overlay(Some(OverlayState::Authenticate), None);
        let mut packet = vec![0; MAX_PACKET_LENGTH];

        for (timestamp, contacts) in [
            (1, vec![contact(1, 60, 10)]),
            (2, vec![contact(1, 60, 10)]),
            (3, Vec::new()),
        ] {
            let frame = wire::encode_service(
                &Envelope {
                    request_id: 0,
                    message: ServiceMessage::InputFrame(input(timestamp, false, contacts)),
                },
                Some(dimensions()),
            )
            .expect("encode input frame");
            hardware.send(&frame).expect("deliver input frame");
            let frame = connection
                .receive_service(Some(dimensions()))
                .expect("receive input frame");
            session.handle(frame, &connection).expect("dispatch input");

            if timestamp != 1 {
                assert_eq!(
                    hardware.receive(&mut packet),
                    Err(SeqPacketError::WouldBlock)
                );
                assert!(session.pending.is_empty());
                continue;
            }
            let length = hardware.receive(&mut packet).expect("receive cancellation");
            let request = wire::decode_client(
                &packet[..length],
                AncillaryMetadata::default(),
                Some(dimensions()),
            )
            .expect("decode cancellation");
            assert!(matches!(request.message, ClientMessage::CancelTouchId));
            assert_eq!(session.pending.len(), 1);
            let ack = wire::encode_service(
                &Envelope {
                    request_id: request.request_id,
                    message: ServiceMessage::Ack,
                },
                Some(dimensions()),
            )
            .expect("encode acknowledgement");
            hardware.send(&ack).expect("deliver acknowledgement");
            let ack = connection
                .receive_service(Some(dimensions()))
                .expect("receive acknowledgement");
            session
                .handle(ack, &connection)
                .expect("consume acknowledgement");
            assert!(session.pending.is_empty());
            assert_eq!(session.overlay_state, Some(OverlayState::Authenticate));
        }
    }

    #[test]
    fn cancellation_request_is_typed_and_ack_is_cosmetic_neutral() {
        let mut session = session();
        session.set_overlay(Some(OverlayState::Authenticate), None);
        let request = cancellation_request(71);
        let packet =
            wire::encode_client(&request, Some(dimensions())).expect("encode typed cancellation");
        let request =
            wire::decode_client(&packet, AncillaryMetadata::default(), Some(dimensions()))
                .expect("decode typed cancellation");
        assert!(matches!(request.message, ClientMessage::CancelTouchId));

        let connection = inert_connection();
        session
            .pending
            .insert(request.request_id, PendingRequest::CancelTouchId);
        session
            .handle(
                Envelope {
                    request_id: request.request_id,
                    message: ServiceMessage::Ack,
                },
                &connection,
            )
            .expect("cancellation delivery acknowledgement");
        assert_eq!(session.overlay_state, Some(OverlayState::Authenticate));
        assert!(!session.pending.contains_key(&request.request_id));
    }

    #[test]
    fn submit_ack_release_and_typed_error_complete_owned_state() {
        let mut session = session();
        let connection = inert_connection();
        session.pending.insert(
            7,
            PendingRequest::Submit {
                frame_id: FIRST_FRAME_ID,
            },
        );
        session.in_flight = Some(InFlightFrame {
            frame_id: FIRST_FRAME_ID,
            acknowledged: false,
        });
        session.dirty = false;

        session
            .handle(
                Envelope {
                    request_id: 7,
                    message: ServiceMessage::Ack,
                },
                &connection,
            )
            .expect("accept matching submit Ack");
        assert_eq!(
            session.in_flight,
            Some(InFlightFrame {
                frame_id: FIRST_FRAME_ID,
                acknowledged: true,
            })
        );
        session
            .handle(
                Envelope {
                    request_id: 0,
                    message: ServiceMessage::FrameReleased(wire::FrameReleased {
                        buffer_id: BUFFER_ID,
                        frame_id: FIRST_FRAME_ID,
                    }),
                },
                &connection,
            )
            .expect("accept matching frame release");
        assert_eq!(session.in_flight, None);

        session.pending.insert(8, PendingRequest::TapKeys);
        session
            .handle(
                Envelope {
                    request_id: 8,
                    message: ServiceMessage::Error(ErrorCode::ActionDenied),
                },
                &connection,
            )
            .expect("consume typed key rejection without reconnecting");
        assert!(!session.pending.contains_key(&8));

        session.overlay_state = Some(OverlayState::Retry);
        session.pending.insert(10, PendingRequest::CancelTouchId);
        session
            .handle(
                Envelope {
                    request_id: 10,
                    message: ServiceMessage::Error(ErrorCode::ActionDenied),
                },
                &connection,
            )
            .expect("consume typed cancellation rejection without reconnecting");
        assert!(!session.pending.contains_key(&10));
        assert_eq!(session.overlay_state, Some(OverlayState::Retry));

        session.pending.insert(9, PendingRequest::Register);
        assert_eq!(
            session.handle(
                Envelope {
                    request_id: 9,
                    message: ServiceMessage::Error(ErrorCode::InvalidBuffer),
                },
                &connection,
            ),
            Err(BuiltinRendererError::ServiceRejected)
        );
    }

    #[test]
    fn mismatched_release_is_a_hard_protocol_failure() {
        let mut session = session();
        let connection = inert_connection();
        session.in_flight = Some(InFlightFrame {
            frame_id: 4,
            acknowledged: true,
        });

        assert_eq!(
            session.handle(
                Envelope {
                    request_id: 0,
                    message: ServiceMessage::FrameReleased(wire::FrameReleased {
                        buffer_id: BUFFER_ID,
                        frame_id: 5,
                    }),
                },
                &connection,
            ),
            Err(BuiltinRendererError::Protocol)
        );
    }

    #[test]
    fn fn_transition_redraws_and_completed_tap_maps_to_typed_function_key() {
        let mut interpreter = new_interpreter();
        assert_eq!(
            interpreter
                .ingest(&raw_input(1, true, Vec::new()), None)
                .expect("Fn transition"),
            InputOutcome {
                redraw: true,
                actions: Vec::new(),
                cancel_touch_id: false,
                blocked: false,
            }
        );
        assert!(interpreter.fn_pressed());
        assert_eq!(
            interpreter
                .ingest(&input(2, true, vec![contact(4, 15, 8)]), None)
                .expect("function press")
                .actions,
            []
        );
        assert_eq!(
            interpreter
                .ingest(&input(3, true, Vec::new()), None)
                .expect("function release")
                .actions,
            [StockAction::Function(FunctionKey::F1)]
        );
    }

    #[test]
    fn double_tap_fn_shows_extras_until_the_next_press() {
        const MS: u64 = 1_000_000;
        let fn_sequence = |presses: &[(u64, bool, bool)]| {
            let mut interpreter = new_interpreter();
            for &(at, fn_pressed, touching) in presses {
                let contacts = if touching {
                    vec![contact(1, 1_000, 30)]
                } else {
                    Vec::new()
                };
                interpreter
                    .ingest(&raw_input(at * MS, fn_pressed, contacts), None)
                    .expect("fn frame");
            }
            interpreter.layer()
        };
        // Tap, then press again quickly.
        let quick = [(10, true, false), (100, false, false), (250, true, false)];
        assert_eq!(fn_sequence(&quick), Layer::Extras);
        // The row stays after the second release. Fn held shows the F-keys, and then the row
        // again; a tap leaves it.
        let mut released = quick.to_vec();
        released.push((900, false, false));
        assert_eq!(fn_sequence(&released), Layer::Extras);
        released.push((2_000, true, false));
        assert_eq!(fn_sequence(&released), Layer::from_fn(true, false, false));
        let mut tapped = released.clone();
        released.push((2_500, false, false));
        assert_eq!(fn_sequence(&released), Layer::Extras);
        tapped.push((2_100, false, false));
        assert_eq!(fn_sequence(&tapped), Layer::from_fn(false, false, false));
        // Too slow between taps, first press too long, or the first press used the bar.
        assert_eq!(
            fn_sequence(&[(10, true, false), (100, false, false), (600, true, false)]),
            Layer::from_fn(true, false, false)
        );
        assert_eq!(
            fn_sequence(&[(10, true, false), (700, false, false), (800, true, false)]),
            Layer::from_fn(true, false, false)
        );
        assert_eq!(
            fn_sequence(&[
                (10, true, false),
                (50, true, true),
                (100, false, false),
                (200, true, false)
            ]),
            Layer::from_fn(true, false, false)
        );
        // A third quick press after an extras hold doesn't chain into extras again
        // (released, it opens the About page; see the next test).
        assert_eq!(
            fn_sequence(&[
                (10, true, false),
                (100, false, false),
                (200, true, false),
                (300, false, false),
                (400, true, false),
            ]),
            Layer::from_fn(true, false, false)
        );
    }

    #[test]
    fn a_double_tap_always_shows_the_same_row() {
        let ms = Duration::from_millis;
        for wanted in [0, 2] {
            let mut taps = FnTaps {
                double_tap: wanted,
                ..FnTaps::default()
            };
            for (at, row) in (1..).zip([None, Some(0), Some(1), Some(2)]) {
                taps.row = row;
                for (offset, down) in [(0, true), (80, false), (200, true), (280, false)] {
                    taps.observe(ms(at * 1_000 + offset), !down, down, false);
                }
                assert_eq!(taps.row, Some(wanted), "from {row:?}");
            }
            // A single press leaves.
            taps.observe(ms(50_000), false, true, false);
            taps.observe(ms(50_080), true, false, false);
            assert_eq!(taps.row, None);
        }
    }

    /// A session with a main row, a menu, and rows `a` and `b`.
    fn menu_session() -> RendererSession {
        let mut session = RendererSession::new(
            DisplayDimensions::new(2_170, 60).expect("bar size"),
            RequestIds { next: 2 },
            StockCapabilities::default(),
        )
        .unwrap();
        let go = |name: &str| {
            format!(
                "[[extras]]\nicon = \"custom\"\nside = \"left\"\nlabel = \"x\"\nopens = \"{name}\"\n"
            )
        };
        let meter = "[[extras]]\nicon = \"cpu\"\n".to_owned();
        let rows = [
            ("main", meter.clone()),
            ("menu", go("a") + &go("b")),
            ("a", meter.clone()),
            ("b", go("b/sub")),
            ("b/sub", meter),
        ]
        .map(|(name, text)| {
            let (config, problems) = Config::parse(&text);
            assert!(problems.is_empty(), "{problems:?}");
            (name.to_owned(), Extras::start(name, config.extras))
        });
        session.set_rows(&rows, false);
        session.input.fn_taps.menu = Some(1);
        session
    }

    /// Sends Fn and a touch (at x) at each time in ms, as the main loop does, then waits.
    fn play(session: &mut RendererSession, events: &[(u64, bool, Option<u32>)]) {
        assert_eq!(play_keys(session, events), []);
    }

    /// The same, and which F-keys it pressed.
    fn play_keys(
        session: &mut RendererSession,
        events: &[(u64, bool, Option<u32>)],
    ) -> Vec<StockAction> {
        let mut keys = Vec::new();
        for &(ms, down, touch) in events {
            session.now = Duration::from_millis(ms);
            session.advance_menu();
            let contacts = touch.map(|x| contact(1, x, 30)).into_iter().collect();
            let outcome = session
                .observe_input(raw_input(ms * 1_000_000, down, contacts))
                .expect("input");
            for action in outcome.actions {
                if matches!(action, StockAction::Function(_)) {
                    keys.push(action);
                    continue;
                }
                session
                    .dispatch(action, &inert_connection(), None)
                    .expect("dispatch");
            }
            session.advance_menu();
        }
        keys
    }

    #[test]
    fn holding_a_double_tap_shows_the_menu_and_it_stays() {
        let mut session = menu_session();
        let row = |session: &RendererSession| session.input.fn_taps.row;
        // Quick: just the first row.
        let tap = [(0, true, None), (80, false, None), (200, true, None)];
        play(&mut session, &tap);
        play(&mut session, &[(400, false, None), (2_000, false, None)]);
        assert_eq!(row(&session), Some(0));
        // Held: the first row until it counts as a hold, then the menu.
        let from = |start: u64| tap.map(|(ms, down, touch)| (start + ms, down, touch));
        play(&mut session, &from(5_000));
        play(&mut session, &[(5_500, true, None)]);
        assert_eq!(row(&session), Some(0));
        play(&mut session, &[(5_560, true, None)]);
        assert_eq!(row(&session), Some(1));
        assert_eq!(session.row, 1, "its buttons show");
        let b = session.stock.extra_bounds(1).expect("second name");
        let b = b.x + b.width / 2;
        // A name tapped while holding: that row, and it stays.
        play(&mut session, &[(6_000, true, Some(b)), (6_080, true, None)]);
        assert_eq!(row(&session), Some(3));
        play(&mut session, &[(6_500, false, None), (9_000, false, None)]);
        assert_eq!(row(&session), Some(3));
        // Let go without a tap: the menu stays, and a name can be tapped later.
        play(&mut session, &from(10_000));
        play(&mut session, &[(11_000, true, None), (12_000, false, None)]);
        play(&mut session, &[(19_000, false, None)]);
        assert_eq!((row(&session), session.row), (Some(1), 1));
        play(&mut session, &[(19_100, false, Some(b))]);
        play(&mut session, &[(19_180, false, None)]);
        assert_eq!((row(&session), session.row), (Some(3), 3));
        // Fn let go just before the finger lifts off a name: the tap counts.
        play(&mut session, &from(20_000));
        play(
            &mut session,
            &[(21_000, true, None), (21_100, true, Some(b))],
        );
        play(
            &mut session,
            &[(21_150, false, Some(b)), (21_200, false, None)],
        );
        assert_eq!(row(&session), Some(3));
        // One press leaves a row, and the menu too.
        play(&mut session, &[(30_000, true, None), (30_080, false, None)]);
        assert_eq!(row(&session), None);
        play(&mut session, &from(40_000));
        play(&mut session, &[(41_000, true, None), (41_500, false, None)]);
        assert_eq!(row(&session), Some(1));
        play(&mut session, &[(45_000, true, None), (45_080, false, None)]);
        assert_eq!(row(&session), None);
        assert_eq!(session.input.layer(), Layer::Controls);
        // A finger on the bar, or no double-tap: no menu.
        play(&mut session, &from(50_000));
        play(
            &mut session,
            &[(50_300, true, Some(b)), (51_000, true, None)],
        );
        play(&mut session, &[(51_100, true, None), (52_000, false, None)]);
        assert_ne!(row(&session), Some(1));
        play(&mut session, &[(60_000, true, None), (61_000, true, None)]);
        assert_eq!(row(&session), None);
    }

    /// A session with this config's rows, as `run_once` has it.
    fn session_of(config: &Config) -> RendererSession {
        let mut session = RendererSession::new(
            DisplayDimensions::new(2_170, 60).expect("bar size"),
            RequestIds { next: 2 },
            StockCapabilities::default(),
        )
        .unwrap();
        session.set_rows(&start_rows(config), false);
        session.set_menu(config);
        session
    }

    /// Double-taps Fn from `start` ms and holds it until 900 ms later.
    fn double_tap_and_hold(session: &mut RendererSession, start: u64) {
        let events = [
            (0, true),
            (80, false),
            (200, true),
            (600, true),
            (900, false),
        ];
        play(session, &events.map(|(ms, down)| (start + ms, down, None)));
    }

    #[test]
    fn every_config_has_a_menu_with_an_about_button() {
        // As installed: no rows, so a tip and About.
        let config = Config::default_config();
        let mut session = session_of(&config);
        double_tap_and_hold(&mut session, 1_000);
        assert_eq!((session.input.fn_taps.row, session.row), (Some(1), 1));
        assert!(session.stock.tip_bounds().is_some());
        let about = session.stock.about_bounds().expect("About");
        let about = about.x + about.width / 2;
        play(
            &mut session,
            &[(3_000, false, Some(about)), (3_080, false, None)],
        );
        assert!(session.about.is_some());
        // Its buttons work at once, and "done" goes back to the menu.
        session.now = Duration::from_millis(3_300);
        session.about_touched(Some(40.0));
        session.about_touched(None);
        assert!(session.about.is_none());
        assert_eq!(session.input.fn_taps.row, Some(1));
        // A quick double-tap is still the extras row, each time, and it has no About button.
        for start in [10_000, 20_000] {
            let tap = [(0, true), (80, false), (200, true), (280, false)];
            play(
                &mut session,
                &tap.map(|(ms, down)| (start + ms, down, None)),
            );
            assert_eq!((session.input.fn_taps.row, session.row), (Some(0), 0));
            assert_eq!(session.stock.about_bounds(), None);
        }
        // Locked, there's no About page.
        session.locked = true;
        session
            .dispatch(StockAction::About, &inert_connection(), None)
            .unwrap();
        assert!(session.about.is_none());
    }

    /// Double-taps Fn quickly at `start` ms.
    fn double_tap(session: &mut RendererSession, start: u64) {
        let events = [(0, true), (80, false), (200, true), (280, false)];
        play(session, &events.map(|(ms, down)| (start + ms, down, None)));
    }

    /// `00-menu.toml` isn't needed since 0.8.0, but a setup that has one works as it did.
    #[test]
    fn a_setup_of_0_6_0_with_a_menu_file_works_as_it_did() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/configs/v0.6.0/config.toml");
        let (config, problems) = Config::read_from(&file);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(config.menu_file.is_some());
        let mut session = session_of(&config);
        assert_eq!(session.rows.len(), 4, "one menu, not two");
        // Quick double-taps: always the extras row.
        for start in [1_000, 10_000] {
            double_tap(&mut session, start);
            assert_eq!(session.row, 0);
        }
        // Held: the menu, now with an About button.
        double_tap_and_hold(&mut session, 20_000);
        assert_eq!(session.rows[session.row].name, "menu");
        assert!(session.stock.extra_bounds(0).is_some());
        assert!(session.stock.about_bounds().is_some());
    }

    #[test]
    fn double_tap_names_the_row_it_shows_and_the_menu_has_the_others() {
        let row = |name: &str| RowConfig {
            file: format!("{name}.toml").into(),
            name: name.to_owned(),
            settings: RowSettings::default(),
            extras: Config::default_config().extras,
        };
        let (mut config, problems) = Config::parse(
            "double_tap = \"b\"\n[[extras]]\nicon = \"cpu\"\nside = \"left\"\nopens = \"menu\"\n",
        );
        assert!(problems.is_empty(), "{problems:?}");
        config.rows = vec![row("a"), row("b")];
        let mut session = session_of(&config);
        for start in [1_000, 10_000] {
            double_tap(&mut session, start);
            assert_eq!((session.input.fn_taps.row, session.row), (Some(2), 2));
        }
        double_tap_and_hold(&mut session, 20_000);
        assert_eq!(session.row, 3, "the menu");
        assert!(session.stock.about_bounds().is_some() && session.stock.tip_bounds().is_none());
        // The extras row has the place of `b`, and a button there opens the menu by its name.
        let second = session.stock.extra_bounds(1).expect("a button").x + 40;
        play(
            &mut session,
            &[(30_000, false, Some(second)), (30_080, false, None)],
        );
        assert_eq!(session.row, 0);
        let first = session.stock.extra_bounds(0).expect("a button").x + 40;
        play(
            &mut session,
            &[(31_000, false, Some(first)), (31_080, false, None)],
        );
        assert_eq!(session.row, 3);
    }

    #[test]
    fn a_row_shown_from_outside_stays_until_fn_as_any_other() {
        let mut session = menu_session();
        let fn_tap = |at: u64| [(at, true, None), (at + 80, false, None)];
        let shown = |session: &RendererSession| {
            let showing = session.input.fn_taps.row;
            showing.map(|row| (session.rows[row].name.clone(), session.row == row))
        };
        for name in ["main", "menu", "a", "b/sub"] {
            assert_eq!(session.show_row(Some(name)), Ok(()));
            assert_eq!(shown(&session), Some((name.to_owned(), true)));
            assert_eq!(session.input.layer(), Layer::Extras);
        }
        // Fn leaves it as if a button had opened it: up from a subrow, then to the controls.
        play(&mut session, &fn_tap(2_000));
        assert_eq!(shown(&session), Some(("b".to_owned(), true)));
        play(&mut session, &fn_tap(4_000));
        assert_eq!(session.input.layer(), Layer::Controls);

        // One that isn't there changes nothing, and says which are.
        session.show_row(Some("a")).unwrap();
        let problem = session.show_row(Some("nope")).unwrap_err();
        assert!(
            problem.contains("controls, function, extras, menu, a, b, b/sub"),
            "{problem}"
        );
        assert_eq!(shown(&session), Some(("a".to_owned(), true)));
        session.show_row(None).unwrap();
        assert_eq!(session.input.layer(), Layer::Controls);
        session.show_row(None).unwrap();

        // From the F-keys that stay, and one tap leaves it again.
        session.input.fn_taps.hold_stays = true;
        play(&mut session, &[(6_000, true, None), (7_500, false, None)]);
        assert_eq!(session.input.layer(), Layer::Function);
        session.show_row(Some("a")).unwrap();
        assert_eq!(session.input.layer(), Layer::Extras);
        play(&mut session, &fn_tap(9_000));
        assert_eq!(session.input.layer(), Layer::Controls);
    }

    /// Whichever of the two shows by itself (`default_row`).
    #[test]
    fn the_controls_and_the_f_keys_can_be_shown_by_name() {
        for function_first in [false, true] {
            let mut session = menu_session();
            session.set_function_row_first(function_first);
            let usual = session.input.layer();
            let mut at = 1_000;
            for (name, layer) in [
                ("function", Layer::Function),
                ("controls", Layer::Controls),
                ("extras", Layer::Extras),
                ("function", Layer::Function),
                ("main", Layer::Extras),
                ("controls", Layer::Controls),
            ] {
                session.show_row(Some(name)).unwrap();
                assert_eq!(session.input.layer(), layer, "{name}");
                // They stay, and a tap of Fn leaves them, for good.
                at += 5_000;
                play(&mut session, &[(at, false, None)]);
                assert_eq!(session.input.layer(), layer, "{name}");
                if layer != usual {
                    play(
                        &mut session,
                        &[(at + 1_000, true, None), (at + 1_080, false, None)],
                    );
                }
                assert_eq!(session.input.layer(), usual, "{name}");
                session.show_row(Some(name)).unwrap();
            }
            session.show_row(None).unwrap();
            assert_eq!(session.input.layer(), usual);
        }
    }

    #[test]
    fn a_button_can_open_the_f_keys_and_fn_goes_back_to_its_row() {
        let mut session = menu_session();
        let (config, problems) = Config::parse(
            "[[button]]\nicon = \"cpu\"\nside = \"left\"\nopens = \"function\"\n\
             [[button]]\nicon = \"mem\"\nside = \"left\"\nopens = \"controls\"\n",
        );
        assert!(problems.is_empty(), "{problems:?}");
        let row = Extras::start("main", config.extras);
        session.set_rows(&[("main".to_owned(), row)], false);
        session.input.fn_taps.menu = None;
        session.show_row(Some("extras")).unwrap();
        let x = |session: &RendererSession, index| {
            session.stock.extra_bounds(index).expect("a button").x + 40
        };
        let first = x(&session, 0);
        play(
            &mut session,
            &[(1_000, false, Some(first)), (1_080, false, None)],
        );
        assert_eq!(session.input.layer(), Layer::Function);
        play(&mut session, &[(3_000, true, None), (3_080, false, None)]);
        assert_eq!(session.input.layer(), Layer::Extras, "back");
        let second = x(&session, 1);
        play(
            &mut session,
            &[(5_000, false, Some(second)), (5_080, false, None)],
        );
        assert_eq!(session.input.layer(), Layer::Controls);
        play(&mut session, &[(7_000, true, None), (7_080, false, None)]);
        assert_eq!(session.input.layer(), Layer::Controls);
    }

    /// A finger on the bar when another row comes must not press that row's button.
    #[test]
    fn a_row_shown_under_a_finger_isnt_pressed_by_it() {
        let mut session = menu_session();
        session.show_row(Some("b")).unwrap();
        let button = session.stock.extra_bounds(0).expect("a button").x + 40;
        session.show_row(Some("a")).unwrap();
        play(&mut session, &[(1_000, false, Some(button))]);
        session.show_row(Some("b")).unwrap();
        play(
            &mut session,
            &[(1_050, false, Some(button)), (1_100, false, None)],
        );
        assert_eq!(session.row, 3, "it opened nothing");
        play(
            &mut session,
            &[(2_000, false, Some(button)), (2_080, false, None)],
        );
        assert_eq!(session.row, 4, "a new tap does");
    }

    /// A session with buttons that log which of their commands ran: `0` has all three, `1` only
    /// `command`, `2` a tap that opens row `a`, and a double-tap.
    struct Pressed {
        session: RendererSession,
        connection: HardwareConnection,
        log: std::path::PathBuf,
        ms: u64,
        _service: OwnedFd,
    }

    impl Pressed {
        fn new(name: &str) -> Self {
            let log =
                std::env::temp_dir().join(format!("fnstrip-press-{name}-{}", std::process::id()));
            let _ = std::fs::remove_file(&log);
            let run = |what: &str| format!("\"echo {what} >> '{}'\"", log.display());
            let text = format!(
                "[[extras]]\nicon = \"mic\"\ncommand = {}\nhold_command = {}\ndouble_tap_command = {}\n\
                 [[extras]]\nicon = \"camera\"\ncommand = {}\n\
                 [[extras]]\nicon = \"vpn\"\nopens = \"a\"\ndouble_tap_command = {}\n",
                run("tap"),
                run("hold"),
                run("double"),
                run("other"),
                run("open-double")
            );
            let rows = [
                ("main", text.as_str()),
                ("a", "[[extras]]\nicon = \"cpu\"\n"),
            ]
            .map(|(name, text)| {
                let (config, problems) = Config::parse(text);
                assert!(problems.is_empty(), "{problems:?}");
                (name.to_owned(), Extras::start(name, config.extras))
            });
            let mut session = menu_session();
            session.set_rows(&rows, false);
            session.input.fn_taps.menu = None;
            session.show_row(Some("main")).unwrap();
            let (connection, service) =
                t1_platform::seqpacket::pair_for_test().expect("socket pair");
            Self {
                session,
                connection: HardwareConnection::new(connection),
                log,
                ms: 1_000,
                _service: service,
            }
        }

        /// A finger on this button, or none, and then `ms` go by, as in the main loop.
        fn finger(&mut self, button: Option<usize>, ms: u64) {
            let x = button.map(|index| {
                self.session
                    .stock
                    .extra_bounds(u8::try_from(index).unwrap())
                    .unwrap()
                    .x
                    + 40
            });
            self.touch(x, ms);
        }

        fn touch(&mut self, x: Option<u32>, ms: u64) {
            self.session.now = Duration::from_millis(self.ms);
            let contacts = x.map(|x| contact(1, x, 30)).into_iter().collect();
            let outcome = self
                .session
                .observe_input(raw_input(self.ms * 1_000_000, false, contacts))
                .expect("input");
            for action in outcome.actions {
                self.session
                    .dispatch(action, &self.connection, None)
                    .expect("dispatch");
            }
            for _ in 0..ms / 10 {
                self.ms += 10;
                self.session
                    .advance(Duration::from_millis(self.ms), &self.connection, None)
                    .expect("advance");
            }
        }

        /// What ran, in any order, as each command is a process of its own.
        fn ran(&self) -> Vec<String> {
            thread::sleep(Duration::from_millis(250));
            let text = std::fs::read_to_string(&self.log).unwrap_or_default();
            let _ = std::fs::remove_file(&self.log);
            let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
            lines.sort();
            lines
        }
    }

    #[test]
    fn the_bar_dims_when_idle_and_a_touch_works_at_once() {
        let mut bar = Pressed::new("dims");
        let shown = |bar: &mut Pressed| {
            bar.session.render().expect("a frame");
            let pixels = bar.session.frame.as_mut_slice().to_vec();
            bar.session.render().expect("a frame");
            assert_eq!(pixels, bar.session.frame.as_mut_slice(), "drawn afresh");
            pixels
        };
        let sum = |pixels: &[u8]| pixels.iter().map(|byte| u64::from(*byte)).sum::<u64>();
        let full = shown(&mut bar);
        bar.session.dimming = Dimming::new(50, 20, Some(Duration::from_secs(60)));
        let half = shown(&mut bar);
        let ratio = sum(&half) * 100 / sum(&full);
        assert!((48..=52).contains(&ratio), "{ratio}%");

        let idle = Arc::new(AtomicBool::new(true));
        bar.session.idle_watch = Some(Arc::new(IdleWatch::saying(&idle)));
        bar.session.dimming.used(Duration::from_secs(1));
        bar.finger(None, 59_000);
        assert_eq!(shown(&mut bar), half, "not yet");
        bar.finger(None, 5_000);
        assert!(!bar.session.dimming.fading());
        let dim = shown(&mut bar);
        assert!(sum(&dim) * 100 / sum(&half) < 45);
        // The prompt shows as ever.
        bar.session
            .set_overlay(Some(OverlayState::Enrollment), None);
        bar.finger(None, 1_000);
        let prompt = shown(&mut bar);
        bar.session.dimming = Dimming::new(100, 40, None);
        assert_eq!(shown(&mut bar), prompt);
        bar.session.set_overlay(None, None);
        bar.session.dimming = Dimming::new(50, 20, Some(Duration::from_secs(60)));
        bar.finger(None, 70_000);
        assert_eq!(shown(&mut bar), dim);
        // The touch that brings the light back presses its button too.
        bar.finger(Some(1), 80);
        bar.finger(None, 100);
        assert_eq!(bar.ran(), ["other"]);
        assert_eq!(shown(&mut bar), half);
        // So does a key, which only the desktop hears.
        bar.finger(None, 70_000);
        assert_eq!(shown(&mut bar), dim);
        idle.store(false, Ordering::Relaxed);
        bar.finger(None, 20);
        assert_eq!(shown(&mut bar), half);
    }

    #[test]
    fn a_button_has_a_command_for_a_tap_a_hold_and_a_double_tap() {
        let mut bar = Pressed::new("kinds");
        // A tap waits for a second one, and only then runs.
        bar.finger(Some(0), 80);
        bar.finger(None, 200);
        assert_eq!(bar.ran(), [""; 0]);
        assert!(!bar.session.is_idle(), "it's due soon");
        bar.finger(None, 200);
        assert_eq!(bar.ran(), ["tap"]);

        // Two are a double-tap alone, also if the second ends late; the third is a tap again.
        for second in [80, 400] {
            bar.finger(Some(0), 80);
            bar.finger(None, 200);
            bar.finger(Some(0), second);
            bar.finger(None, 600);
            assert_eq!(bar.ran(), ["double"], "{second}");
        }
        for _ in 0..3 {
            bar.finger(Some(0), 60);
            bar.finger(None, 60);
        }
        bar.finger(None, 600);
        assert_eq!(bar.ran(), ["double", "tap"]);

        // Held, it runs once, under the finger, and letting go does nothing more.
        bar.finger(Some(0), 450);
        assert_eq!(bar.ran(), [""; 0]);
        bar.finger(Some(0), 1_500);
        assert_eq!(bar.ran(), ["hold"]);
        assert_eq!(bar.session.input.pressed(), None);
        bar.finger(None, 600);
        assert_eq!(bar.ran(), [""; 0]);
        // And the next tap counts.
        bar.finger(Some(0), 80);
        bar.finger(None, 600);
        assert_eq!(bar.ran(), ["tap"]);
        // A tap and then a hold are both.
        bar.finger(Some(0), 80);
        bar.finger(None, 100);
        bar.finger(Some(0), 700);
        bar.finger(None, 600);
        assert_eq!(bar.ran(), ["hold", "tap"]);
    }

    #[test]
    fn a_button_without_them_runs_at_once_however_long_its_held() {
        let mut bar = Pressed::new("plain");
        for held in [80, 2_000] {
            bar.finger(Some(1), held);
            assert_eq!(bar.ran(), [""; 0]);
            bar.finger(None, 0);
            assert_eq!(bar.ran(), ["other"], "{held}");
        }
        // Another button's tap doesn't wait for the first one's second.
        bar.finger(Some(0), 80);
        bar.finger(None, 50);
        bar.finger(Some(1), 80);
        bar.finger(None, 0);
        assert_eq!(bar.ran(), ["other", "tap"]);
    }

    #[test]
    fn a_finger_that_slides_holds_nothing() {
        let mut bar = Pressed::new("slides");
        let x = bar.session.stock.extra_bounds(0).unwrap().x;
        bar.touch(Some(x + 20), 100);
        bar.touch(Some(x + 60), 1_500);
        bar.finger(None, 600);
        assert_eq!(bar.ran(), [""; 0]);
    }

    #[test]
    fn a_button_that_opens_a_row_can_have_a_double_tap() {
        let mut bar = Pressed::new("opens");
        bar.finger(Some(2), 80);
        bar.finger(None, 100);
        assert_eq!(bar.session.row, 0, "not yet");
        bar.finger(None, 300);
        assert_eq!(bar.session.row, 1);
        bar.session.show_row(Some("main")).unwrap();
        bar.finger(Some(2), 80);
        bar.finger(None, 100);
        bar.finger(Some(2), 80);
        bar.finger(None, 600);
        assert_eq!(
            (bar.session.row, bar.ran()),
            (0, vec!["open-double".to_owned()])
        );
        // Another row meanwhile: it isn't taken away again.
        bar.finger(Some(2), 80);
        bar.finger(None, 100);
        bar.session.show_row(Some("a")).unwrap();
        bar.finger(None, 600);
        assert_eq!(bar.session.row, 1);
    }

    #[test]
    fn a_press_of_fn_goes_up_from_a_subrow_and_then_leaves() {
        let mut session = menu_session();
        let row = |session: &RendererSession| session.input.fn_taps.row;
        session.input.fn_taps.row = Some(3);
        session.sync_row();
        let first = session.stock.extra_bounds(0).expect("a button").x + 40;
        let open = |session: &mut RendererSession, at: u64| {
            play(session, &[(at, false, Some(first)), (at + 80, false, None)]);
            assert_eq!((row(session), session.row), (Some(4), 4), "opened");
        };
        open(&mut session, 1_000);
        play(&mut session, &[(5_000, true, None), (5_080, false, None)]);
        assert_eq!((row(&session), session.row), (Some(3), 3), "up");
        play(&mut session, &[(9_000, true, None), (9_080, false, None)]);
        assert_eq!(row(&session), None, "left");
        // The arrow goes up too, and only a subrow has one.
        session.input.fn_taps.row = Some(3);
        session.sync_row();
        assert_eq!(session.stock.back_bounds(), None);
        open(&mut session, 10_000);
        let back = session.stock.back_bounds().expect("an arrow");
        let back = back.x + back.width / 2;
        play(&mut session, &[(10_500, false, Some(back))]);
        play(&mut session, &[(10_580, false, None)]);
        assert_eq!((row(&session), session.row), (Some(3), 3), "up");
        assert_eq!(session.stock.back_bounds(), None);
        // Held for F1-F12: back to the same row.
        session.input.fn_taps.row = Some(4);
        session.sync_row();
        play(&mut session, &[(12_000, true, None)]);
        assert_eq!(session.input.layer(), Layer::Function);
        play(&mut session, &[(14_000, false, None)]);
        assert_eq!((row(&session), session.row), (Some(4), 4));
        // Double-tap: the first row. Held: the menu.
        let tap = |start: u64| {
            [(0, true, None), (80, false, None), (200, true, None)]
                .map(|(ms, down, touch)| (start + ms, down, touch))
        };
        session.input.fn_taps.row = Some(4);
        play(&mut session, &tap(20_000));
        play(&mut session, &[(20_280, false, None)]);
        assert_eq!(row(&session), Some(0));
        session.input.fn_taps.row = Some(4);
        play(&mut session, &tap(30_000));
        play(&mut session, &[(31_000, true, None)]);
        assert_eq!(row(&session), Some(1), "the menu");
        play(&mut session, &[(32_000, false, None)]);
        assert_eq!(row(&session), Some(1), "it stays");
    }

    #[test]
    fn fn_goes_back_to_where_it_was_pressed() {
        // The controls, extras, the menu, a row, a subrow; both ways of `fn_hold`.
        for stay in [false, true] {
            for (at, from) in (1_u64..).zip([None, Some(0), Some(1), Some(2), Some(4)]) {
                let mut session = menu_session();
                session.input.fn_taps.hold_stays = stay;
                session.input.fn_taps.row = from;
                session.sync_row();
                let shown =
                    |session: &RendererSession| (session.input.layer(), session.input.fn_taps.row);
                let before = shown(&session);
                let at = at * 100_000;
                // With an F-key, quick or slow: back, and the key's touch presses nothing else.
                for (start, end) in [(at, 200), (at + 5_000, 2_000)] {
                    play(&mut session, &[(start, true, None)]);
                    assert_eq!(session.input.layer(), Layer::Function);
                    let keys = play_keys(
                        &mut session,
                        &[
                            (start + 50, true, Some(700)),
                            (start + 100, true, None),
                            (start + end, false, None),
                        ],
                    );
                    assert_eq!(keys.len(), 1, "{keys:?}");
                    assert_eq!(shown(&session), before, "{from:?} {stay}");
                }
                // By itself: back, or its keys stay.
                play(&mut session, &[(at + 10_000, true, None)]);
                play(&mut session, &[(at + 11_000, false, None)]);
                if !stay {
                    assert_eq!(shown(&session), before);
                    continue;
                }
                let keys = (Layer::Function, None);
                assert_eq!(shown(&session), keys);
                // Through keys pressed with and without Fn, and a hold.
                let pressed = play_keys(
                    &mut session,
                    &[
                        (at + 12_000, false, Some(700)),
                        (at + 12_080, false, None),
                        (at + 13_000, true, None),
                        (at + 13_050, true, Some(700)),
                        (at + 13_100, true, None),
                        (at + 13_200, false, None),
                        (at + 14_000, true, None),
                        (at + 15_000, false, None),
                    ],
                );
                assert_eq!(pressed.len(), 2, "{pressed:?}");
                assert_eq!(shown(&session), keys);
                // And a lock: they're there again after it.
                session.set_locked(true);
                assert_eq!(session.input.layer(), Layer::Locked);
                play(&mut session, &[(at + 16_000, true, None)]);
                play(&mut session, &[(at + 16_080, false, None)]);
                session.set_locked(false);
                session.opening = None;
                assert_eq!(shown(&session), keys);
                // A tap goes back; a double-tap, to its row.
                play(&mut session, &[(at + 20_000, true, None)]);
                assert_eq!(session.input.layer(), Layer::Function);
                play(&mut session, &[(at + 20_080, false, None)]);
                assert_eq!(shown(&session), before);
                play(
                    &mut session,
                    &[
                        (at + 30_000, true, None),
                        (at + 31_000, false, None),
                        (at + 32_000, true, None),
                        (at + 32_080, false, None),
                        (at + 32_200, true, None),
                        (at + 32_280, false, None),
                    ],
                );
                assert_eq!(shown(&session), (Layer::Extras, Some(0)));
            }
        }
    }

    #[test]
    fn fn_with_a_key_of_the_keyboard_goes_back_too() {
        let ms = Duration::from_millis;
        for (at, from) in (1_u64..).zip([None, Some(0), Some(2), Some(4)]) {
            let mut session = menu_session();
            session.input.fn_taps.hold_stays = true;
            session.input.fn_taps.row = from;
            session.sync_row();
            let shown =
                |session: &RendererSession| (session.input.layer(), session.input.fn_taps.row);
            let before = shown(&session);
            let keys = (Layer::Function, None);
            let mut press = |start: u64, length: u64, key: Option<u64>| {
                let start = at * 100_000 + start;
                play(&mut session, &[(start, true, None)]);
                session.fn_watch = Some(InputWatch::having_seen(key.map(ms)));
                play(&mut session, &[(start + length, false, None)]);
                assert!(session.fn_watch.is_none());
                shown(&session)
            };
            // Page Down: held, and quick.
            assert_eq!(press(1_000, 3_000, Some(400)), before);
            assert_eq!(press(5_000, 200, Some(80)), before);
            // By itself, they stay, also through Page Down; a tap goes back.
            assert_eq!(press(10_000, 1_000, None), keys);
            assert_eq!(press(12_000, 3_000, Some(400)), keys);
            assert_eq!(press(16_000, 200, Some(80)), keys);
            assert_eq!(press(17_000, 80, None), before);
        }
    }

    #[test]
    fn a_short_hold_or_one_that_did_something_else_keeps_nothing() {
        let mut session = menu_session();
        session.input.fn_taps.hold_stays = true;
        session.input.fn_taps.row = Some(2);
        session.sync_row();
        play(&mut session, &[(1_000, true, None), (1_799, false, None)]);
        assert_eq!(
            session.input.fn_taps.row,
            Some(2),
            "between a tap and a hold"
        );
        // Fn closes the About page, however long it's held.
        session.open_about();
        play(&mut session, &[(5_000, true, None), (7_000, false, None)]);
        assert!(session.about.is_none());
        assert_eq!(session.input.fn_taps.row, Some(2));
        // Locked with Fn down: the row is there again after it.
        play(&mut session, &[(10_000, true, None)]);
        session.set_locked(true);
        play(&mut session, &[(12_000, false, None)]);
        session.set_locked(false);
        assert_eq!(session.input.fn_taps.row, Some(2));
        // The held double-tap is still the menu.
        play(
            &mut session,
            &[
                (20_000, true, None),
                (20_080, false, None),
                (20_200, true, None),
                (21_500, true, None),
                (22_000, false, None),
            ],
        );
        assert_eq!(session.input.fn_taps.row, Some(1));
        assert_eq!(session.input.layer(), Layer::Extras);
    }

    #[test]
    fn a_button_opens_another_row_with_its_own_layout() {
        let (main, problems) =
            Config::parse("[[extras]]\nicon = \"custom\"\nlabel = \"Go\"\nopens = \"b\"\n");
        assert!(problems.is_empty(), "{problems:?}");
        let (other, _) = Config::parse(
            "[[extras]]\nicon = \"cpu\"\n[[extras]]\nicon = \"mem\"\nside = \"left\"\n",
        );
        let mut session = RendererSession::new(
            dimensions(),
            RequestIds { next: 2 },
            StockCapabilities::default(),
        )
        .unwrap();
        let rows = [("main", main), ("b", other)]
            .map(|(name, config)| (name.to_owned(), Extras::start(name, config.extras)));
        session.set_rows(&rows, false);
        session.input.fn_taps.row = Some(0);
        assert!(session.stock.extra_bounds(1).is_none());
        session
            .dispatch(StockAction::Extra(0), &inert_connection(), None)
            .unwrap();
        assert_eq!(session.row, 1);
        assert_eq!(session.input.layer(), Layer::Extras);
        let left = session.stock.extra_bounds(1).unwrap();
        assert!(left.x < session.stock.extra_bounds(0).unwrap().x);
        assert_eq!(session.input.stock, session.stock);
        // The new row's meters are live at once, so its first frame isn't an empty one.
        assert_eq!(session.levels.extras_live, 0b11);
    }

    /// Up to 0.7.0, holding Esc for 3 seconds opened the About page.
    #[test]
    fn esc_is_only_esc_however_long_its_held() {
        let mut session = session_of(&Config::default_config());
        let held = [(1_000, false, Some(80)), (5_000, false, Some(80))];
        play(&mut session, &held);
        session.now = Duration::from_millis(9_000);
        session.render().expect("a frame");
        assert!(session.about.is_none() && session.saver_page.is_none());
        let outcome = session
            .observe_input(raw_input(9_000_000_000, false, Vec::new()))
            .expect("release");
        assert_eq!(outcome.actions, [StockAction::Escape]);
        assert!(session.about.is_none());
    }

    /// A full-size session showing the About page.
    fn about_session() -> RendererSession {
        let mut session = RendererSession::new(
            DisplayDimensions::new(2_170, 60).expect("bar size"),
            RequestIds { next: 2 },
            StockCapabilities::default(),
        )
        .expect("renderer session");
        session.open_about();
        assert!(session.about.is_some());
        session
    }

    fn about_button_x(session: &RendererSession, wanted: AboutButton) -> f64 {
        let page = session.about.as_ref().expect("About page");
        let (_, bounds) = page
            .buttons(session.stock)
            .into_iter()
            .find(|(button, _)| *button == wanted)
            .expect("button");
        f64::from(bounds.x + bounds.width / 2)
    }

    #[test]
    fn about_page_buttons_act_when_released_on_them() {
        let mut session = about_session();
        // Pressed, then slid off before lifting: nothing.
        let restart = about_button_x(&session, AboutButton::Restart);
        session.about_input(Some(restart));
        assert_eq!(
            session.about.as_ref().unwrap().pressed,
            Some(AboutButton::Restart)
        );
        session.about_input(Some(restart + 1_000.0));
        assert_eq!(session.about.as_ref().unwrap().pressed, None);
        session.about_input(None);
        assert!(!session.restart_requested);
        // Restart asks the session to restart.
        session.about_input(Some(restart));
        session.about_input(None);
        assert!(session.restart_requested);
        // Done closes it.
        let done = about_button_x(&session, AboutButton::Done);
        session.about_input(Some(done));
        session.about_input(None);
        assert!(session.about.is_none());
    }

    fn saver_tap(session: &mut RendererSession, wanted: SaverButton) {
        let page = session.saver_page.as_ref().expect("Screensaver page");
        let (_, bounds) = page
            .buttons(session.stock)
            .into_iter()
            .find(|(button, _)| *button == wanted)
            .expect("button");
        session.about_input(Some(f64::from(bounds.x + bounds.width / 2)));
        session.about_input(None);
    }

    #[test]
    fn the_screensaver_page_plays_one_until_a_touch_and_comes_back() {
        let mut session = about_session();
        let button = about_button_x(&session, AboutButton::Screensaver);
        session.about_input(Some(button));
        session.about_input(None);
        assert!(session.about.is_none() && session.saver_page.is_some());
        assert!(!session.saver_choice.on, "off unless it's turned on");

        saver_tap(&mut session, SaverButton::Art(SaverArt::Fire));
        assert!(session.saver_shows());
        assert_eq!(session.saver_choice.look.art, SaverArt::Fire);
        assert!(!session.saver_choice.on, "trying one doesn't turn it on");
        // A touch, or Fn: back on the page, and nothing on it is pressed.
        let ends = [
            raw_input(1, false, vec![contact(1, 1_000, 30)]),
            raw_input(3, true, Vec::new()),
        ];
        for (sequence, end) in [2, 4].into_iter().zip(ends) {
            let outcome = session.observe_input(end).expect("input");
            assert!(outcome.actions.is_empty());
            assert!(!session.saver_shows() && !session.saver_played);
            let page = session.saver_page.as_ref().expect("back on the page");
            assert_eq!(page.art, SaverArt::Fire);
            session
                .observe_input(raw_input(sequence, false, Vec::new()))
                .expect("release");
            assert!(session.saver_page.is_some());
            saver_tap(&mut session, SaverButton::Colours);
            assert!(!session.saver_shows() && session.saver_page.is_some());
            let name = session.saver_choice.look.colours.name();
            assert_eq!(session.saver_page.as_ref().unwrap().colours, name);
            // It plays in them once it's tapped.
            saver_tap(&mut session, SaverButton::Art(SaverArt::Fire));
            assert!(session.saver_shows());
        }
        assert_eq!(session.saver_choice.look.colours.name(), "ocean");
        session
            .observe_input(raw_input(5, true, Vec::new()))
            .expect("fn");

        saver_tap(&mut session, SaverButton::Switch);
        assert!(session.saver_choice.on && !session.saver_shows());
        assert!(session.saver_page.as_ref().is_some_and(|page| page.on));
        // Back goes to the About page, Fn to the bar.
        saver_tap(&mut session, SaverButton::Back);
        assert!(session.saver_page.is_none() && session.about.is_some());
        session.open_saver_page(true);
        for (sequence, pressed) in [(6, false), (7, true)] {
            session
                .observe_input(raw_input(sequence, pressed, Vec::new()))
                .expect("fn");
        }
        assert!(session.saver_page.is_none() && session.about.is_none());
    }

    #[test]
    fn the_screensaver_page_takes_a_tap_soon_after_a_screensaver() {
        let mut session = about_session();
        session.open_saver_page(true);
        saver_tap(&mut session, SaverButton::Art(SaverArt::Fire));
        let page = SaverPage {
            on: false,
            art: SaverArt::Fire,
            colours: String::new(),
            omarchy: false,
            by_itself: true,
            pressed: None,
        };
        let (_, switch) = page.buttons(session.stock)[1];
        let x = switch.x + switch.width / 2;
        let mut input = |ms: u64, down: bool| {
            session.now = Duration::from_millis(ms);
            let contacts = if down {
                vec![contact(1, x, 30)]
            } else {
                Vec::new()
            };
            session
                .observe_input(raw_input(ms, false, contacts))
                .expect("input");
            session.saver_choice.on
        };
        // The touch that ends it, and a bounce as it lifts, press nothing.
        for (ms, down) in [
            (10_000, true),
            (10_080, false),
            (10_100, true),
            (10_110, false),
        ] {
            assert!(!input(ms, down));
        }
        // A tap a moment later counts.
        input(10_300, true);
        assert!(input(10_380, false));
    }

    #[test]
    fn a_button_can_open_the_screensaver_page() {
        let (config, problems) = Config::parse(
            "[[extras]]\nicon = \"custom\"\nlabel = \"Saver\"\nopens = \"screensaver\"\n",
        );
        assert!(problems.is_empty(), "{problems:?}");
        let mut session = about_session();
        session.close_about();
        session.set_rows(
            &[("main".to_owned(), Extras::start("main", config.extras))],
            false,
        );
        session.tap_extra(0);
        assert!(session.saver_page.is_some());
        saver_tap(&mut session, SaverButton::Back);
        assert!(session.saver_page.is_none() && session.about.is_none());
    }

    #[test]
    fn an_about_page_that_opens_by_itself_ignores_a_finger_on_its_way() {
        let mut session = about_session();
        session.about_ready_at = ABOUT_PAUSE; // as `config_changed` has it
        // A finger where Done is, at each time in ms.
        let mut send = |touches: &[(u64, bool)]| {
            for &(at, down) in touches {
                session.now = Duration::from_millis(at);
                let contacts = down.then(|| contact(1, 80, 30)).into_iter().collect();
                session
                    .observe_input(raw_input(at + 1, false, contacts))
                    .expect("input");
            }
            session.about.is_some()
        };
        // Down too early, even if it lifts later; then a bounce.
        assert!(send(&[(100, true), (1_000, true), (1_100, false)]));
        assert!(send(&[(1_150, true), (1_180, false)]));
        // Then Done works.
        assert!(!send(&[(1_500, true), (1_580, false)]));
    }

    #[test]
    fn about_page_takes_the_touches_and_a_new_fn_press_closes_it() {
        let mut session = about_session();
        session.now = PAGE_PAUSE;
        session.render().expect("About frame");
        let done = about_button_x(&session, AboutButton::Done);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let outcome = session
            .observe_input(raw_input(1, false, vec![contact(1, done as u32, 30)]))
            .expect("touch");
        assert!(outcome.actions.is_empty(), "nothing reaches the bar");
        assert!(session.about.is_some());
        session
            .observe_input(raw_input(2, false, Vec::new()))
            .expect("release");
        assert!(session.about.is_none(), "done");
        session.open_about();
        session
            .observe_input(raw_input(3, true, Vec::new()))
            .expect("fn");
        assert!(session.about.is_none());
    }

    #[test]
    fn escape_remains_active_without_fn_and_function_regions_do_not() {
        let mut interpreter = new_interpreter();
        interpreter
            .ingest(&input(1, false, vec![contact(1, 4, 8)]), None)
            .expect("Escape press");
        assert_eq!(
            interpreter
                .ingest(&input(2, false, Vec::new()), None)
                .expect("Escape release")
                .actions,
            [StockAction::Escape]
        );
        interpreter
            .ingest(&input(3, false, vec![contact(2, 15, 8)]), None)
            .expect("inactive function press");
        assert!(
            interpreter
                .ingest(&input(4, false, Vec::new()), None)
                .expect("inactive function release")
                .actions
                .is_empty()
        );
    }

    #[test]
    fn drag_does_not_emit_a_key_and_duplicate_slot_taps_are_deduplicated() {
        let mut interpreter = new_interpreter();
        interpreter
            .ingest(&input(1, true, vec![contact(1, 15, 8)]), None)
            .expect("Fn press");
        interpreter
            .ingest(&input(2, true, vec![contact(1, 80, 8)]), None)
            .expect("drag");
        assert!(
            interpreter
                .ingest(&input(3, true, Vec::new()), None)
                .expect("drag release")
                .actions
                .is_empty()
        );

        interpreter
            .ingest(
                &input(4, true, vec![contact(2, 15, 8), contact(3, 16, 8)]),
                None,
            )
            .expect("two presses");
        assert_eq!(
            interpreter
                .ingest(&input(5, true, Vec::new()), None)
                .expect("two releases")
                .actions,
            [StockAction::Function(FunctionKey::F1)]
        );
    }

    #[test]
    fn cancellation_on_press_deduplicates_contacts_and_never_repeats_on_release() {
        let active = Some(OverlayState::Authenticate);
        let mut interpreter = new_interpreter();
        let outcome = interpreter
            .ingest(
                &input(1, false, vec![contact(1, 24, 10), contact(2, 25, 10)]),
                active,
            )
            .expect("two overlay presses");
        assert!(outcome.cancel_touch_id);
        assert!(outcome.actions.is_empty());
        let outcome = interpreter
            .ingest(&input(2, false, Vec::new()), active)
            .expect("two overlay releases");
        assert!(!outcome.cancel_touch_id);
        assert!(outcome.actions.is_empty());

        let mut absent = new_interpreter();
        absent
            .ingest(&input(1, false, vec![contact(1, 24, 10)]), None)
            .expect("press without overlay");
        assert!(
            !absent
                .ingest(&input(2, false, Vec::new()), None)
                .expect("release without overlay")
                .cancel_touch_id
        );

        let mut label = new_interpreter();
        assert!(
            label
                .ingest(&input(1, false, vec![contact(1, 60, 10)]), active)
                .expect("label press")
                .cancel_touch_id
        );
        assert!(
            !label
                .ingest(&input(2, false, Vec::new()), active)
                .expect("label release")
                .cancel_touch_id
        );

        let mut dragged = new_interpreter();
        assert!(
            dragged
                .ingest(&input(1, false, vec![contact(1, 24, 10)]), active)
                .expect("overlay press")
                .cancel_touch_id
        );
        dragged
            .ingest(&input(2, false, vec![contact(1, 80, 10)]), active)
            .expect("overlay drag");
        assert!(
            !dragged
                .ingest(&input(3, false, Vec::new()), active)
                .expect("drag release")
                .cancel_touch_id
        );

        let mut function_row = new_interpreter();
        assert!(
            function_row
                .ingest(&input(1, true, vec![contact(1, 80, 8)]), active)
                .expect("function press")
                .cancel_touch_id
        );
        let outcome = function_row
            .ingest(&input(2, true, Vec::new()), active)
            .expect("function release");
        assert!(!outcome.cancel_touch_id);
        assert!(outcome.actions.is_empty());
    }

    #[test]
    fn held_contact_cannot_cancel_a_new_overlay_and_escape_stays_available() {
        let mut interpreter = new_interpreter();
        let held = vec![contact(1, 80, 10)];
        assert!(
            interpreter
                .ingest(
                    &input(1, false, held.clone()),
                    Some(OverlayState::Authenticate)
                )
                .unwrap()
                .cancel_touch_id
        );
        assert!(
            !interpreter
                .ingest(&input(2, false, held.clone()), None)
                .unwrap()
                .cancel_touch_id
        );
        assert!(
            !interpreter
                .ingest(&input(3, false, held), Some(OverlayState::Approve))
                .unwrap()
                .cancel_touch_id
        );
        assert!(
            !interpreter
                .ingest(&input(4, false, Vec::new()), Some(OverlayState::Approve))
                .unwrap()
                .cancel_touch_id
        );

        let outcome = interpreter
            .ingest(
                &input(5, false, vec![contact(2, 4, 10)]),
                Some(OverlayState::Authenticate),
            )
            .unwrap();
        assert!(!outcome.cancel_touch_id);
        let outcome = interpreter
            .ingest(
                &input(6, false, Vec::new()),
                Some(OverlayState::Authenticate),
            )
            .unwrap();
        assert!(!outcome.cancel_touch_id);
        assert_eq!(outcome.actions, [StockAction::Escape]);
    }

    #[test]
    fn the_keyboard_icon_turns_the_backlight_off_and_back_to_its_level() {
        assert_eq!(keyboard_toggle(40, None), (0, Some(40)));
        assert_eq!(keyboard_toggle(0, Some(40)), (40, Some(40)));
        // Never set above 0 here (say it was off at start): a sensible default.
        assert_eq!(keyboard_toggle(0, None), (KEYBOARD_ON_DEFAULT, None));
    }

    #[test]
    fn sliders_set_the_level_under_the_finger_and_the_volume_icon_mutes() {
        let dimensions = DisplayDimensions::new(2_170, 60).unwrap();
        let all = StockCapabilities::DISPLAY_BRIGHTNESS
            | StockCapabilities::KEYBOARD_BACKLIGHT
            | StockCapabilities::AUDIO
            | StockCapabilities::MEDIA;
        let stock = StockBar::new(2_170, 60, all).unwrap();
        let mut interpreter = InputInterpreter::new(dimensions, stock).unwrap();
        let mut ms = 0;
        let mut at = |interpreter: &mut InputInterpreter, x: Option<u32>| {
            ms += 10;
            let contacts = x.map(|x| vec![contact(1, x, 30)]).unwrap_or_default();
            interpreter
                .ingest_at(&input(ms, false, contacts), None, Duration::from_millis(ms))
                .unwrap()
                .actions
        };
        let level = |kind, level| vec![StockAction::SetLevel(kind, level)];
        // Volume plate 1608..2170: the touch sets the level, dragging follows, past the
        // end clamps; release does nothing more.
        assert_eq!(
            at(&mut interpreter, Some(1_608 + 281)),
            level(SliderKind::Volume, 50)
        );
        assert_eq!(
            at(&mut interpreter, Some(1_608 + 562 / 4)),
            level(SliderKind::Volume, 25)
        );
        assert_eq!(
            at(&mut interpreter, Some(100)),
            level(SliderKind::Volume, 0)
        );
        assert_eq!(at(&mut interpreter, None), []);
        // The speaker icon is a mute button (only if released on it).
        assert_eq!(at(&mut interpreter, Some(1_620)), []);
        assert_eq!(at(&mut interpreter, None), [StockAction::ToggleMute]);
        assert_eq!(at(&mut interpreter, Some(1_620)), []);
        assert_eq!(at(&mut interpreter, Some(1_900)), []);
        assert_eq!(at(&mut interpreter, None), []);
        // Display brightness 194..566 and keyboard 602..974.
        assert_eq!(
            at(&mut interpreter, Some(194 + 93)),
            level(SliderKind::Brightness, 25)
        );
        assert_eq!(at(&mut interpreter, None), []);
        assert_eq!(
            at(&mut interpreter, Some(602 + 186)),
            level(SliderKind::Keyboard, 50)
        );
        assert_eq!(at(&mut interpreter, None), []);
        // The keyboard icon turns the backlight off and on (only if released on it); the
        // brightness icon is just the low end of its slider.
        assert_eq!(at(&mut interpreter, Some(614)), []);
        assert_eq!(
            at(&mut interpreter, None),
            [StockAction::ToggleKeyboardBacklight]
        );
        assert_eq!(at(&mut interpreter, Some(614)), []);
        assert_eq!(at(&mut interpreter, Some(800)), []);
        assert_eq!(at(&mut interpreter, None), []);
        assert_eq!(
            at(&mut interpreter, Some(200)),
            level(SliderKind::Brightness, 2)
        );
        assert_eq!(at(&mut interpreter, None), []);
        // Media buttons are still buttons.
        assert_eq!(at(&mut interpreter, Some(1_100)), []);
        assert_eq!(at(&mut interpreter, None), [StockAction::MediaPrevious]);
    }

    #[test]
    fn a_held_button_repeats_and_a_tap_steps_once() {
        let dimensions = DisplayDimensions::new(2_170, 60).unwrap();
        let ids = RequestIds { next: 2 };
        let mut session =
            RendererSession::new(dimensions, ids, StockCapabilities::default()).unwrap();
        session.set_level_buttons(LevelButtons {
            volume: true,
            ..LevelButtons::default()
        });
        let reported = DesktopState {
            capabilities: DesktopCapabilities::AUDIO,
            volume: Some(50),
            muted: false,
            display_off: false,
        };
        // The buttons stay when the desktop's state comes in.
        session.set_desktop_state(reported);
        let up = StockAction::StepVolume(StepDirection::Up);
        let mut touch = |ms, down: bool| {
            let contacts = if down {
                vec![contact(1, 2_050, 30)]
            } else {
                Vec::new()
            };
            let now = Duration::from_millis(ms);
            let input = &mut session.input;
            let actions = input
                .ingest_at(&input_frame(ms, contacts), None, now)
                .unwrap()
                .actions;
            (actions, input.take_repeat(now))
        };
        assert_eq!(touch(1_000, true), (vec![], None));
        assert_eq!(touch(1_100, false), (vec![up], None));
        assert_eq!(touch(2_000, true), (vec![], None));
        assert_eq!(touch(2_350, true), (vec![], Some(up)));
        assert_eq!(touch(2_360, true), (vec![], None));
        assert_eq!(touch(2_440, true), (vec![], Some(up)));
        // Letting go after that isn't one more.
        assert_eq!(touch(2_450, false), (vec![], None));

        let connection = inert_connection();
        session.now = Duration::from_secs(10);
        session.dispatch(up, &connection, None).unwrap();
        session.dispatch(up, &connection, None).unwrap();
        assert_eq!(session.levels.volume, Some(62));
        // A report from before the steps doesn't undo them.
        session.set_desktop_state(reported);
        assert_eq!(session.levels.volume, Some(62));
        // Not known: nothing to step from.
        session.levels.volume = None;
        session.dispatch(up, &connection, None).unwrap();
        assert_eq!(session.levels.volume, None);
    }

    fn input_frame(ms: u64, contacts: Vec<InputContact>) -> WireInputFrame {
        input(ms, false, contacts)
    }

    #[test]
    fn volume_reports_do_not_pull_back_a_slider_just_set() {
        let mut session = session();
        let connection = inert_connection();
        let reported = |volume| DesktopState {
            capabilities: DesktopCapabilities::AUDIO,
            volume: Some(volume),
            muted: false,
            display_off: false,
        };
        session.set_desktop_state(reported(70));
        assert_eq!(session.levels.volume, Some(70));
        session.now = Duration::from_secs(10);
        session
            .dispatch(
                StockAction::SetLevel(SliderKind::Volume, 30),
                &connection,
                None,
            )
            .unwrap();
        // A lagging report during the drag (or just after) is ignored...
        session.set_desktop_state(reported(55));
        assert_eq!(session.levels.volume, Some(30));
        // ...and a report once it has settled is shown.
        session.now = Duration::from_secs(10) + LIGHT_SETTLE;
        session.set_desktop_state(reported(31));
        assert_eq!(session.levels.volume, Some(31));
    }

    #[test]
    fn request_ids_skip_zero_and_pending_values_after_wrap() {
        let mut ids = RequestIds { next: u32::MAX };
        let mut pending = BTreeMap::new();
        pending.insert(u32::MAX, PendingRequest::TapKeys);

        assert_eq!(ids.next(&pending), Ok(1));
        assert_eq!(ids.next(&pending), Ok(2));
    }

    #[test]
    fn every_stock_action_has_the_exact_wire_key() {
        let expected = [
            (StockAction::Escape, KeyCode::Escape),
            (StockAction::Function(FunctionKey::F1), KeyCode::F1),
            (StockAction::Function(FunctionKey::F2), KeyCode::F2),
            (StockAction::Function(FunctionKey::F3), KeyCode::F3),
            (StockAction::Function(FunctionKey::F4), KeyCode::F4),
            (StockAction::Function(FunctionKey::F5), KeyCode::F5),
            (StockAction::Function(FunctionKey::F6), KeyCode::F6),
            (StockAction::Function(FunctionKey::F7), KeyCode::F7),
            (StockAction::Function(FunctionKey::F8), KeyCode::F8),
            (StockAction::Function(FunctionKey::F9), KeyCode::F9),
            (StockAction::Function(FunctionKey::F10), KeyCode::F10),
            (StockAction::Function(FunctionKey::F11), KeyCode::F11),
            (StockAction::Function(FunctionKey::F12), KeyCode::F12),
        ];
        for (action, key) in expected {
            assert_eq!(action_key(action), Some(key));
        }
    }
}
