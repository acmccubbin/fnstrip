//! The bar's own screensaver, which shows while the desktop's does (`screensaver`). What it
//! shows is in `scenes`, or in `effects` for Omarchy's; `saver_page` is where it's chosen.
//!
//! Whether the desktop's is running is asked on a thread: of the `screensaver_status` command,
//! if the config has one, or else of Hyprland, where a screensaver such as Omarchy's is a layer
//! with that name.

pub(crate) mod effects;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::thread::{self, Thread};
use std::time::Duration;

use crate::config::{self, SaverArt, SaverColours};
use crate::lock::{ask_command, hyprland};
use crate::scenes::Scenes;
use crate::theme::Theme;

/// How often to ask while it isn't running, and while it is: the bar should be back at once.
const STOPPED_INTERVAL: Duration = Duration::from_secs(1);
const RUNNING_INTERVAL: Duration = Duration::from_millis(250);
/// This many questions in a row without an answer mean that it isn't running. Hyprland takes a
/// moment to answer when the screen goes off or on, which shouldn't end it.
const MAX_UNANSWERED: u8 = 8;

const STOPPED: u8 = 0;
const RUNNING: u8 = 1;
const CLOSED: u8 = 2;

/// Handle to the thread that asks, while it's wanted. Dropped, it ends.
pub(crate) struct SaverWatch {
    state: Arc<AtomicU8>,
    wanted: Arc<AtomicBool>,
    thread: Thread,
}

impl SaverWatch {
    pub(crate) fn start(command: Option<String>) -> Option<Self> {
        Self::with(move || match &command {
            Some(command) => ask_command(command, None).ok(),
            None => ask_hyprland(),
        })
    }

    fn with(mut ask: impl FnMut() -> Option<bool> + Send + 'static) -> Option<Self> {
        let state = Arc::new(AtomicU8::new(STOPPED));
        let wanted = Arc::new(AtomicBool::new(false));
        let (shared, asking) = (Arc::clone(&state), Arc::clone(&wanted));
        let thread = thread::Builder::new()
            .name("fnstrip-saver".into())
            .spawn(move || {
                let mut unanswered = 0;
                loop {
                    let was = shared.load(Ordering::SeqCst);
                    if was == CLOSED {
                        return;
                    }
                    let asks = asking.load(Ordering::SeqCst);
                    let runs = asks && next(ask(), was == RUNNING, &mut unanswered);
                    // Unless it was closed meanwhile.
                    let _ = shared.compare_exchange(
                        was,
                        if runs { RUNNING } else { STOPPED },
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    );
                    if !asks {
                        thread::park();
                    } else if runs {
                        thread::park_timeout(RUNNING_INTERVAL);
                    } else {
                        thread::park_timeout(STOPPED_INTERVAL);
                    }
                }
            })
            .map_err(|error| eprintln!("fnstrip: screensaver: {error}"))
            .ok()?;
        Some(Self {
            state,
            wanted,
            thread: thread.thread().clone(),
        })
    }

    /// Whether to ask at all: the bar's screensaver is on.
    pub(crate) fn want(&self, wanted: bool) {
        if self.wanted.swap(wanted, Ordering::SeqCst) != wanted {
            self.thread.unpark();
        }
    }

    /// Whether the desktop's screensaver is running.
    pub(crate) fn runs(&self) -> bool {
        self.wanted.load(Ordering::SeqCst) && self.state.load(Ordering::SeqCst) == RUNNING
    }
}

impl Drop for SaverWatch {
    fn drop(&mut self) {
        self.state.store(CLOSED, Ordering::SeqCst);
        self.thread.unpark();
    }
}

fn next(answer: Option<bool>, was: bool, unanswered: &mut u8) -> bool {
    if let Some(runs) = answer {
        *unanswered = 0;
        return runs;
    }
    *unanswered = unanswered.saturating_add(1);
    was && *unanswered < MAX_UNANSWERED
}

/// None: there's no Hyprland, or it doesn't answer.
pub(crate) fn ask_hyprland() -> Option<bool> {
    hyprland("j/layers", |answer| parse_layers(&answer))
}

/// Whether a layer's `"namespace"` says it's a screensaver (Omarchy's:
/// `org.omarchy.screensaver`).
fn parse_layers(answer: &str) -> Option<bool> {
    if !answer.trim_start().starts_with('{') {
        return None;
    }
    Some(answer.split("\"namespace\"").skip(1).any(|rest| {
        rest.split('"')
            .nth(1)
            .is_some_and(|name| name.to_ascii_lowercase().contains("screensaver"))
    }))
}

/// To try one without waiting for the desktop's screensaver: while
/// `$XDG_RUNTIME_DIR/fnstrip-saver` exists, the bar's runs, as it says (see [`Look::tried`]).
pub(crate) fn trial() -> Option<String> {
    let path = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("fnstrip-saver");
    std::fs::read_to_string(path).ok()
}

/// What to show, and how.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Look {
    pub(crate) art: SaverArt,
    /// In percent.
    pub(crate) speed: u32,
    pub(crate) colours: SaverColours,
    /// The only effects of Omarchy's to show; none: a choice of them.
    pub(crate) effects: Vec<String>,
}

impl Look {
    /// As [`Self::tried`] reads it.
    pub(crate) fn words(&self) -> String {
        let art = config::saver_art_text((self.art, self.speed));
        if self.art == SaverArt::Omarchy {
            return std::iter::once(&art)
                .chain(&self.effects)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
        }
        match self.colours {
            SaverColours::Own => art,
            _ => format!("{art} {}", self.colours.text()),
        }
    }

    /// Words as in the config: a screensaver, such as `plasma:0.5`, or effects, and colours.
    pub(crate) fn tried(words: &str) -> Self {
        let mut look = Self {
            art: SaverArt::Omarchy,
            speed: 100,
            colours: SaverColours::Own,
            effects: Vec::new(),
        };
        for word in words.split_whitespace() {
            if let Some(colour) = config::hex_colour(word) {
                match &mut look.colours {
                    SaverColours::These(colours) => colours.push(colour),
                    other => *other = SaverColours::These(vec![colour]),
                }
            } else if let Some(colours) = SaverColours::named(word) {
                look.colours = colours;
            } else if let Some((art, speed)) = config::saver_art(word) {
                (look.art, look.speed) = (art, speed);
            } else {
                look.effects.push(word.to_owned());
            }
        }
        look
    }
}

pub(crate) struct BarSaver {
    look: Look,
    width: usize,
    scenes: Option<Scenes>,
    effects: Option<effects::Effects>,
}

impl BarSaver {
    pub(crate) const fn new(look: Look, width: u32) -> Self {
        Self {
            look,
            width: width as usize,
            scenes: None,
            effects: None,
        }
    }

    pub(crate) fn tried(words: &str, width: u32) -> Self {
        Self::new(Look::tried(words), width)
    }

    /// It isn't showing: ends what runs for it.
    pub(crate) fn rest(&mut self) {
        self.effects = None;
        self.scenes = None;
    }

    /// Draws the whole bar, `since` its start.
    pub(crate) fn draw(&mut self, pixels: &mut [u8], stride: usize, since: Duration, theme: Theme) {
        let height = pixels.len() / stride;
        if self.look.art == SaverArt::Omarchy {
            if self.effects.is_none() {
                self.effects = effects::Effects::start(self.width, height, &self.look.effects);
            }
            match &self.effects {
                Some(effects) if effects.draw(pixels, stride) => return,
                // There's none of it here.
                _ => self.look.art = SaverArt::Plasma,
            }
        }
        let (width, look) = (self.width, &self.look);
        self.scenes
            .get_or_insert_with(|| Scenes::new(width, height, &look.colours, theme))
            .draw(look.art, pixels, since, look.speed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_screensaver_among_hyprlands_layers() {
        let layers = |name: &str| {
            format!(
                "{{\"eDP-1\": {{\"levels\": {{\"0\": [{{\"address\": \"0x1\", \"namespace\": \
                 \"omarchy-background\"}}], \"3\": [{{\"namespace\": \"{name}\", \"pid\": 7}}]}}}}}}"
            )
        };
        assert_eq!(parse_layers(&layers("org.omarchy.screensaver")), Some(true));
        assert_eq!(parse_layers(&layers("omarchy-bar")), Some(false));
        assert_eq!(parse_layers("{}"), Some(false));
        assert_eq!(parse_layers("unknown request"), None);
        assert_eq!(parse_layers(""), None);
    }

    #[test]
    fn asks_only_while_its_wanted() {
        let (asked, heard) = std::sync::mpsc::channel();
        let watch = SaverWatch::with(move || {
            let _ = asked.send(());
            Some(true)
        })
        .unwrap();
        assert!(heard.recv_timeout(Duration::from_millis(100)).is_err());
        watch.want(true);
        assert!(heard.recv_timeout(Duration::from_secs(2)).is_ok());
        assert!(heard.recv_timeout(Duration::from_secs(2)).is_ok());
        assert!(watch.runs());
        watch.want(false);
        assert!(!watch.runs());
        drop(watch);
        // Its thread is gone, and what it asked with.
        while heard.recv_timeout(Duration::from_secs(2)).is_ok() {}
        assert_eq!(
            heard.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        );
    }

    #[test]
    fn a_moment_without_answers_doesnt_end_it_but_more_do() {
        let mut unanswered = 0;
        assert!(!next(None, false, &mut unanswered));
        assert!(next(Some(true), false, &mut unanswered));
        for _ in 1..MAX_UNANSWERED {
            assert!(next(None, true, &mut unanswered));
        }
        assert!(!next(None, true, &mut unanswered));
        assert!(!next(Some(false), true, &mut unanswered));
    }

    #[test]
    fn each_fills_the_bar_and_moves() {
        for name in [
            "plasma",
            "ribbons",
            "starfield",
            "fire",
            "plasma:0.5 #203040 #ff8800",
            "plasma theme",
        ] {
            let mut saver = BarSaver::tried(name, 200);
            assert_ne!(saver.look.art, SaverArt::Omarchy);
            let mut frame = |ms| {
                let mut pixels = vec![0; 200 * 60 * 4];
                saver.draw(&mut pixels, 800, Duration::from_millis(ms), Theme::DEFAULT);
                pixels
            };
            let _ = frame(0);
            let first = frame(500);
            assert!(first.iter().any(|byte| *byte > 0), "{name}");
            assert_ne!(first, frame(1_000), "{name}");
        }
    }

    #[test]
    fn a_trial_is_a_screensaver_or_effects() {
        let look = Look::tried("fire:2 #102030");
        assert_eq!((look.art, look.speed), (SaverArt::Fire, 200));
        assert_eq!(look.colours, SaverColours::These(vec![[0x10, 0x20, 0x30]]));
        assert_eq!(Look::tried("plasma theme").colours, SaverColours::Theme);
        let look = Look::tried("rain:3 beams");
        assert_eq!(look.art, SaverArt::Omarchy);
        assert_eq!(look.effects, ["rain:3", "beams"]);
    }
}
