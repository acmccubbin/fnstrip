//! Extras layer (double-tap Fn; stays until the next Fn press): runs each configured button's command and
//! keeps its on/off state.
//!
//! Commands run as the user with `sh -c` (this renderer is a user process; the hardware
//! service has no command action). Status commands only run while the extras row is
//! showing (every second), plus once at startup and after each tap, so the bar costs
//! nothing otherwise.
//!
//! [`LiveFaces`]: while the row shows, a lit camera button shows the camera picture (the
//! webcam service's preview file), a lit mic button a spectrum of the microphone, a lit
//! VPN button a graph of its traffic, and the meters (CPU, memory, disk, network, battery)
//! their graphs, under their icons. The meters keep sampling while the row is hidden (only
//! one plate's width of history, in memory), so it opens on full graphs. The battery button is lit while on external power
//! (unless it has its own status command).
//!
//! Custom buttons read their source in the same pass (see `custom`), and their faces are
//! handed over with a generation number, so the renderer redraws only when one changed.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{ExtraConfig, Press};
use crate::custom::{self, Face, Reader};
use crate::framebuffer::Rectangle;
use crate::live::{AudioFeed, AudioSource, CameraPreview};
use crate::meters::{self, Meter};
use crate::spectrum::{MIC_BAR_PITCH, MIC_INSET, Spectrum, draw_mic_spectrum};
use crate::stock_slice::ExtraIcon;
use crate::theme::{FaceTint, Theme};

const VISIBLE_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// A live feed whose process died (e.g. the webcam loopback had no picture yet) is
/// restarted after this long.
const FEED_RETRY: Duration = Duration::from_secs(1);
/// See [`run_at_login`].
const LOGIN_MARKER: &str = "fnstrip-at-login";
const LOGIN_ATTEMPTS: u32 = 15;
const LOGIN_RETRY: Duration = Duration::from_secs(2);
/// How often the meters sample (each sample is a 2 px column, so ~23 s fit a plate).
const METER_INTERVAL: Duration = Duration::from_millis(250);
enum Request {
    Visible(bool),
    Run(usize, Press),
    Refresh,
}

/// Handle to the extras worker thread. Cheap to clone.
#[derive(Clone)]
pub struct Extras {
    buttons: Arc<[ExtraConfig]>,
    icons: Arc<[ExtraIcon]>,
    requests: Sender<Request>,
    /// Bit `i` set: button `i` is lit.
    latest: Arc<Mutex<u16>>,
    /// The custom buttons' faces (by button), and how often they changed.
    faces: Arc<Mutex<Faces>>,
}

/// The custom buttons' latest faces, by button index (None: not custom, or nothing yet).
#[derive(Clone, Debug, Default)]
pub struct Faces {
    pub generation: u64,
    pub faces: Vec<Option<Face>>,
}

impl Extras {
    #[must_use]
    pub fn start(row: &str, buttons: Vec<ExtraConfig>) -> Self {
        let (requests, receiver) = mpsc::channel();
        let latest = Arc::new(Mutex::new(0));
        let faces = Arc::new(Mutex::new(Faces::default()));
        let icons = buttons.iter().map(|button| button.icon).collect();
        let buttons: Arc<[ExtraConfig]> = buttons.into();
        let worker = Worker {
            row: row.to_owned(),
            buttons: Arc::clone(&buttons),
            requests: requests.clone(),
            latest: Arc::clone(&latest),
            faces: Arc::clone(&faces),
            readers: buttons.iter().map(|_| Reader::default()).collect(),
        };
        thread::spawn(move || worker.run(&receiver));
        Self {
            buttons,
            icons,
            requests,
            latest,
            faces,
        }
    }

    /// Bit `i` set: button `i` sits at the right end of the row.
    #[must_use]
    pub fn sides(&self) -> u16 {
        crate::config::sides(&self.buttons)
    }

    /// The custom buttons' faces, if they changed since `generation`.
    #[must_use]
    pub fn faces_since(&self, generation: u64) -> Option<Faces> {
        let faces = self.faces.lock().unwrap_or_else(PoisonError::into_inner);
        (faces.generation != generation).then(|| faces.clone())
    }

    #[must_use]
    pub fn icons(&self) -> &[ExtraIcon] {
        &self.icons
    }

    #[must_use]
    pub fn buttons(&self) -> &[ExtraConfig] {
        &self.buttons
    }

    pub fn set_visible(&self, visible: bool) {
        let _ = self.requests.send(Request::Visible(visible));
    }

    pub fn run(&self, index: usize, press: Press) {
        let _ = self.requests.send(Request::Run(index, press));
    }

    /// The last probed state, bit `i` for button `i`.
    #[must_use]
    pub fn status(&self) -> u16 {
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Worker {
    /// The row's name, for the log.
    row: String,
    buttons: Arc<[ExtraConfig]>,
    requests: Sender<Request>,
    latest: Arc<Mutex<u16>>,
    faces: Arc<Mutex<Faces>>,
    readers: Vec<Reader>,
}

impl Worker {
    fn run(mut self, receiver: &mpsc::Receiver<Request>) {
        let mut visible = false;
        let mut last = self.probe();
        self.publish(last);
        loop {
            let request = if visible {
                receiver.recv_timeout(VISIBLE_POLL_INTERVAL)
            } else {
                receiver.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match request {
                Ok(Request::Visible(now_visible)) => {
                    visible = now_visible;
                    if !visible {
                        continue;
                    }
                }
                Ok(Request::Run(index, press)) => {
                    let Some(button) = self.buttons.get(index) else {
                        continue;
                    };
                    let Some(command) = button.command_for(press).map(str::to_owned) else {
                        continue;
                    };
                    let requests = self.requests.clone();
                    thread::spawn(move || {
                        run_command(&command);
                        let _ = requests.send(Request::Refresh);
                    });
                    continue;
                }
                Ok(Request::Refresh) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let status = self.probe();
            if status != last {
                last = status;
                self.publish(status);
            }
            if visible {
                self.read_faces();
            }
        }
    }

    /// Reads each custom button's source, and hands over the faces if any changed.
    fn read_faces(&mut self) {
        if !self.buttons.iter().any(|button| button.custom.is_some()) {
            return;
        }
        let now = custom::now();
        let faces: Vec<Option<Face>> = (1..)
            .zip(self.buttons.iter().zip(&mut self.readers))
            .map(|(number, (button, reader))| {
                let config = button.custom.as_ref()?;
                let (face, news) = reader.face(config, now);
                if let Some(news) = news {
                    eprintln!("fnstrip: row {}, button {number}: {news}", self.row);
                }
                Some(face)
            })
            .collect();
        let mut shared = self.faces.lock().unwrap_or_else(PoisonError::into_inner);
        if shared.faces != faces {
            shared.faces = faces;
            shared.generation += 1;
        }
    }

    fn probe(&self) -> u16 {
        (0..)
            .zip(self.buttons.iter())
            .filter(|(_, button)| match button.status.as_deref() {
                Some(status) => succeeds(status),
                None => button.icon == ExtraIcon::Battery && meters::on_external_power(),
            })
            .fold(0, |bits, (index, _)| bits | (1 << index))
    }

    fn publish(&self, status: u16) {
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }
}

/// The time to note for a sample of the meters at `now`, if one is due after the `last`: when it
/// was due, so that looking a little late each time doesn't slow the graphs down.
fn next_sample(last: Option<Instant>, now: Instant) -> Option<Instant> {
    let Some(last) = last else {
        return Some(now);
    };
    let late = now.duration_since(last).checked_sub(METER_INTERVAL)?;
    Some(if late < METER_INTERVAL {
        last + METER_INTERVAL
    } else {
        now
    })
}

fn shell(command: &str) -> Command {
    let mut shell = Command::new("sh");
    shell.arg("-c").arg(command).stdin(Stdio::null());
    crate::desktop_env::give(&mut shell);
    shell
}

fn succeeds(command: &str) -> bool {
    shell(command)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Runs `commands` (the buttons' `at_login`) once after each login: a file in
/// `$XDG_RUNTIME_DIR`, which goes when you log out, says that they have run. fnstrip restarting,
/// say for a changed config during a call, doesn't run them again.
pub fn run_at_login(commands: Vec<String>) {
    let Some(directory) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return;
    };
    if commands.is_empty() || !first_since_login(&Path::new(&directory).join(LOGIN_MARKER)) {
        return;
    }
    for command in commands {
        thread::spawn(move || {
            // What it needs, such as the sound system, may still be starting.
            for attempt in 1..=LOGIN_ATTEMPTS {
                let done = shell(&command).stdout(Stdio::null()).status();
                if done.is_ok_and(|status| status.success()) {
                    eprintln!("fnstrip: at login: `{command}`");
                    return;
                }
                if attempt < LOGIN_ATTEMPTS {
                    thread::sleep(LOGIN_RETRY);
                }
            }
            eprintln!("fnstrip: at login: `{command}` kept failing");
        });
    }
}

/// True the first time it's asked about `marker`, which it creates.
fn first_since_login(marker: &Path) -> bool {
    std::fs::File::create_new(marker).is_ok()
}

/// Runs a button's command; its stderr and any failure go to the journal.
fn run_command(command: &str) {
    match shell(command).stdout(Stdio::null()).status() {
        Ok(status) if status.success() => {}
        Ok(status) => eprintln!("fnstrip: `{command}` exited with {status}"),
        Err(error) => eprintln!("fnstrip: could not run `{command}`: {error}"),
    }
}

/// Feeds behind the live faces of lit camera, mic and VPN buttons and of the meters.
/// The camera and mic start when the extras row shows (with their button lit) and stop
/// when it hides or the button goes dark. The meters (and a lit VPN's graph) sample all
/// the time, so their graphs have history the moment the row shows.
#[derive(Default)]
pub(crate) struct LiveFaces {
    camera: Option<(u8, CameraPreview)>,
    mic: Option<Slot<(AudioFeed, Spectrum)>>,
    /// The speakers' spectrum on the play/pause button while media plays.
    speakers: Option<Slot<(AudioFeed, Spectrum)>>,
    meters: Vec<(u8, Meter)>,
    meters_sampled: Option<Instant>,
    /// The custom buttons' faces, and the generation they are from.
    custom: Faces,
    /// Bit `i` set: button `i` is lit, as last told by [`LiveFaces::sync`].
    on: u16,
    /// A meter took a sample since the last [`LiveFaces::take_fresh`].
    fresh: bool,
    /// Temperatures in °F (`temperature_unit = "f"`).
    fahrenheit: bool,
    /// Colours the faces follow.
    theme: Theme,
}

/// One button's feed; `None` after a failed start, retried after [`FEED_RETRY`].
struct Slot<T> {
    index: u8,
    feed: Option<T>,
    started: Instant,
}

impl LiveFaces {
    /// Starts or stops the feeds for this row state (`on`: bit `i` = button `i` lit) and
    /// returns the buttons that have a live face to draw (bit `i` = button `i`).
    pub(crate) fn sync(
        &mut self,
        visible: bool,
        buttons: &[ExtraConfig],
        on: u16,
        plate: (usize, usize),
    ) -> u16 {
        self.on = on;
        let lit = |wanted: ExtraIcon| {
            (0_u8..)
                .zip(buttons)
                .find(|&(index, button)| visible && button.icon == wanted && on & (1 << index) != 0)
                .map(|(index, _)| index)
        };
        let camera = lit(ExtraIcon::Camera);
        if self.camera.as_ref().map(|(index, _)| *index) != camera {
            self.camera = camera.map(|index| (index, CameraPreview::new()));
        }
        if let Some((_, preview)) = &mut self.camera {
            preview.refresh(plate.0 * plate.1 * 4);
        }
        let bars = plate.0.saturating_sub(2 * MIC_INSET) / MIC_BAR_PITCH;
        keep(
            &mut self.mic,
            lit(ExtraIcon::Mic),
            || AudioFeed::start(AudioSource::Input).map(|feed| (feed, Spectrum::new(bars))),
            |(feed, _)| feed.ended(),
        );
        self.sync_meters(buttons, on, plate.0);
        let mut live = if visible {
            self.meters
                .iter()
                .fold(0, |bits, (index, _)| bits | (1 << index))
                | (0..)
                    .zip(&self.custom.faces)
                    .filter(|(_, face)| face.is_some())
                    .fold(0, |bits, (index, _)| bits | (1 << index))
        } else {
            0
        };
        if let Some((index, preview)) = &self.camera
            && !preview.frame.is_empty()
        {
            live |= 1 << index;
        }
        if let Some(Slot {
            index,
            feed: Some(_),
            ..
        }) = &self.mic
        {
            live |= 1 << index;
        }
        live
    }

    /// Keeps a meter for every meter button and the lit VPN button, and samples them all
    /// every [`METER_INTERVAL`], whether or not the extras row shows: a double-tap on Fn
    /// then opens on graphs that already hold their history.
    fn sync_meters(&mut self, buttons: &[ExtraConfig], on: u16, width: usize) {
        let wanted = (0_u8..).zip(buttons).filter(|&(index, button)| {
            button.icon.is_meter() || (button.icon == ExtraIcon::Vpn && on & (1 << index) != 0)
        });
        if !wanted
            .clone()
            .map(|(index, _)| index)
            .eq(self.meters.iter().map(|(index, _)| *index))
        {
            let mut old = std::mem::take(&mut self.meters);
            self.meters = wanted
                .filter_map(|(index, button)| {
                    let kept = old
                        .iter()
                        .position(|(old_index, _)| *old_index == index)
                        .map(|position| old.swap_remove(position).1);
                    kept.or_else(|| {
                        Meter::new(button.icon, button.interface.as_deref(), width)
                            .map(|meter| meter.in_fahrenheit(self.fahrenheit))
                    })
                    .map(|meter| (index, meter))
                })
                .collect();
            self.meters_sampled = None;
        }
        let now = Instant::now();
        let Some(sampled) = next_sample(self.meters_sampled, now) else {
            return;
        };
        if self.meters.is_empty() {
            return;
        }
        self.meters_sampled = Some(sampled);
        for (_, meter) in &mut self.meters {
            meter.sample();
        }
        self.fresh = true;
    }

    /// Starts or stops the speakers' spectrum for the play/pause button (`playing`: media
    /// plays and the controls row shows). True while it has a feed to draw.
    pub(crate) fn sync_speakers(&mut self, playing: bool, width: usize) -> bool {
        let bars = width.saturating_sub(2 * MIC_INSET) / MIC_BAR_PITCH;
        keep(
            &mut self.speakers,
            playing.then_some(0),
            || AudioFeed::start(AudioSource::Speakers).map(|feed| (feed, Spectrum::new(bars))),
            |(feed, _)| feed.ended(),
        );
        matches!(self.speakers, Some(Slot { feed: Some(_), .. }))
    }

    /// Draws the speakers' spectrum into the play/pause plate of an XRGB8888 frame.
    pub(crate) fn draw_speakers(
        &mut self,
        pixels: &mut [u8],
        stride: usize,
        bounds: Rectangle,
        bar_width: u32,
    ) {
        let tint = self.theme.face_tint(bounds.x, bar_width);
        let Some(Slot {
            feed: Some((feed, spectrum)),
            ..
        }) = &mut self.speakers
        else {
            return;
        };
        let (left, top) = (bounds.x as usize, bounds.y as usize);
        let (width, height) = (bounds.width as usize, bounds.height as usize);
        let rows = pixels
            .chunks_exact_mut(stride)
            .skip(top)
            .take(height)
            .map(|row| &mut row[left * 4..(left + width) * 4]);
        if let Ok(samples) = feed.samples.lock() {
            spectrum.analyse(&samples);
        }
        spectrum.settle();
        draw_mic_spectrum(rows, spectrum, width, height, tint);
    }

    /// The generation of the custom faces it has (see [`Extras::faces_since`]).
    pub(crate) const fn custom_generation(&self) -> u64 {
        self.custom.generation
    }

    /// Takes newer custom faces.
    pub(crate) fn set_custom(&mut self, faces: Faces) {
        self.custom = faces;
    }

    /// Colours the faces in this theme's tint.
    pub(crate) const fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    /// Prints temperatures in °F instead of °C, from the next meters made (set at start).
    pub(crate) const fn set_fahrenheit(&mut self, fahrenheit: bool) {
        self.fahrenheit = fahrenheit;
    }

    /// The battery meter's charge in quarters, once it has a reading.
    pub(crate) fn battery_bars(&self) -> Option<u8> {
        self.meters
            .iter()
            .find_map(|(_, meter)| meter.battery_bars())
    }

    /// True once after the meters took a sample, so their faces need a redraw.
    pub(crate) const fn take_fresh(&mut self) -> bool {
        let fresh = self.fresh;
        self.fresh = false;
        fresh
    }

    /// True while a face changes continuously (camera picture, mic spectrum).
    pub(crate) const fn animating(&self) -> bool {
        self.camera.is_some()
            || matches!(self.mic, Some(Slot { feed: Some(_), .. }))
            || matches!(self.speakers, Some(Slot { feed: Some(_), .. }))
    }

    /// Draws button `index`'s live face into its plate rectangle of an XRGB8888 frame
    /// `bar_width` pixels wide, in the theme's tint.
    pub(crate) fn draw(
        &mut self,
        pixels: &mut [u8],
        stride: usize,
        index: u8,
        bounds: Rectangle,
        bar_width: u32,
    ) {
        let tint = self.theme.face_tint(bounds.x, bar_width);
        let (left, top) = (bounds.x as usize, bounds.y as usize);
        let (width, height) = (bounds.width as usize, bounds.height as usize);
        let rows = pixels
            .chunks_exact_mut(stride)
            .skip(top)
            .take(height)
            .map(|row| &mut row[left * 4..(left + width) * 4]);
        if let Some((camera_index, preview)) = &self.camera
            && *camera_index == index
        {
            let frame = &preview.frame;
            if frame.len() != width * height * 4 {
                return;
            }
            for (row, source) in rows.zip(frame.chunks_exact(width * 4)) {
                row.copy_from_slice(source);
                // A picture keeps its colours, except grey for mono.
                if tint == FaceTint::Grey {
                    for pixel in row.as_chunks_mut::<4>().0 {
                        *pixel = tint.apply(*pixel);
                    }
                }
            }
        } else if let Some(Slot {
            index: mic_index,
            feed: Some((feed, spectrum)),
            ..
        }) = &mut self.mic
            && *mic_index == index
        {
            if let Ok(samples) = feed.samples.lock() {
                spectrum.analyse(&samples);
            }
            spectrum.settle();
            draw_mic_spectrum(rows, spectrum, width, height, tint);
        } else if let Some(Some(face)) = self.custom.faces.get(usize::from(index)) {
            let lit = (self.on & (1 << index) != 0).then(|| {
                let colour = self.theme.plate_colour(self.theme.lit, bounds.x, bar_width);
                [colour.blue, colour.green, colour.red, 0]
            });
            face.draw(rows, width, height, tint, lit);
        } else if let Some((_, meter)) = self.meters.iter_mut().find(|(i, _)| *i == index) {
            meter.set_tint(tint);
            meter.draw(rows, width, height);
        }
    }
}

/// Keeps `slot` on button `wanted` (or empty), restarting a dead feed after a pause.
fn keep<T>(
    slot: &mut Option<Slot<T>>,
    wanted: Option<u8>,
    start: impl Fn() -> Option<T>,
    ended: impl Fn(&mut T) -> bool,
) {
    if slot.as_ref().map(|slot| slot.index) != wanted {
        // Drop (and stop) the old feed before starting a new one.
        *slot = None;
        *slot = wanted.map(|index| Slot {
            index,
            feed: start(),
            started: Instant::now(),
        });
        return;
    }
    if let Some(slot) = slot
        && slot.feed.as_mut().is_none_or(&ended)
        && slot.started.elapsed() >= FEED_RETRY
    {
        slot.feed = None;
        slot.feed = start();
        slot.started = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn meters_keep_their_pace_when_looked_at_late() {
        let start = Instant::now();
        let after = |millis| start + Duration::from_millis(millis);
        assert_eq!(next_sample(None, start), Some(start));
        assert_eq!(next_sample(Some(start), after(249)), None);
        // Looking every 40 ms, 10 s still take 40 samples.
        let (mut last, mut samples) = (start, 0);
        for look in (0..=10_000).step_by(40) {
            if let Some(sampled) = next_sample(Some(last), after(look)) {
                last = sampled;
                samples += 1;
            }
        }
        assert_eq!(samples, 40);
        // After a long gap (sleep), it doesn't catch up.
        assert_eq!(next_sample(Some(start), after(60_000)), Some(after(60_000)));
    }

    #[test]
    fn a_login_counts_once() {
        let marker = std::env::temp_dir().join(format!("fnstrip-login-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        assert!(first_since_login(&marker));
        assert!(!first_since_login(&marker), "fnstrip restarted");
        std::fs::remove_file(&marker).unwrap();
        assert!(first_since_login(&marker), "logged in again");
        std::fs::remove_file(&marker).unwrap();
    }

    #[test]
    fn a_custom_button_goes_live_once_the_row_shows() {
        let (config, problems) = Config::parse(
            "[[extras]]\nicon = \"custom\"\nsource_command = \"echo a=9\"\nbar1 = \"{a}\"\n",
        );
        assert!(problems.is_empty(), "{problems:?}");
        let extras = Extras::start("main", config.extras);
        let mut live = LiveFaces::default();
        assert_eq!(live.sync(true, extras.buttons(), 0, (182, 60)), 0);
        assert!(extras.faces_since(0).is_none(), "nothing is read before");
        extras.set_visible(true);
        let deadline = Instant::now() + Duration::from_secs(5);
        let faces = loop {
            if let Some(faces) = extras.faces_since(live.custom_generation()) {
                break faces;
            }
            assert!(Instant::now() < deadline, "no face came");
            thread::sleep(Duration::from_millis(10));
        };
        live.set_custom(faces);
        assert!(extras.faces_since(live.custom_generation()).is_none());
        assert_eq!(live.sync(true, extras.buttons(), 0, (182, 60)), 1);
        assert_eq!(live.sync(false, extras.buttons(), 0, (182, 60)), 0);
        let mut pixels = vec![0; 200 * 60 * 4];
        let bounds = Rectangle {
            x: 10,
            y: 0,
            width: 182,
            height: 60,
        };
        live.draw(&mut pixels, 200 * 4, 0, bounds, 200);
        assert!(pixels[10 * 4..].iter().any(|&value| value != 0));
        assert!(pixels[..10 * 4].iter().all(|&value| value == 0));
    }
}
