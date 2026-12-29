//! User configuration: `$XDG_CONFIG_HOME/fnstrip/config.toml` (else `~/.config/...`).
//!
//! The format is a TOML subset, parsed here so the crate stays std-only: `# comments`,
//! `[[button]]` (or `[[extras]]`, its name up to 0.9.0) table-array headers, a `[colors]` table, and `key = "basic"` or
//! `key = 'literal'` string values (basic strings take `\"`, `\\`, `\n`, `\t`), or
//! `true`/`false` for the on/off settings.
//!
//! Parsing is lenient, so a typo or a config written for a newer fnstrip costs only that
//! line: each problem is logged with its line number (in the user journal) and skipped, and
//! the rest of the file applies. Only a missing or unreadable file falls back to the
//! built-in default (`config/default.toml`).
//!
//! Compatibility: settings are only ever added. A renamed one keeps its old name working,
//! with a warning, for at least one minor release.

use std::env;
use std::fmt;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::stock_slice::{ExtraIcon, LevelButtons, MAX_EXTRAS};
use crate::theme::Theme;

/// Every setting of `config.toml` that isn't a button's, in the order `config/default.toml`
/// explains them, each at its default.
pub(crate) const SETTINGS: [(&str, &str); 20] = [
    ("default_row", "\"controls\""),
    ("display_brightness", "\"slider\""),
    ("keyboard_brightness", "\"slider\""),
    ("volume", "\"slider\""),
    // Not "extras", which a row file of yours can have as its name.
    ("double_tap", "\"main\""),
    ("fn_hold", "\"stay\""),
    ("startup_animation", "\"on\""),
    ("temperature_unit", "\"c\""),
    ("locked_status", "\"auto\""),
    ("locked_clock", "\"%H:%M\""),
    ("screensaver", "\"off\""),
    ("screensaver_colors", "\"auto\""),
    ("screensaver_effects", "\"auto\""),
    ("screensaver_status", "\"auto\""),
    ("dark_with_screen", "\"on\""),
    ("touch_activity", "\"auto\""),
    ("bar_brightness", "100"),
    ("dim_after", "\"60s\""),
    ("dim_brightness", "40"),
    ("theme", "\"default\""),
];

/// The built-in default config, as text (`fnstrip --print-default-config`).
pub const DEFAULT_CONFIG: &str = include_str!("../config/default.toml");

#[derive(Clone, Debug, Eq, PartialEq)]
#[allow(clippy::struct_excessive_bools, reason = "independent on/off settings")]
pub struct Config {
    /// Esc + F1–F12 show with Fn up, instead of the controls (`default_row = "function"`).
    pub function_row_first: bool,
    /// The controls row's sliders that are buttons instead (`display_brightness`,
    /// `keyboard_brightness` and `volume`).
    pub level_buttons: LevelButtons,
    /// Fn held by itself and let go keeps the row it shows, until a tap (not with `fn_hold = "back"`).
    pub fn_hold_stays: bool,
    /// The row that a double-tap of Fn shows, by name (`double_tap`).
    pub double_tap: String,
    /// The light show when the renderer starts (`startup_animation = "on"`, the default).
    pub startup_animation: bool,
    /// Buttons of the extras row (double-tap Fn), left to right.
    pub extras: Vec<ExtraConfig>,
    /// The rows after it, one from each file in `rows/`.
    pub rows: Vec<RowConfig>,
    /// Colours: `theme = "mono"`, then any `[colors]` overrides.
    pub theme: Theme,
    /// The temperature meter in °F (`temperature_unit = "f"`); °C by default.
    pub fahrenheit: bool,
    /// How to tell that the computer is locked, which locks the bar (`locked_status`).
    pub locked_status: LockedStatus,
    /// The bar is dark while the screen is off (`dark_with_screen = "on"`, the default).
    pub dark_with_screen: bool,
    /// What the bar shows while the desktop's screensaver runs (`screensaver`); None: the bar.
    /// With its speed in percent.
    pub screensaver: Option<(SaverArt, u32)>,
    /// Its colours (`screensaver_colors`).
    pub screensaver_colors: SaverColours,
    /// The only effects `"omarchy"` may show (`screensaver_effects`); empty: fnstrip's choice.
    pub screensaver_effects: Vec<String>,
    /// The command that says whether it runs (`screensaver_status`); None: Hyprland is asked.
    pub screensaver_status: Option<String>,
    /// How the desktop hears that the bar is being touched (`touch_activity`).
    pub touch_activity: TouchActivity,
    /// How brightly the bar shows, in percent (`bar_brightness`).
    pub bar_brightness: u8,
    /// Without input for this long, the bar dims (`dim_after`); None: never.
    pub dim_after: Option<Duration>,
    /// What it dims to, in percent (`dim_brightness`); never brighter than `bar_brightness`.
    pub dim_brightness: u8,
    /// The locked bar's clock, in `date`'s format (`locked_clock`); empty: none.
    pub locked_clock: String,
    /// An old file that made the menu (`menu = true`), and its name, which buttons may open. It
    /// has no buttons of its own.
    pub menu_file: Option<RowConfig>,
    /// Settings that only a file in `rows/` has.
    pub row: RowSettings,
}

/// What says whether the computer is locked.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum LockedStatus {
    /// Hyprland, or else logind's `LockedHint`.
    #[default]
    Auto,
    /// Nothing: the bar never locks.
    Off,
    /// A command, run with `sh -c`: exit status 0 means locked.
    Command(String),
}

const SAVER_STATUS: &str = "screensaver_status must be \"auto\" or a command";

const SAVERS: &str = "screensaver must be \"off\", \"plasma\", \"ribbons\", \"starfield\", \"fire\" \
                      or \"omarchy\"; all but the last can have a speed, such as \"plasma:0.5\"";

/// One of the bar's screensavers and its speed in percent, such as `plasma:0.5`.
pub(crate) fn saver_art(text: &str) -> Option<(SaverArt, u32)> {
    let (name, speed) = text.split_once(':').unwrap_or((text, "1"));
    let art = SaverArt::ALL.into_iter().find(|art| art.name() == name)?;
    if art == SaverArt::Omarchy && text != name {
        return None;
    }
    Some((art, saver_speed(speed)?))
}

/// As [`saver_art`] reads it.
pub(crate) fn saver_art_text((art, speed): (SaverArt, u32)) -> String {
    let name = art.name();
    match (speed / 100, speed % 100) {
        (1, 0) => name.to_owned(),
        (whole, part) => format!("{name}:{whole}.{part:02}"),
    }
}

/// From 0.1 to 8, in percent.
pub(crate) fn saver_speed(text: &str) -> Option<u32> {
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(whole) || !digits(part) || part.len() > 2 {
        return None;
    }
    let part: u32 = format!("{part:0<2}").parse().ok()?;
    let percent = whole.parse::<u32>().ok()?.checked_mul(100)? + part;
    (10..=800).contains(&percent).then_some(percent)
}

/// `#rrggbb` as red, green, blue.
pub(crate) fn hex_colour(text: &str) -> Option<[u8; 3]> {
    crate::theme::parse_hex(text).map(|colour| [colour.red, colour.green, colour.blue])
}

/// `screensaver_colors`.
pub(crate) fn saver_colours(text: &str) -> Result<SaverColours, String> {
    if let Some(named) = SaverColours::named(text.trim()) {
        return Ok(named);
    }
    let colours: Option<Vec<_>> = text.split_whitespace().map(hex_colour).collect();
    colours
        .filter(|colours| !colours.is_empty())
        .map(SaverColours::These)
        .ok_or_else(|| {
            "screensaver_colors must be \"auto\", \"rainbow\", \"ocean\", \"sunset\", \"theme\", or \
             colours with spaces between them, such as \"#1a1b26 #7aa2f7\""
                .to_owned()
        })
}

/// The names in `screensaver_effects`; none for "auto".
fn effect_names(names: &str) -> Result<Vec<String>, String> {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || " :.".contains(c);
    if !names.chars().all(plain) {
        return Err(
            "screensaver_effects must be \"auto\" or names of effects, with spaces between them, \
             such as \"rain beams\""
                .into(),
        );
    }
    let names = names.split_whitespace().filter(|name| *name != "auto");
    Ok(names.map(str::to_owned).collect())
}

/// The colours of the bar's screensavers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SaverColours {
    /// Each its own.
    Own,
    /// Those of the bar's theme.
    Theme,
    /// Red, green, blue.
    These(Vec<[u8; 3]>),
}

const OCEAN: [[u8; 3]; 5] = [
    [2, 11, 58],
    [3, 83, 164],
    [18, 181, 166],
    [72, 202, 228],
    [90, 44, 160],
];
const SUNSET: [[u8; 3]; 4] = [[43, 10, 61], [181, 23, 158], [255, 93, 58], [255, 182, 39]];
const RAINBOW: [[u8; 3]; 6] = [
    [255, 26, 26],
    [255, 255, 26],
    [26, 255, 26],
    [26, 255, 255],
    [26, 26, 255],
    [255, 26, 255],
];

impl SaverColours {
    /// In the order the bar's Screensaver page has them.
    pub const NAMES: [&'static str; 5] = ["auto", "rainbow", "ocean", "sunset", "theme"];

    /// "yours": colours that have no name.
    #[must_use]
    pub fn name(&self) -> &'static str {
        Self::NAMES
            .into_iter()
            .find(|name| Self::named(name).as_ref() == Some(self))
            .unwrap_or("yours")
    }

    /// As in the config.
    pub(crate) fn text(&self) -> String {
        match self {
            Self::These(colours) if self.name() == "yours" => colours
                .iter()
                .map(|[red, green, blue]| format!("#{red:02x}{green:02x}{blue:02x}"))
                .collect::<Vec<_>>()
                .join(" "),
            _ => self.name().to_owned(),
        }
    }

    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "auto" => Self::Own,
            "theme" => Self::Theme,
            "ocean" => Self::These(OCEAN.to_vec()),
            "sunset" => Self::These(SUNSET.to_vec()),
            "rainbow" => Self::These(RAINBOW.to_vec()),
            _ => return None,
        })
    }
}

/// The bar's screensavers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaverArt {
    Plasma,
    Ribbons,
    Starfield,
    Fire,
    /// Omarchy's own text and effects.
    Omarchy,
}

impl SaverArt {
    /// In the order the bar's Screensaver page has them.
    pub const ALL: [Self; 5] = [
        Self::Plasma,
        Self::Ribbons,
        Self::Starfield,
        Self::Fire,
        Self::Omarchy,
    ];

    /// As the config has it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Plasma => "plasma",
            Self::Ribbons => "ribbons",
            Self::Starfield => "starfield",
            Self::Fire => "fire",
            Self::Omarchy => "omarchy",
        }
    }

    /// As its button has it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Plasma => "Plasma",
            Self::Ribbons => "Ribbons",
            Self::Starfield => "Starfield",
            Self::Fire => "Fire",
            Self::Omarchy => "Omarchy",
        }
    }
}

/// What a touch of the bar does so that it counts as using the computer.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum TouchActivity {
    /// Starts Hyprland's idle timers afresh; nothing on other desktops.
    #[default]
    Auto,
    Off,
    /// A command, run with `sh -c`.
    Command(String),
}

/// Hours and minutes, 0 to 24.
const DEFAULT_CLOCK: &str = "%H:%M";

/// What a file in `rows/` says about its row, above its buttons.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RowSettings {
    /// What a menu calls the row; by default its file's name.
    pub title: Option<String>,
    /// The file is a menu, which up to 0.7.0 was how to have one. fnstrip always has one now,
    /// so the file does nothing (see [`Config::menu_file`]).
    pub menu: bool,
}

/// Another row of buttons: a file in `~/.config/fnstrip/rows/`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RowConfig {
    pub file: PathBuf,
    /// The file's name without `.toml`, or a number in front that only sets its place
    /// ("radio" for `2-radio.toml`), so moving a row doesn't break what opens it. A subrow
    /// has its parent's in front: "agents/claude" for `agents/1-claude.toml`.
    pub name: String,
    pub settings: RowSettings,
    pub extras: Vec<ExtraConfig>,
}

impl RowConfig {
    /// The row this one is a subrow of.
    #[must_use]
    pub fn parent(&self) -> Option<&str> {
        self.name.rsplit_once('/').map(|(parent, _)| parent)
    }

    /// What a menu calls the row: its `title`, or its name as words ("Home lights" for
    /// `home-lights`).
    #[must_use]
    pub fn title(&self) -> String {
        let title = self.settings.title.as_deref().unwrap_or_default();
        if !title.trim().is_empty() {
            return title.to_owned();
        }
        let name = self.name.rsplit('/').next().unwrap_or_default();
        let words = name.replace(['-', '_'], " ");
        let mut letters = words.chars();
        letters
            .next()
            .map(|first| first.to_uppercase().chain(letters).collect())
            .unwrap_or_default()
    }
}

/// The menu's button for the row called `name`.
fn menu_button(name: &str, title: &str) -> ExtraConfig {
    // A name, not a template: nothing in it is a value to fill in. What's too long for the
    // button is cut when it's drawn.
    let label = title
        .replace('{', "(")
        .replace('}', ")")
        .replace(|char: char| char.is_control() && char != '\n', " ");
    ExtraConfig {
        icon: ExtraIcon::Custom,
        command: String::new(),
        hold_command: None,
        double_tap_command: None,
        opens: Some(name.to_owned()),
        status: None,
        interface: None,
        right: false,
        at_login: None,
        custom: Some(CustomConfig {
            source: CustomSource::None,
            label: Some(label),
            image: None,
            rows: Vec::new(),
            warn: None,
            alert: None,
            stale: None,
            every: None,
        }),
    }
}

/// What `opens` calls the bar's Screensaver page, unless a row has that name.
pub const SAVER_ROW: &str = "screensaver";
/// What `opens` calls the menu, unless a row has that name.
pub const MENU_ROW: &str = "menu";
/// The row in `config.toml` itself, and what `opens` and `double_tap` called it up to 0.9.0.
pub const MAIN_ROW: &str = "main";
/// What they call it since, unless a row has that name.
pub const EXTRAS_ROW: &str = "extras";
/// What `opens` calls the bar's own rows, as `default_row` does, unless a row has that name.
pub const CONTROLS_ROW: &str = "controls";
pub const FUNCTION_ROW: &str = "function";
/// Said of a name that this fnstrip doesn't know: the file may be from someone with a newer one.
pub(crate) const MAYBE_NEWER: &str = "a typo or for a newer fnstrip";

/// How `[[button]]` was written up to 0.9.0. It still works.
const OLD_BUTTON: &str = "[[extras]]";
const BUTTON: &str = "[[button]]";

fn is_old_button(line: &str) -> bool {
    strip_comment(line).trim() == OLD_BUTTON
}

/// Whether a button in `text`, a config or row file, starts with the older name.
pub(crate) fn has_old_buttons(text: &str) -> bool {
    text.lines().any(is_old_button)
}

/// `text` with the newer name for its buttons, and in its comments, but for one that's about both
/// names. Nothing else changes.
pub(crate) fn with_new_buttons(text: &str) -> String {
    let lines = text.split_inclusive('\n').map(|line| {
        let comment = line.trim_start().starts_with('#') && !line.contains(BUTTON);
        if is_old_button(line) || comment {
            line.replace(OLD_BUTTON, BUTTON)
        } else {
            line.to_owned()
        }
    });
    lines.collect()
}

/// The rows by name, for a message: the one in `config.toml` by its newer name, if that's free.
pub(crate) fn names_shown(rows: &[&str]) -> String {
    let taken = rows.contains(&EXTRAS_ROW);
    let shown = rows.iter().map(|&row| {
        if row == MAIN_ROW && !taken {
            EXTRAS_ROW
        } else {
            row
        }
    });
    shown.collect::<Vec<_>>().join(", ")
}

/// What the menu calls it.
const MAIN_TITLE: &str = "Extras";

/// Most rows read from one folder, besides the menu: as many as it has room for.
pub const MAX_ROWS: usize = MAX_EXTRAS;

/// A mistake in one of the config's files.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileProblem {
    pub path: PathBuf,
    pub message: String,
}

impl fmt::Display for FileProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let line = format!("{}: {}", self.path.display(), self.message);
        formatter.write_str(&printable(&line))
    }
}

/// `text` for a terminal or the log: a file's name can hold control characters, which could
/// move the cursor or change colours there.
#[must_use]
pub fn printable(text: &str) -> String {
    text.replace(|char: char| char.is_control() && char != '\n', "?")
}

/// The largest config or row file that's read; the longest example is under 10 KB.
const MAX_FILE: u64 = 1 << 20;

/// A config or row file's text, or why not. A file far too large to be one isn't read whole.
fn read_text(path: &Path) -> io::Result<String> {
    let mut text = Vec::new();
    fs::File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut text)?;
    if text.len() as u64 > MAX_FILE {
        return Err(io::Error::other("larger than 1 MB"));
    }
    String::from_utf8(text).map_err(|_| io::Error::other("not UTF-8 text"))
}

/// The ways to press a button.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Press {
    Tap,
    Hold,
    DoubleTap,
}

impl ExtraConfig {
    /// What this kind of press runs, if anything.
    #[must_use]
    pub fn command_for(&self, press: Press) -> Option<&str> {
        match press {
            Press::Tap => Some(self.command.as_str()),
            Press::Hold => self.hold_command.as_deref(),
            Press::DoubleTap => self.double_tap_command.as_deref(),
        }
        .filter(|command| !command.is_empty())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtraConfig {
    pub icon: ExtraIcon,
    /// Run with `sh -c` on tap. Empty (meters may leave it out): tapping does nothing.
    pub command: String,
    /// Run with `sh -c` when it's held instead of tapped.
    pub hold_command: Option<String>,
    /// Run with `sh -c` on two quick taps. With it, one tap waits to see if another comes.
    pub double_tap_command: Option<String>,
    /// The row a tap shows, instead of running a command.
    pub opens: Option<String>,
    /// Run with `sh -c` to light the button: exit status 0 means on. None: never lit.
    pub status: Option<String>,
    /// Network interface a `net` or `vpn` button graphs (`vpn`: default `wg0`; `net`:
    /// default every interface of a device that is up).
    pub interface: Option<String>,
    /// Which end of the row it sits at (`side = "left"`/`"right"`): by default toggles at
    /// the left, after Esc, and meters and custom buttons at the right end.
    pub right: bool,
    /// Run with `sh -c` once after each login (such as unmuting the mic), not each time
    /// fnstrip starts.
    pub at_login: Option<String>,
    /// A custom button's face (`icon = "custom"`).
    pub custom: Option<CustomConfig>,
}

/// What a custom button shows: values from its source, in its layout. Templates take
/// `{name}` for a value of the source (`{a.b}` inside JSON), and `{name|filter}`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CustomConfig {
    pub source: CustomSource,
    /// The left column (or the whole plate, with no rows): one line, or two split by `\n`.
    pub label: Option<String>,
    /// A picture: a PNG file, or an emoji (see `picture`). A template too.
    pub image: Option<String>,
    /// Up to two rows; each a bar (a value from 0 to 100) with text, or text alone.
    pub rows: Vec<CustomRow>,
    /// A bar at or above this percentage is amber, and at or above `alert` red.
    pub warn: Option<u8>,
    pub alert: Option<u8>,
    /// A file source older than this many seconds is shown greyed out (old numbers).
    pub stale: Option<u64>,
    /// Seconds between runs of a command source; None: every look (each second).
    pub every: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CustomSource {
    /// Nothing to read: the button's text is fixed.
    None,
    /// A file, read while the row shows (`~` and `$VARIABLES` expanded).
    File(String),
    /// A command's output, run with `sh -c` while the row shows (each second).
    Command(String),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CustomRow {
    pub bar: Option<String>,
    pub text: Option<String>,
}

/// Keys of a custom button.
const CUSTOM_KEYS: [&str; 12] = [
    "source",
    "source_command",
    "label",
    "image",
    "bar1",
    "text1",
    "bar2",
    "text2",
    "warn",
    "alert",
    "stale",
    "every",
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ConfigError {}

impl Default for Config {
    fn default() -> Self {
        Self {
            function_row_first: false,
            level_buttons: LevelButtons::default(),
            fn_hold_stays: true,
            double_tap: MAIN_ROW.to_owned(),
            startup_animation: true,
            extras: Vec::new(),
            rows: Vec::new(),
            theme: Theme::DEFAULT,
            fahrenheit: false,
            locked_status: LockedStatus::Auto,
            locked_clock: DEFAULT_CLOCK.to_owned(),
            touch_activity: TouchActivity::Auto,
            bar_brightness: 100,
            dim_after: Some(Duration::from_secs(60)),
            dim_brightness: 40,
            dark_with_screen: true,
            screensaver: None,
            screensaver_colors: SaverColours::Own,
            screensaver_effects: Vec::new(),
            screensaver_status: None,
            menu_file: None,
            row: RowSettings::default(),
        }
    }
}

impl Config {
    /// The user's config (each mistake in it logged and skipped), or the built-in default
    /// if there is none or it can't be read.
    #[must_use]
    pub fn load() -> Self {
        let (config, problems) = Self::read();
        for problem in problems {
            eprintln!("fnstrip: {problem}; skipped");
        }
        config
    }

    /// The user's config as the renderer uses it, with its rows, and every problem in its
    /// files. Without a `config.toml`, or if it can't be read, the built-in default.
    #[must_use]
    pub fn read() -> (Self, Vec<FileProblem>) {
        config_path().map_or_else(
            || (Self::default_config(), Vec::new()),
            |path| Self::read_from(&path),
        )
    }

    pub(crate) fn read_from(path: &Path) -> (Self, Vec<FileProblem>) {
        let mut problems = Vec::new();
        let mut problem = |path: &Path, message: String| {
            problems.push(FileProblem {
                path: path.to_owned(),
                message,
            });
        };
        let mut config = match read_text(path) {
            Ok(text) => {
                let (config, mistakes) = Self::parse(&text);
                for mistake in mistakes {
                    problem(path, mistake.to_string());
                }
                config
            }
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    problem(path, format!("{error}; using the built-in default"));
                }
                Self::default_config()
            }
        };
        if config.row != RowSettings::default() {
            problem(
                path,
                "`title` and `menu` are for files in rows/, not config.toml".to_owned(),
            );
            config.row = RowSettings::default();
        }
        let directory = rows_directory(path);
        config.read_rows(&directory, None, &mut problems);
        let parents: Vec<String> = std::iter::once(MAIN_ROW)
            .chain(config.rows.iter().map(|row| row.name.as_str()))
            .map(str::to_owned)
            .collect();
        for parent in &parents {
            config.read_rows(&directory.join(parent), Some(parent), &mut problems);
        }
        for folder in subfolders(&directory) {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            if !parents.iter().any(|parent| *parent == name) && !row_files(&folder).is_empty() {
                let row = row_name(&folder);
                problems.push(FileProblem {
                    message: format!(
                        "its rows aren't used: a folder goes with the row of the same name, \
                         without a number (`{row}/` with `{row}.toml`)"
                    ),
                    path: folder,
                });
            }
        }
        if config.double_tap == EXTRAS_ROW
            && !config.siblings(None).any(|row| row.name == EXTRAS_ROW)
        {
            MAIN_ROW.clone_into(&mut config.double_tap);
        }
        let known = config.double_tap == MAIN_ROW
            || config
                .siblings(None)
                .any(|row| row.name == config.double_tap);
        if !known {
            let rows: Vec<&str> = std::iter::once(MAIN_ROW)
                .chain(config.siblings(None).map(|row| row.name.as_str()))
                .collect();
            problems.push(FileProblem {
                path: path.to_owned(),
                message: format!(
                    "double_tap = \"{}\": no such row (there are: {}), so it shows the buttons in \
                     config.toml",
                    config.double_tap,
                    names_shown(&rows)
                ),
            });
        }
        problems.extend(config.unknown_rows(path));
        (config, problems)
    }

    /// Adds the rows in `directory`: those of `rows/`, or the subrows of the row `parent`.
    fn read_rows(
        &mut self,
        directory: &Path,
        parent: Option<&str>,
        problems: &mut Vec<FileProblem>,
    ) {
        let mut problem = |path: &Path, message: String| {
            problems.push(FileProblem {
                path: path.to_owned(),
                message,
            });
        };
        for file in row_files(directory) {
            let name = match parent {
                Some(parent) => format!("{parent}/{}", row_name(&file)),
                None => row_name(&file),
            };
            if let Some(reason) = self.refuses_row(&name) {
                problem(&file, format!("{reason}; left out"));
                continue;
            }
            let text = match read_text(&file) {
                Ok(text) => text,
                Err(error) => {
                    problem(&file, format!("{error}; left out"));
                    continue;
                }
            };
            let (row, mistakes) = Self::parse(&text);
            for mistake in mistakes {
                problem(&file, mistake.to_string());
            }
            if (Self {
                extras: Vec::new(),
                row: RowSettings::default(),
                ..row.clone()
            }) != Self::default()
            {
                problem(
                    &file,
                    "a row holds only buttons: settings and colours go in config.toml".to_owned(),
                );
            }
            let mut extras = row.extras;
            if row.row.menu {
                if parent.is_some() {
                    problem(
                        &file,
                        "the menu is for the rows in rows/ itself; left out".to_owned(),
                    );
                    continue;
                }
                if let Some(menu) = &self.menu_file {
                    problem(
                        &file,
                        format!("{} is the menu already; left out", menu.file.display()),
                    );
                    continue;
                }
                if !extras.is_empty() {
                    problem(
                        &file,
                        "fnstrip fills in a menu's buttons; its own are left out".to_owned(),
                    );
                    extras.clear();
                }
            } else if extras.is_empty() {
                problem(&file, "no buttons in it; the row is left out".to_owned());
                continue;
            } else if self.siblings(parent).count() == MAX_ROWS {
                problem(
                    &file,
                    format!(
                        "at most {MAX_ROWS} rows in a folder; left out (group some as subrows, \
                         in a folder with their row's name)"
                    ),
                );
                continue;
            }
            let menu = row.row.menu;
            let row = RowConfig {
                file,
                name,
                settings: row.row,
                extras,
            };
            if menu {
                self.menu_file = Some(row);
            } else {
                self.rows.push(row);
            }
        }
    }

    /// The rows in `rows/` itself, or the subrows of `parent`.
    fn siblings<'a>(&'a self, parent: Option<&'a str>) -> impl Iterator<Item = &'a RowConfig> {
        self.rows.iter().filter(move |row| row.parent() == parent)
    }

    /// Why a further row called `name` can't be added, if it can't.
    fn refuses_row(&self, name: &str) -> Option<String> {
        if name == MAIN_ROW {
            return Some(format!(
                "a row can't be called `{MAIN_ROW}` (that's config.toml's)"
            ));
        }
        let first = self.rows.iter().find(|row| row.name == name)?;
        Some(format!(
            "there's already a row called `{name}` ({})",
            first.file.display()
        ))
    }

    /// The buttons that open a row there isn't, for the config at `path`.
    fn unknown_rows(&self, path: &Path) -> Vec<FileProblem> {
        let known: Vec<&str> = self.all_rows().map(|(name, _)| name).collect();
        let files = std::iter::once(path).chain(self.rows.iter().map(|row| row.file.as_path()));
        files
            .zip(self.all_rows())
            .flat_map(|(file, (_, extras))| {
                let targets = extras.iter().filter_map(|extra| extra.opens.as_deref());
                targets.map(move |target| (file, target))
            })
            .filter(|(_, target)| {
                let built_in = [
                    SAVER_ROW,
                    MENU_ROW,
                    EXTRAS_ROW,
                    CONTROLS_ROW,
                    FUNCTION_ROW,
                    self.menu_name(),
                ];
                !known.contains(target) && !built_in.contains(target)
            })
            .map(|(file, target)| FileProblem {
                path: file.to_owned(),
                message: format!(
                    "opens = \"{target}\": no such row (there are: {}), so that button does \
                     nothing",
                    names_shown(&known)
                ),
            })
            .collect()
    }

    /// Every row of buttons in the order Fn shows them, by name: `main`, then those of
    /// `rows/`, and then the subrows, which only buttons open.
    pub fn all_rows(&self) -> impl Iterator<Item = (&str, &[ExtraConfig])> {
        std::iter::once((MAIN_ROW, self.extras.as_slice())).chain(
            self.rows
                .iter()
                .map(|row| (row.name.as_str(), row.extras.as_slice())),
        )
    }

    /// The menu's buttons: one for each row that a double-tap doesn't show, in order. The
    /// extras row has the place of the one that it does.
    #[must_use]
    pub fn menu_buttons(&self) -> Vec<ExtraConfig> {
        self.siblings(None)
            .map(|row| {
                if row.name == self.double_tap && !self.extras.is_empty() {
                    menu_button(MAIN_ROW, MAIN_TITLE)
                } else {
                    menu_button(&row.name, &row.title())
                }
            })
            .collect()
    }

    /// The menu's name, for a button that opens it.
    #[must_use]
    pub fn menu_name(&self) -> &str {
        self.menu_file.as_ref().map_or(MENU_ROW, |row| &row.name)
    }

    /// Where the row that a double-tap shows is among [`Config::all_rows`].
    #[must_use]
    pub fn double_tap_index(&self) -> usize {
        self.siblings(None)
            .find(|row| row.name == self.double_tap)
            .and_then(|row| self.row_index(&row.name))
            .unwrap_or(0)
    }

    /// Where the row called `name` is among [`Config::all_rows`].
    #[must_use]
    pub fn row_index(&self, name: &str) -> Option<usize> {
        self.all_rows().position(|(known, _)| known == name)
    }

    /// The user's config as `load` reads it, without logging its mistakes (the About page
    /// reads it while the renderer runs).
    #[must_use]
    pub fn load_quietly() -> Self {
        Self::read().0
    }

    /// # Panics
    ///
    /// Only if the embedded default has a mistake, which a unit test rules out.
    #[must_use]
    pub fn default_config() -> Self {
        let (config, problems) = Self::parse(DEFAULT_CONFIG);
        assert!(problems.is_empty(), "built-in default config: {problems:?}");
        config
    }

    /// The config in `text`, and its problems, each with its line number. Lenient, so a
    /// config written for a newer fnstrip, or with a typo, still mostly works: an unknown
    /// setting or section is skipped, a bad value leaves that setting at its default, and
    /// a broken `[[button]]` entry leaves out that one button.
    #[must_use]
    pub fn parse(text: &str) -> (Self, Vec<ConfigError>) {
        let mut config = Self::default();
        let mut problems = Vec::new();
        let mut section = Section::Top;
        // `[colors]` entries apply over the named theme once the whole file is read.
        let mut colors: Vec<(usize, String, Value)> = Vec::new();
        let mut theme_name: Option<String> = None;
        for (index, raw) in text.lines().enumerate() {
            let line = index + 1;
            let mut problem = |message: String| problems.push(ConfigError { line, message });
            let content = strip_comment(raw).trim();
            if content.is_empty() {
                continue;
            }
            if content.starts_with('[') {
                if let Section::Extra(start, extra) = std::mem::replace(&mut section, Section::Top)
                    && let Err(error) = config.push_extra(start, *extra)
                {
                    problems.push(error);
                }
                section = match content {
                    "[colors]" => Section::Colors,
                    "[[extras]]" | "[[button]]" => Section::Extra(line, Box::default()),
                    _ => {
                        problems.push(ConfigError {
                            line,
                            message: format!(
                                "unknown section `{content}`, {MAYBE_NEWER} (known: [colors], [[button]])"
                            ),
                        });
                        Section::Unknown
                    }
                };
                continue;
            }
            let Some((key, value)) = content.split_once('=') else {
                problem("expected key = \"value\"".to_owned());
                continue;
            };
            let key = key.trim();
            let value = match parse_value(value.trim()) {
                Ok(value) => value,
                Err(message) => {
                    problem(message);
                    continue;
                }
            };
            match &mut section {
                Section::Top => {
                    if let Err(message) = config.set_top_level(key, value, &mut theme_name) {
                        problem(message);
                    }
                }
                Section::Colors => colors.push((line, key.to_owned(), value)),
                Section::Extra(_, extra) => {
                    if let Err(message) = extra.set(key, value) {
                        problem(message);
                    }
                }
                Section::Unknown => {}
            }
        }
        if let Section::Extra(start, extra) = section
            && let Err(error) = config.push_extra(start, *extra)
        {
            problems.push(error);
        }
        if let Some(name) = theme_name {
            config.theme = Theme::named(&name).unwrap_or_default();
        }
        for (line, key, value) in colors {
            let result = value
                .text(&key)
                .and_then(|text| config.theme.set(&key, &text));
            if let Err(message) = result {
                problems.push(ConfigError { line, message });
            }
        }
        (config, problems)
    }

    /// A setting above the first button (the theme is applied after the whole file,
    /// under any `[colors]`).
    fn set_top_level(
        &mut self,
        key: &str,
        value: Value,
        theme_name: &mut Option<String>,
    ) -> Result<(), String> {
        match key {
            "default_row" => {
                self.function_row_first = match value.text(key)?.as_str() {
                    "controls" => false,
                    "function" => true,
                    _ => return Err("default_row must be \"controls\" or \"function\"".into()),
                };
            }
            "display_brightness" => self.level_buttons.brightness = value.buttons(key)?,
            "keyboard_brightness" => self.level_buttons.keyboard = value.buttons(key)?,
            "volume" => self.level_buttons.volume = value.buttons(key)?,
            "double_tap" => self.double_tap = value.text(key)?,
            "fn_hold" => self.fn_hold_stays = value.stays(key)?,
            "startup_animation" => self.startup_animation = value.on_off(key)?,
            "screensaver" => {
                self.screensaver = match value.switch() {
                    Some(false) => None,
                    // On, but which one?
                    Some(true) => return Err(SAVERS.into()),
                    None => Some(saver_art(&value.text(key)?).ok_or(SAVERS)?),
                };
            }
            "screensaver_colors" => self.screensaver_colors = saver_colours(&value.text(key)?)?,
            "screensaver_effects" => {
                self.screensaver_effects = effect_names(&value.text(key)?)?;
            }
            "screensaver_status" => {
                self.screensaver_status = match value.how(key).map_err(|_| SAVER_STATUS)? {
                    How::Auto => None,
                    How::Off => return Err(SAVER_STATUS.into()),
                    How::Command(command) => Some(command),
                };
            }
            "dark_with_screen" => self.dark_with_screen = value.on_off(key)?,
            "locked_status" => {
                self.locked_status = match value.how(key)? {
                    How::Auto => LockedStatus::Auto,
                    How::Off => LockedStatus::Off,
                    How::Command(command) => LockedStatus::Command(command),
                };
            }
            "bar_brightness" => self.bar_brightness = value.percent(key)?,
            "dim_brightness" => self.dim_brightness = value.percent(key)?,
            "dim_after" => self.dim_after = value.wait(key)?,
            "touch_activity" => {
                self.touch_activity = match value.how(key)? {
                    How::Auto => TouchActivity::Auto,
                    How::Off => TouchActivity::Off,
                    How::Command(command) => TouchActivity::Command(command),
                };
            }
            "locked_clock" => {
                self.locked_clock = match value.switch() {
                    Some(true) => DEFAULT_CLOCK.to_owned(),
                    Some(false) => String::new(),
                    None => value.text(key)?.trim().to_owned(),
                };
            }
            "title" => self.row.title = Some(value.text(key)?),
            "menu" => self.row.menu = value.on_off(key)?,
            // Until 0.3: Fn gestures for the test screen and themes, which are on the
            // About page now. Still read, so older configs keep working; it does nothing.
            "debug_gestures" => {
                value.on_off(key)?;
            }
            "temperature_unit" => {
                self.fahrenheit = match value.text(key)?.to_ascii_lowercase().as_str() {
                    "c" | "celsius" => false,
                    "f" | "fahrenheit" => true,
                    _ => return Err("temperature_unit must be \"c\" or \"f\"".into()),
                };
            }
            "theme" => {
                let name = value.text(key)?;
                if Theme::named(&name).is_none() {
                    return Err(format!(
                        "unknown theme `{name}` (known: {})",
                        Theme::NAMES.join(", ")
                    ));
                }
                *theme_name = Some(name);
            }
            _ => return Err(format!("unknown setting `{key}`, {MAYBE_NEWER}")),
        }
        Ok(())
    }

    fn push_extra(&mut self, line: usize, mut extra: PartialExtra) -> Result<(), ConfigError> {
        let error = |message: String| ConfigError { line, message };
        if self.extras.len() == MAX_EXTRAS {
            return Err(error(format!(
                "at most {MAX_EXTRAS} buttons fit the bar; this one is left out"
            )));
        }
        let icon_name = extra
            .icon
            .take()
            .ok_or_else(|| error("this button has no icon; left out".to_owned()))?;
        let icon = ExtraIcon::from_name(&icon_name).ok_or_else(|| {
            error(format!(
                "unknown icon `{icon_name}`, {MAYBE_NEWER} (known: {}); this button is left out",
                ExtraIcon::NAMES.join(", ")
            ))
        })?;
        let custom = if icon == ExtraIcon::Custom {
            Some(custom_config(&mut extra).map_err(error)?)
        } else if let Some((key, _)) = extra.custom.first() {
            return Err(error(format!(
                "`{key}` is for custom buttons (icon = \"custom\"), not `{icon_name}`; \
                 this button is left out"
            )));
        } else {
            None
        };
        let right = match extra.side.as_deref() {
            None => icon.is_meter() || icon == ExtraIcon::Custom,
            Some("left") => false,
            Some("right") => true,
            Some(other) => {
                return Err(error(format!(
                    "side must be \"left\" or \"right\", not `{other}`; this button is left out"
                )));
            }
        };
        let command = match extra.command {
            Some(_) if extra.opens.is_some() => {
                return Err(error(
                    "a button takes `command` or `opens`, not both; this one is left out"
                        .to_owned(),
                ));
            }
            Some(command) => command,
            None if icon.is_meter()
                || icon == ExtraIcon::Custom
                || extra.opens.is_some()
                || extra.hold_command.is_some()
                || extra.double_tap_command.is_some() =>
            {
                String::new()
            }
            None => {
                return Err(error(format!(
                    "the `{icon_name}` button has no command; left out"
                )));
            }
        };
        self.extras.push(ExtraConfig {
            icon,
            command,
            hold_command: extra.hold_command,
            double_tap_command: extra.double_tap_command,
            opens: extra.opens,
            status: extra.status,
            interface: extra.interface,
            right,
            at_login: extra.at_login,
            custom,
        });
        Ok(())
    }
}

/// Bit `i` set: button `i` sits at the right end of the row.
#[must_use]
pub fn sides(buttons: &[ExtraConfig]) -> u16 {
    (0..)
        .zip(buttons)
        .filter(|(_, button)| button.right)
        .fold(0, |bits, (index, _)| bits | (1 << index))
}

/// A custom button's settings, checked.
fn custom_config(extra: &mut PartialExtra) -> Result<CustomConfig, String> {
    let mut take = |key: &str| {
        extra
            .custom
            .iter()
            .position(|(name, _)| name == key)
            .map(|position| extra.custom.remove(position).1)
    };
    let source = match (take("source"), take("source_command")) {
        (Some(path), None) => CustomSource::File(path),
        (None, Some(command)) => CustomSource::Command(command),
        (Some(_), Some(_)) => {
            return Err(
                "a custom button takes `source` (a file) or `source_command`, not both; \
                 left out"
                    .to_owned(),
            );
        }
        (None, None) => CustomSource::None,
    };
    let label = take("label");
    let image = take("image");
    let mut rows = Vec::new();
    for (bar, text) in [("bar1", "text1"), ("bar2", "text2")] {
        let row = CustomRow {
            bar: take(bar),
            text: take(text),
        };
        if row.bar.is_some() || row.text.is_some() {
            rows.push(row);
        }
    }
    if label.is_none() && image.is_none() && rows.is_empty() {
        return Err(
            "the custom button shows nothing: give it a `label`, `image`, `bar1` or `text1`; left out"
                .to_owned(),
        );
    }
    let templates = label
        .iter()
        .chain(&image)
        .chain(rows.iter().flat_map(|row| row.bar.iter().chain(&row.text)));
    if source == CustomSource::None && templates.clone().any(|text| text.contains('{')) {
        return Err(
            "the custom button has no `source` (a file) or `source_command` for its \
             {values}; left out"
                .to_owned(),
        );
    }
    if let Some(filter) = templates.flat_map(|text| unknown_filters(text)).next() {
        return Err(format!(
            "unknown filter `|{filter}` (known: {}); this button is left out",
            FILTERS.join(", ")
        ));
    }
    let percent = |key: &str, value: Option<String>| -> Result<Option<u8>, String> {
        value
            .map(|value| {
                value
                    .trim()
                    .trim_end_matches('%')
                    .parse::<u8>()
                    .ok()
                    .filter(|percent| *percent <= 100)
                    .ok_or_else(|| {
                        format!(
                            "`{key}` must be a percentage from 0 to 100, not `{value}`; left out"
                        )
                    })
            })
            .transpose()
    };
    let warn = percent("warn", take("warn"))?;
    let alert = percent("alert", take("alert"))?;
    let duration = |key: &str, value: Option<String>| -> Result<Option<u64>, String> {
        value
            .map(|value| {
                parse_duration(&value).ok_or_else(|| {
                    format!(
                        "`{key}` must be a time like \"90s\", \"15m\" or \"2h\", not `{value}`; \
                         left out"
                    )
                })
            })
            .transpose()
    };
    let stale = duration("stale", take("stale"))?;
    let every = duration("every", take("every"))?;
    Ok(CustomConfig {
        source,
        label,
        image,
        rows,
        warn,
        alert,
        stale,
        every,
    })
}

/// What a template's `{name|filter}` can be (see `custom`).
const FILTERS: [&str; 4] = ["round", "left", "percent", "invert"];

/// The filters in `template` that aren't one of [`FILTERS`].
fn unknown_filters(template: &str) -> Vec<&str> {
    template
        .split('{')
        .skip(1)
        .filter_map(|part| part.split_once('}')?.0.split_once('|'))
        .flat_map(|(_, filters)| filters.split('|').map(str::trim))
        .filter(|filter| !filter.is_empty() && !FILTERS.contains(filter))
        .collect()
}

/// "90", "90s", "15m", "2h" or "1d", in seconds.
fn parse_duration(text: &str) -> Option<u64> {
    let text = text.trim();
    let (number, unit) = match text.char_indices().find(|(_, char)| !char.is_ascii_digit()) {
        Some((at, _)) => text.split_at(at),
        None => (text, "s"),
    };
    let scale = match unit.trim() {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return None,
    };
    number.parse::<u64>().ok()?.checked_mul(scale)
}

/// Where in the file a `key = value` line belongs.
enum Section {
    Top,
    Colors,
    /// A `[[button]]` entry, from this line.
    Extra(usize, Box<PartialExtra>),
    /// A section this fnstrip doesn't know (reported once, its entries skipped).
    Unknown,
}

/// A value: a quoted string, a bare word for on or off, or a whole number for a custom
/// button's thresholds.
#[derive(Debug)]
enum Value {
    Text(String),
    Bool(bool),
    Number(String),
}

impl Value {
    fn text(self, key: &str) -> Result<String, String> {
        match self {
            Self::Text(text) => Ok(text),
            Self::Bool(_) | Self::Number(_) => Err(format!("`{key}` takes a quoted string")),
        }
    }

    /// Text, or a bare number as text (`warn = 75`).
    fn text_or_number(self, key: &str) -> Result<String, String> {
        match self {
            Self::Number(number) => Ok(number),
            other => other.text(key),
        }
    }

    /// On or off, in any of the usual words (see [`switch_word`]), quoted or not. None if it
    /// says something else.
    fn switch(&self) -> Option<bool> {
        match self {
            Self::Bool(on) => Some(*on),
            Self::Text(text) | Self::Number(text) => switch_word(text),
        }
    }

    /// A setting that's only on or off.
    fn on_off(self, key: &str) -> Result<bool, String> {
        self.switch()
            .ok_or_else(|| format!("{key} must be \"on\" or \"off\""))
    }

    /// From 1 to 100, with or without a percent sign.
    fn percent(self, key: &str) -> Result<u8, String> {
        self.text_or_number(key)
            .ok()
            .and_then(|text| text.trim().trim_end_matches('%').trim_end().parse().ok())
            .filter(|percent| (1..=100).contains(percent))
            .ok_or_else(|| format!("{key} must be a percentage from 1 to 100"))
    }

    /// A time, or off.
    fn wait(self, key: &str) -> Result<Option<Duration>, String> {
        if self.switch() == Some(false) {
            return Ok(None);
        }
        self.text_or_number(key)
            .ok()
            .and_then(|text| parse_duration(&text))
            .filter(|seconds| (1..=86_400).contains(seconds))
            .map(|seconds| Some(Duration::from_secs(seconds)))
            .ok_or_else(|| {
                format!(
                    "{key} must be \"off\", or a time such as \"30s\" or \"2m\" (at most a day)"
                )
            })
    }

    /// `fn_hold`: on is "stay", off is "back".
    fn stays(self, key: &str) -> Result<bool, String> {
        match (self.switch(), &self) {
            (Some(on), _) => Ok(on),
            (None, Self::Text(text)) if text == "stay" => Ok(true),
            (None, Self::Text(text)) if text == "back" => Ok(false),
            _ => Err(format!("{key} must be \"stay\" or \"back\"")),
        }
    }

    /// A level on the controls row: "slider", or "buttons".
    fn buttons(self, key: &str) -> Result<bool, String> {
        match self {
            Self::Text(text) if matches!(text.as_str(), "buttons" | "button") => Ok(true),
            Self::Text(text) if matches!(text.as_str(), "slider" | "sliders") => Ok(false),
            _ => Err(format!("{key} must be \"slider\" or \"buttons\"")),
        }
    }

    /// How fnstrip finds something out, or does it: on is "auto".
    fn how(self, key: &str) -> Result<How, String> {
        let error = || format!("{key} must be \"auto\", \"off\" or a command");
        match self.switch() {
            Some(true) => return Ok(How::Auto),
            Some(false) => return Ok(How::Off),
            None => {}
        }
        match self.text(key).map_err(|_| error())?.trim() {
            "" => Err(error()),
            "auto" => Ok(How::Auto),
            command => Ok(How::Command(command.to_owned())),
        }
    }
}

/// See [`Value::how`].
enum How {
    Auto,
    Off,
    Command(String),
}

/// The usual words for on and off, in upper or lower case.
fn switch_word(word: &str) -> Option<bool> {
    match word.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Some(true),
        "off" | "false" | "no" | "0" => Some(false),
        _ => None,
    }
}

fn parse_value(value: &str) -> Result<Value, String> {
    match value {
        _ if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) => {
            Ok(Value::Number(value.to_owned()))
        }
        _ => match switch_word(value) {
            Some(on) => Ok(Value::Bool(on)),
            None => parse_string(value).map(Value::Text),
        },
    }
}

#[derive(Default)]
struct PartialExtra {
    icon: Option<String>,
    command: Option<String>,
    hold_command: Option<String>,
    double_tap_command: Option<String>,
    opens: Option<String>,
    status: Option<String>,
    interface: Option<String>,
    side: Option<String>,
    at_login: Option<String>,
    /// A custom button's keys, checked once the icon is known.
    custom: Vec<(String, String)>,
}

impl PartialExtra {
    fn set(&mut self, key: &str, value: Value) -> Result<(), String> {
        let slot = match key {
            "icon" => &mut self.icon,
            "command" => &mut self.command,
            "hold_command" => &mut self.hold_command,
            "double_tap_command" => &mut self.double_tap_command,
            "opens" => &mut self.opens,
            "status" => &mut self.status,
            "interface" => &mut self.interface,
            "side" => &mut self.side,
            "at_login" => &mut self.at_login,
            key if CUSTOM_KEYS.contains(&key) => {
                if self.custom.iter().any(|(name, _)| name == key) {
                    return Err(format!("`{key}` given twice; the first one is used"));
                }
                let text = if matches!(key, "warn" | "alert" | "stale" | "every") {
                    value.text_or_number(key)?
                } else {
                    value.text(key)?
                };
                self.custom.push((key.to_owned(), text));
                return Ok(());
            }
            key if SETTINGS.iter().any(|(name, _)| *name == key)
                || matches!(key, "debug_gestures" | "title" | "menu") =>
            {
                return Err(format!(
                    "`{key}` belongs above the first button, not inside one"
                ));
            }
            _ => {
                return Err(format!(
                    "unknown key `{key}` for a button, {MAYBE_NEWER} (known: icon, command, hold_command, \
                     double_tap_command, opens, status, interface, side, at_login; for custom buttons: {})",
                    CUSTOM_KEYS.join(", ")
                ));
            }
        };
        if slot.is_some() {
            return Err(format!("`{key}` given twice; the first one is used"));
        }
        *slot = Some(value.text(key)?);
        Ok(())
    }
}

/// `$XDG_CONFIG_HOME/fnstrip/config.toml`, else `~/.config/fnstrip/config.toml`.
#[must_use]
pub fn config_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("fnstrip/config.toml"))
}

/// Where the config at `path` has its rows: `rows/` beside it.
#[must_use]
pub fn rows_directory(path: &Path) -> PathBuf {
    path.with_file_name("rows")
}

/// The row files in `directory`, in name order (the order Fn shows them).
#[must_use]
pub fn row_files(directory: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "toml")
                && !path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with('.'))
                && path.is_file()
        })
        .collect();
    files.sort();
    files
}

/// The folders in `directory`, in name order.
fn subfolders(directory: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    folders
}

/// Every file that could be a row or a subrow, for the config at `path`.
#[must_use]
pub fn all_row_files(path: &Path) -> Vec<PathBuf> {
    let directory = rows_directory(path);
    let mut files = row_files(&directory);
    files.extend(
        subfolders(&directory)
            .iter()
            .flat_map(|folder| row_files(folder)),
    );
    files
}

/// What `opens` calls the row in the file at `path`: see [`RowConfig::name`].
fn row_name(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let after = stem.trim_start_matches(|char: char| char.is_ascii_digit());
    match after.strip_prefix(['-', '_', ' ']) {
        Some(name) if after.len() < stem.len() && !name.is_empty() => name.to_owned(),
        _ => stem.into_owned(),
    }
}

/// Drops a `#` comment that isn't inside a string.
fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (index, character) in line.char_indices() {
        match (quote, character) {
            (Some('"'), '\\') if !escaped => {
                escaped = true;
                continue;
            }
            (Some(open), close) if close == open && !escaped => quote = None,
            (None, '"' | '\'') => quote = Some(character),
            (None, '#') => return &line[..index],
            _ => {}
        }
        escaped = false;
    }
    line
}

fn parse_string(value: &str) -> Result<String, String> {
    let mut characters = value.chars();
    let quote = characters.next();
    if !matches!(quote, Some('"' | '\'')) {
        return Err("values must be quoted strings (or on/off, true/false)".to_owned());
    }
    let mut output = String::new();
    while let Some(character) = characters.next() {
        if Some(character) == quote {
            return if characters.as_str().trim().is_empty() {
                Ok(output)
            } else {
                Err("unexpected text after the closing quote".to_owned())
            };
        }
        if character == '\\' && quote == Some('"') {
            output.push(match characters.next() {
                Some('"') => '"',
                Some('\\') => '\\',
                Some('n') => '\n',
                Some('t') => '\t',
                _ => return Err("unsupported escape (use \\\" \\\\ \\n \\t)".to_owned()),
            });
        } else {
            output.push(character);
        }
    }
    Err("unterminated string".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The config, and fails the test on any problem.
    fn clean(text: &str) -> Config {
        let (config, problems) = Config::parse(text);
        assert!(problems.is_empty(), "{text}: {problems:?}");
        config
    }

    /// The first problem's line and message.
    fn problem(text: &str) -> (usize, String) {
        let (_, problems) = Config::parse(text);
        let first = problems
            .first()
            .unwrap_or_else(|| panic!("no problem in {text}"));
        (first.line, first.message.clone())
    }

    #[test]
    fn a_button_is_extras_or_button_and_the_two_mix() {
        let buttons =
            "[[extras]]\nicon = \"cpu\"\n[[extras]]\nicon = \"mem\"\n[[extras]]\nicon = \"net\"\n";
        let first = buttons.replacen("[[extras]]", "[[button]]", 1);
        for text in [buttons.replace("extras", "button"), first] {
            assert_eq!(clean(&text), clean(buttons), "{text}");
        }
        for wrong in ["[button]", "[[buttons]]", "[extras]"] {
            assert_eq!(Config::parse(wrong).1.len(), 1, "{wrong}");
        }
    }

    #[test]
    fn only_names_of_buttons_and_comments_get_the_newer_name() {
        let old = "# first [[extras]]\r\n  [[extras]] # mine\r\nicon = \"cpu\"\ncommand = \"echo '[[extras]]'\"";
        let new = with_new_buttons(old);
        assert_eq!(
            new,
            "# first [[button]]\r\n  [[button]] # mine\r\nicon = \"cpu\"\ncommand = \"echo '[[extras]]'\""
        );
        assert!(has_old_buttons(old) && !has_old_buttons(&new));
        assert_eq!(Config::parse(old), Config::parse(&new));
        assert!(!has_old_buttons(DEFAULT_CONFIG));
    }

    #[test]
    fn what_isnt_known_may_be_for_a_newer_fnstrip() {
        for text in [
            "[[knob]]",
            "sparkle = \"on\"",
            "[[button]]\nicon = \"mic\"\ncommand = \"x\"\nglow = \"red\"",
            "[[button]]\nicon = \"kettle\"",
        ] {
            let told = Config::parse(text).1[0].to_string();
            assert!(told.contains(MAYBE_NEWER), "{told}");
        }
    }

    /// `main` and `extras` are the row in config.toml, unless a file has the newer name.
    #[test]
    fn the_bars_own_rows_have_names_that_a_file_can_take() {
        let directory = std::env::temp_dir().join(format!("fnstrip-names-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(directory.join("rows")).unwrap();
        let path = directory.join("config.toml");
        let button = "[[button]]\nicon = \"cpu\"\n";
        let opens = [
            "main",
            "extras",
            "controls",
            "function",
            "menu",
            "screensaver",
        ]
        .map(|name| format!("{button}opens = \"{name}\"\n"))
        .concat();
        let read = |double_tap: &str| {
            fs::write(&path, format!("double_tap = \"{double_tap}\"\n{opens}")).unwrap();
            let (config, problems) = Config::read_from(&path);
            assert!(problems.is_empty(), "{problems:?}");
            config
        };
        assert_eq!(read("extras"), read("main"));
        assert_eq!(read("extras").double_tap_index(), 0);
        fs::write(directory.join("rows/extras.toml"), button).unwrap();
        assert_eq!(read("extras").double_tap_index(), 1);
        assert_eq!(read("main").double_tap_index(), 0);
        fs::write(&path, "double_tap = \"nope\"\n").unwrap();
        let told = Config::read_from(&path).1[0].to_string();
        assert!(told.contains("there are: main, extras)"), "{told}");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_button_takes_a_command_for_each_kind_of_press() {
        let (config, problems) = Config::parse(
            "[[extras]]\nicon = \"mic\"\ncommand = \"a\"\nhold_command = \"b\"\ndouble_tap_command = \"c\"\n\
             [[extras]]\nicon = \"camera\"\nhold_command = \"d\"\n\
             [[extras]]\nicon = \"vpn\"\ncommand = \"e\"\nhold_command = \"\"\n",
        );
        assert!(problems.is_empty(), "{problems:?}");
        let commands = |index: usize| {
            [Press::Tap, Press::Hold, Press::DoubleTap]
                .map(|press| config.extras[index].command_for(press))
        };
        assert_eq!(commands(0), [Some("a"), Some("b"), Some("c")]);
        assert_eq!(commands(1), [None, Some("d"), None]);
        assert_eq!(commands(2), [Some("e"), None, None]);
    }

    #[test]
    fn built_in_default_parses() {
        let config = Config::default_config();
        assert_eq!(config.extras.len(), 6);
        assert!(!config.function_row_first);
    }

    /// The whole `[[button]]` examples in the default config's comments work as written.
    #[test]
    fn the_documented_examples_parse() {
        let mut examples = String::new();
        let mut inside = false;
        for line in DEFAULT_CONFIG.lines() {
            let example = line.strip_prefix("#   ").unwrap_or_default();
            inside = !example.is_empty() && (inside || example == "[[button]]");
            if inside {
                examples.push_str(example);
                examples.push('\n');
            }
        }
        let config = clean(&examples);
        let custom = config.extras.iter().filter(|extra| extra.custom.is_some());
        assert_eq!((config.extras.len(), custom.count()), (4, 2), "{examples}");
    }

    #[test]
    fn parses_entries_comments_and_both_string_kinds() {
        let config = clean(
            r##"
            # extras row
            [[extras]]
            icon = "mic"   # trailing comment
            command = 'echo "# not a comment"'
            status = "test \"$X\" = 1"

            [[extras]]
            icon = 'camera'
            command = "webcam toggle"
            "##,
        );
        assert_eq!(
            config.extras,
            [
                ExtraConfig {
                    icon: ExtraIcon::Mic,
                    command: r##"echo "# not a comment""##.to_owned(),
                    hold_command: None,
                    double_tap_command: None,
                    opens: None,
                    status: Some(r#"test "$X" = 1"#.to_owned()),
                    interface: None,
                    right: false,
                    at_login: None,
                    custom: None,
                },
                ExtraConfig {
                    icon: ExtraIcon::Camera,
                    command: "webcam toggle".to_owned(),
                    hold_command: None,
                    double_tap_command: None,
                    opens: None,
                    status: None,
                    interface: None,
                    right: false,
                    at_login: None,
                    custom: None,
                },
            ]
        );
    }

    #[test]
    fn meters_need_no_command_and_take_an_interface() {
        let config =
            clean("[[extras]]\nicon = \"cpu\"\n[[extras]]\nicon = \"net\"\ninterface = 'wlan0'");
        assert_eq!(config.extras[0].icon, ExtraIcon::Cpu);
        assert_eq!(config.extras[0].command, "");
        assert_eq!(config.extras[1].interface.as_deref(), Some("wlan0"));
    }

    #[test]
    fn a_custom_button_takes_its_source_and_layout() {
        let config = clean(
            r#"
            [[extras]]
            icon = "custom"
            source = "$XDG_RUNTIME_DIR/claude-status.json"
            label = "{model.display_name}"
            bar1 = "{rate_limits.five_hour.used_percentage}"
            text1 = "{rate_limits.five_hour.resets_at|left}"
            text2 = "plain"
            warn = 75
            alert = "95%"
            stale = "15m"
            command = "xdg-open https://claude.ai"
            "#,
        );
        let button = &config.extras[0];
        assert!(button.right, "custom buttons sit with the meters");
        assert_eq!(button.command, "xdg-open https://claude.ai");
        let custom = button.custom.as_ref().unwrap();
        assert_eq!(
            custom.source,
            CustomSource::File("$XDG_RUNTIME_DIR/claude-status.json".to_owned())
        );
        assert_eq!(custom.label.as_deref(), Some("{model.display_name}"));
        assert_eq!(custom.rows.len(), 2);
        assert_eq!(
            custom.rows[1],
            CustomRow {
                bar: None,
                text: Some("plain".to_owned())
            }
        );
        assert_eq!(
            (custom.warn, custom.alert, custom.stale),
            (Some(75), Some(95), Some(900))
        );
    }

    #[test]
    fn custom_buttons_and_sides_report_their_mistakes() {
        for (text, wanted) in [
            (
                "[[extras]]\nicon = \"custom\"\nlabel = \"{x}\"",
                "no `source`",
            ),
            (
                "[[extras]]\nicon = \"custom\"\nsource = \"f\"",
                "shows nothing",
            ),
            (
                "[[extras]]\nicon = \"custom\"\nsource = \"f\"\nsource_command = \"c\"\nlabel = \"x\"",
                "not both",
            ),
            (
                "[[extras]]\nicon = \"custom\"\nsource = \"f\"\nlabel = \"x\"\nwarn = \"120\"",
                "0 to 100",
            ),
            (
                "[[extras]]\nicon = \"custom\"\nsource = \"f\"\nlabel = \"x\"\nstale = \"soon\"",
                "like",
            ),
            (
                "[[extras]]\nicon = \"custom\"\nsource = \"f\"\nlabel = \"{a|rond}\"",
                "unknown filter `|rond`",
            ),
            (
                "[[extras]]\nicon = \"cpu\"\nlabel = \"x\"",
                "for custom buttons",
            ),
            ("[[extras]]\nicon = \"cpu\"\nside = \"middle\"", "left\" or"),
        ] {
            let (config, problems) = Config::parse(text);
            assert!(config.extras.is_empty(), "{text}");
            assert!(
                problems
                    .iter()
                    .any(|problem| problem.message.contains(wanted)),
                "{text}: {problems:?}"
            );
        }
    }

    #[test]
    fn a_button_can_be_only_text_or_open_a_row() {
        let config = clean(
            "[[extras]]\nicon = \"custom\"\nlabel = \"Radio\"\nopens = \"radio\"\n\
             [[extras]]\nicon = \"mic\"\nopens = \"meeting\"",
        );
        let text = config.extras[0].custom.as_ref().unwrap();
        assert_eq!(text.source, CustomSource::None);
        assert_eq!(config.extras[1].opens.as_deref(), Some("meeting"));
        assert!(
            problem("[[extras]]\nicon = \"cpu\"\ncommand = \"x\"\nopens = \"y\"")
                .1
                .contains("not both")
        );
    }

    #[test]
    fn rows_come_from_files_in_name_order() {
        let directory = env::temp_dir().join(format!("fnstrip-rows-{}", std::process::id()));
        let rows = directory.join("rows");
        fs::create_dir_all(&rows).unwrap();
        let button = "[[extras]]\nicon = \"cpu\"\n";
        let write = |name: &str, text: &str| fs::write(rows.join(name), text).unwrap();
        fs::write(
            directory.join("config.toml"),
            "[[extras]]\nicon = \"mem\"\nopens = \"radio\"\n[[extras]]\nicon = \"cpu\"\nopens = \"nope\"\n",
        )
        .unwrap();
        write("10-radio.toml", button);
        write("7-radio.toml.off", button);
        write("20-radio.toml", button);
        write("agents.toml", &format!("{button}{button}"));
        write("main.toml", button);
        write("empty.toml", "");
        write("settings.toml", &format!("theme = \"mono\"\n{button}"));
        write("notes.txt", "not a row");
        write(".hidden.toml", button);
        let (config, problems) = Config::read_from(&directory.join("config.toml"));
        let (absent, none) = Config::read_from(&directory.join("rows/no/config.toml"));
        fs::remove_dir_all(&directory).unwrap();
        let names: Vec<(&str, usize)> = config
            .all_rows()
            .map(|(name, extras)| (name, extras.len()))
            .collect();
        assert_eq!(
            names,
            [("main", 2), ("radio", 1), ("agents", 2), ("settings", 1)]
        );
        assert_eq!(config.row_index("radio"), Some(1));
        for (file, name) in [
            ("2-radio", "radio"),
            ("01_a-b", "a-b"),
            ("80s", "80s"),
            ("-x", "-x"),
            ("3-", "3-"),
        ] {
            assert_eq!(row_name(Path::new(&format!("{file}.toml"))), name);
        }
        assert_eq!(config.theme, Theme::DEFAULT, "a row can't change the theme");
        let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
        assert_eq!(problems.len(), 5, "{problems:?}");
        for wanted in [
            "empty.toml: no buttons",
            "main.toml: a row can't be called",
            "settings.toml: a row holds only",
            "config.toml: opens = \"nope\": no such row (there are: extras, radio, agents, settings)",
            "20-radio.toml: there's already a row called `radio`",
        ] {
            assert!(
                problems.iter().any(|problem| problem.contains(wanted)),
                "{wanted}: {problems:?}"
            );
        }
        assert_eq!((absent, none), (Config::default_config(), Vec::new()));
    }

    /// The rows in `examples/rows/` work as they are.
    #[test]
    fn the_example_rows_work_all_together() {
        // `examples/` is laid out like ~/.config/fnstrip, without a config.toml.
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
        let (config, problems) = Config::read_from(&examples.join("config.toml"));
        assert!(problems.is_empty(), "{problems:?}");
        let files = row_files(&examples.join("rows"));
        assert_eq!(
            config.rows.len(),
            all_row_files(&examples.join("config.toml")).len()
        );
        for (number, file) in (1..).zip(&files) {
            let file = file.file_name().unwrap().to_string_lossy();
            assert!(file.starts_with(&format!("{number:02}-")), "{file}");
        }
        assert!(config.menu_file.is_none(), "fnstrip has its own menu");
        let menu = config.menu_buttons();
        assert_eq!(menu.len(), files.len());
        assert!(menu.len() <= MAX_ROWS);
        for (button, row) in menu.iter().zip(&config.rows) {
            assert_eq!(button.opens.as_deref(), Some(row.name.as_str()));
        }
        // Every subrow can be reached.
        for row in config.rows.iter().filter(|row| row.parent().is_some()) {
            let opens = |extra: &ExtraConfig| extra.opens.as_deref() == Some(row.name.as_str());
            assert!(
                config.all_rows().any(|(name, extras)| {
                    Some(name) == row.parent() && extras.iter().any(opens)
                }),
                "nothing opens {}",
                row.name
            );
        }
    }

    #[test]
    fn the_lock_settings_take_words_or_a_command_and_a_clock() {
        let parse = |text: &str| {
            let (config, problems) = Config::parse(text);
            assert!(problems.is_empty(), "{problems:?}");
            (config.locked_status, config.locked_clock)
        };
        assert_eq!(parse(""), (LockedStatus::Auto, "%H:%M".to_owned()));
        assert_eq!(parse("locked_status = \"off\"").0, LockedStatus::Off);
        assert_eq!(parse("locked_status = false").0, LockedStatus::Off);
        assert_eq!(
            parse("locked_status = \"pidof swaylock\"").0,
            LockedStatus::Command("pidof swaylock".to_owned())
        );
        assert_eq!(parse("locked_clock = \"%-I:%M %p\"").1, "%-I:%M %p");
        assert_eq!(parse("locked_clock = \"off\"").1, "");
        let touch = |text: &str| Config::parse(text).0.touch_activity;
        assert_eq!(touch(""), TouchActivity::Auto);
        assert_eq!(touch("touch_activity = \"off\""), TouchActivity::Off);
        assert_eq!(touch("touch_activity = false"), TouchActivity::Off);
        assert_eq!(
            touch("touch_activity = \"xset s reset\""),
            TouchActivity::Command("xset s reset".to_owned())
        );
        let (config, problems) = Config::parse("locked_status = \"\"");
        assert_eq!(problems.len(), 1);
        assert_eq!(config.locked_status, LockedStatus::Auto);
    }

    /// Configs people have must keep working, and keep meaning the same. If this fails, change
    /// the code, not these files: something new belongs in a new setting.
    #[test]
    fn configs_of_past_releases_still_work() {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/configs");
        let icons = |config: &Config| -> Vec<ExtraIcon> {
            config.extras.iter().map(|extra| extra.icon).collect()
        };
        let mut seen = 0;
        for file in row_files(&directory) {
            // As that release's user has it: no rows/, no menu.
            let (config, problems) = Config::read_from(&file);
            assert!(problems.is_empty(), "{problems:?}");
            assert!(config.rows.is_empty() && config.menu_file.is_none());
            for extra in &config.extras {
                assert!(extra.opens.is_none() && extra.custom.is_none());
                assert_eq!(extra.right, extra.icon.is_meter());
            }
            seen += 1;
            if !file.ends_with("v0.5.0-everything.toml") {
                // The defaults changed nothing but comments since 0.1.0.
                assert_eq!(config, Config::default_config(), "{}", file.display());
                continue;
            }
            assert!(config.function_row_first && config.fahrenheit);
            assert!(!config.startup_animation);
            let mut theme = Theme::named("mono").unwrap();
            for name in Theme::COLOR_NAMES {
                theme.set(name, "#123456").unwrap();
            }
            assert_eq!(config.theme, theme);
            let names = [
                "camera", "mic", "vpn", "cpu", "mem", "disk", "net", "battery", "temp", "fan",
            ];
            assert_eq!(
                icons(&config),
                names.map(|name| ExtraIcon::from_name(name).unwrap())
            );
            for (extra, name) in config.extras.iter().zip(names) {
                assert_eq!(extra.command, format!("tap-{name}"));
                assert_eq!(extra.status, Some(format!("is-{name}")));
                let interface = matches!(name, "vpn" | "net").then(|| format!("if-{name}"));
                assert_eq!(extra.interface, interface);
            }
        }
        assert_eq!(seen, 10);
    }

    /// The same promise, for what 0.7.0 added.
    #[test]
    fn settings_of_0_7_0_still_work() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/configs/v0.7.0/config.toml");
        let (config, problems) = Config::read_from(&file);
        assert!(problems.is_empty(), "{problems:?}");
        let command = |text: &str| text.to_owned();
        assert_eq!(
            config.locked_status,
            LockedStatus::Command(command("is-locked"))
        );
        assert_eq!(config.locked_clock, "%-I:%M %p");
        assert!(!config.dark_with_screen);
        assert_eq!(
            config.touch_activity,
            TouchActivity::Command(command("tell-desktop"))
        );
        assert_eq!(config.screensaver, Some((SaverArt::Plasma, 200)));
        let colours = SaverColours::These(vec![[1, 2, 3], [255, 254, 253]]);
        assert_eq!(config.screensaver_colors, colours);
        assert_eq!(config.screensaver_effects, ["rain:3", "beams"]);
        assert_eq!(config.screensaver_status.as_deref(), Some("saver-runs"));
        assert_eq!(config.extras[0].opens.as_deref(), Some(SAVER_ROW));
    }

    /// The same promise, for what 0.8.0 added.
    #[test]
    fn settings_of_0_8_0_still_work() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/configs/v0.8.0/config.toml");
        let (config, problems) = Config::read_from(&file);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            (config.double_tap.as_str(), config.double_tap_index()),
            ("more", 1)
        );
        assert_eq!(config.extras[0].opens.as_deref(), Some(MENU_ROW));
        let menu = config.menu_buttons();
        assert_eq!(menu.len(), 1);
        assert_eq!(menu[0].opens.as_deref(), Some(MAIN_ROW));
    }

    #[test]
    fn each_slider_can_be_buttons() {
        let buttons = |text: &str| {
            let (config, problems) = Config::parse(text);
            assert!(problems.is_empty(), "{text}: {problems:?}");
            let LevelButtons {
                brightness,
                keyboard,
                volume,
            } = config.level_buttons;
            (brightness, keyboard, volume)
        };
        assert_eq!(buttons(""), (false, false, false));
        assert_eq!(buttons(DEFAULT_CONFIG), (false, false, false));
        assert_eq!(
            buttons("display_brightness = \"buttons\""),
            (true, false, false)
        );
        assert_eq!(
            buttons("keyboard_brightness = 'buttons'"),
            (false, true, false)
        );
        assert_eq!(
            buttons("volume = \"buttons\"\ndisplay_brightness = \"slider\""),
            (false, false, true)
        );
        let (config, problems) = Config::parse("volume = \"on\"\n[[extras]]\nvolume = \"slider\"");
        assert!(!config.level_buttons.volume);
        let told: Vec<String> = problems.iter().map(ToString::to_string).collect();
        let told = told.join("\n");
        assert!(told.contains("\"slider\" or \"buttons\""), "{told}");
        assert!(told.contains("above the first button"), "{told}");
    }

    /// The same promise, for what 0.8.1 added.
    #[test]
    fn settings_of_0_8_1_still_work() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/configs/v0.8.1/config.toml");
        let (config, problems) = Config::read_from(&file);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(!config.fn_hold_stays);
        assert!(!config.startup_animation);
        assert!(!config.dark_with_screen);
        assert_eq!(config.locked_status, LockedStatus::Auto);
        assert_eq!(config.touch_activity, TouchActivity::Off);
        assert_eq!(config.locked_clock, "%H:%M");
    }

    /// The same promise, for what 0.8.2 added.
    #[test]
    fn settings_of_0_8_2_still_work() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/configs/v0.8.2/config.toml");
        let (config, problems) = Config::read_from(&file);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(config.level_buttons.brightness);
        assert!(!config.level_buttons.keyboard);
        assert!(config.level_buttons.volume);
    }

    /// The same promise, for what 0.9.0 added.
    #[test]
    fn names_of_0_9_1_still_work() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/configs/v0.9.1/config.toml");
        let (config, problems) = Config::read_from(&file);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(config.double_tap_index(), 0);
        let opens: Vec<_> = config
            .extras
            .iter()
            .map(|extra| extra.opens.as_deref())
            .collect();
        assert_eq!(opens, ["extras", "controls", "function", "main"].map(Some));
    }

    #[test]
    fn settings_of_0_9_0_still_work() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/configs/v0.9.0/config.toml");
        let (config, problems) = Config::read_from(&file);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!((config.bar_brightness, config.dim_brightness), (70, 25));
        assert_eq!(config.dim_after, Some(Duration::from_secs(300)));
        let commands = [Press::Tap, Press::Hold, Press::DoubleTap]
            .map(|press| config.extras[0].command_for(press));
        let expected = ["tap-mic", "hold-mic", "double-tap-mic"];
        assert_eq!(commands, expected.map(Some));
        assert_eq!(
            config.extras[1].command_for(Press::Hold),
            Some("hold-camera")
        );
    }

    /// The same promise, for what 0.6.0 added: custom buttons, rows, subrows and the menu.
    #[test]
    fn rows_and_custom_buttons_of_0_6_0_still_work() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/configs/v0.6.0/config.toml");
        let (config, problems) = Config::read_from(&file);
        assert!(problems.is_empty(), "{problems:?}");
        let [cpu, mic, first, second] = &config.extras[..] else {
            panic!("{:?}", config.extras);
        };
        assert_eq!((cpu.opens.as_deref(), cpu.right), (Some("more"), false));
        assert_eq!(
            (mic.at_login.as_deref(), mic.right),
            (Some("login-mic"), true)
        );
        assert_eq!(first.status.as_deref(), Some("is-custom"));
        let row = |bar: Option<&str>, text: &str| CustomRow {
            bar: bar.map(str::to_owned),
            text: Some(text.to_owned()),
        };
        let expected = CustomConfig {
            source: CustomSource::File("~/values.json".to_owned()),
            label: Some("One\nTwo".to_owned()),
            image: Some("{icon}".to_owned()),
            rows: vec![
                row(Some("{a.b|percent|invert}"), "{list.0|left}"),
                row(Some("{c}"), "{d|round} left"),
            ],
            warn: Some(75),
            alert: Some(95),
            stale: Some(900),
            every: None,
        };
        assert_eq!(first.custom.as_ref(), Some(&expected));
        assert_eq!(second.command, "tap-custom");
        let second = second.custom.as_ref().unwrap();
        assert_eq!(second.source, CustomSource::Command("values".to_owned()));
        assert_eq!(
            (second.every, &second.rows[..]),
            (Some(30), &[row(None, "{name}")][..])
        );
        let names: Vec<&str> = config.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["more", "more/sub"]);
        assert_eq!(config.rows[0].title(), "More of it");
        let opens = |row: usize, button: usize| config.rows[row].extras[button].opens.as_deref();
        assert_eq!(
            config.menu_name(),
            "menu",
            "its file, which does nothing more"
        );
        assert_eq!(config.menu_buttons()[0].opens.as_deref(), Some("more"));
        assert_eq!((opens(0, 0), opens(0, 1)), (Some("more/sub"), Some("main")));
        let sub = &config.rows[1].extras[0];
        assert_eq!(sub.custom.as_ref().unwrap().image.as_deref(), Some("😀"));
        assert_eq!(sub.command, "tap-sub");
    }

    #[test]
    fn odd_names_and_huge_files_do_no_harm() {
        let directory = std::env::temp_dir().join(format!("fnstrip-odd-{}", std::process::id()));
        let path = directory.join("config.toml");
        let rows = rows_directory(&path);
        fs::create_dir_all(&rows).unwrap();
        let button = "[[extras]]\nicon = \"cpu\"\n";
        let long = "a".repeat(240);
        for (name, title) in [
            ("01-{a|b}", ""),
            ("02-red\x1b[31m\tx", ""),
            ("03-blank", "title = \"  \"\n"),
            ("04-lines", "title = \"One\\nTwo\"\n"),
            (long.as_str(), ""),
        ] {
            fs::write(
                rows.join(format!("{name}.toml")),
                format!("{title}{button}"),
            )
            .unwrap();
        }
        let huge = format!("{button}#{}", "x".repeat(1 << 20));
        fs::write(rows.join("05-huge.toml"), huge).unwrap();
        fs::write(rows.join("06-bytes\x1b.toml"), [0xff, 0xfe]).unwrap();
        let (config, problems) = Config::read_from(&path);
        fs::remove_dir_all(&directory).unwrap();
        let labels: Vec<String> = config
            .menu_buttons()
            .into_iter()
            .map(|button| button.custom.unwrap().label.unwrap())
            .collect();
        let long = format!("A{}", &long[1..]);
        let expected = ["(a|b)", "Red [31m x", "Blank", "One\nTwo", &long];
        assert_eq!(labels, expected);
        let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("larger than 1 MB; left out"));
        assert!(problems[1].contains("06-bytes?.toml: not UTF-8 text"));
    }

    #[test]
    fn a_menu_fills_itself() {
        let directory = std::env::temp_dir().join(format!("fnstrip-menu-{}", std::process::id()));
        let path = directory.join("config.toml");
        let rows = rows_directory(&path);
        fs::create_dir_all(&rows).unwrap();
        let write = |name: &str, text: &str| fs::write(rows.join(name), text).unwrap();
        let button = "[[extras]]\nicon = \"cpu\"\n";
        fs::write(&path, format!("menu = true\n{button}")).unwrap();
        write("00-menu.toml", "menu = true\n");
        // Alone, it has nothing to show.
        let (config, problems) = Config::read_from(&path);
        assert!(config.rows.is_empty() && config.menu_buttons().is_empty());
        assert_eq!(problems.len(), 1, "not in config.toml: {problems:?}");
        fs::write(&path, button).unwrap();
        for number in 1..=12 {
            write(&format!("{number:02}-row-{number}.toml"), button);
        }
        write("02-row-2.toml", &format!("title = \"Two\"\n{button}"));
        write("03-row-3.toml", "menu = true\n");
        let (config, problems) = Config::read_from(&path);
        let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("is the menu already"), "{problems:?}");
        assert!(
            problems[1].contains("12-row-12.toml: at most 10 rows"),
            "{problems:?}"
        );
        let menu = config.menu_buttons();
        assert_eq!((menu.len(), config.rows.len()), (MAX_ROWS, MAX_ROWS));
        let label = |index: usize| menu[index].custom.as_ref().unwrap().label.clone().unwrap();
        assert_eq!((label(0).as_str(), label(1).as_str()), ("Row 1", "Two"));
        assert_eq!(menu[2].opens.as_deref(), Some("row-4"));
        // The row a double-tap shows isn't in it: the extras row has its place.
        fs::write(&path, format!("double_tap = \"row-2\"\n{button}")).unwrap();
        let (config, _) = Config::read_from(&path);
        let menu = config.menu_buttons();
        assert_eq!((menu.len(), config.double_tap_index()), (MAX_ROWS, 2));
        assert_eq!(menu[1].opens.as_deref(), Some("main"));
        // Unless there's nothing in it.
        fs::write(&path, "double_tap = \"row-2\"\n").unwrap();
        let (config, _) = Config::read_from(&path);
        assert!(config.extras.is_empty());
        assert_eq!(config.menu_buttons()[1].opens.as_deref(), Some("row-2"));
        // No such row: the extras row.
        fs::write(&path, format!("double_tap = \"nope\"\n{button}")).unwrap();
        let (config, problems) = Config::read_from(&path);
        assert_eq!(config.double_tap_index(), 0);
        let said = |problem: &FileProblem| {
            problem
                .to_string()
                .contains("double_tap = \"nope\": no such")
        };
        assert!(problems.iter().any(said), "{problems:?}");
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_folder_holds_the_subrows_of_its_row() {
        let directory = std::env::temp_dir().join(format!("fnstrip-sub-{}", std::process::id()));
        let path = directory.join("config.toml");
        let rows = rows_directory(&path);
        for folder in ["agents/deeper", "main", "04-agents", "scripts"] {
            fs::create_dir_all(rows.join(folder)).unwrap();
        }
        let write = |name: &str, text: &str| fs::write(rows.join(name), text).unwrap();
        let button = "[[extras]]\nicon = \"cpu\"\n";
        fs::write(&path, format!("{button}opens = \"main/more\"\n")).unwrap();
        write("00-menu.toml", "menu = true\n");
        write(
            "04-agents.toml",
            &format!("{button}opens = \"agents/claude\"\n{button}opens = \"claude\"\n"),
        );
        write("agents/01-claude.toml", button);
        write(
            "agents/02-codex.toml",
            &format!("title = \"Codex\"\n{button}"),
        );
        write("agents/03-menu.toml", "menu = true\n");
        write("agents/deeper/x.toml", button);
        write("main/more.toml", button);
        write("04-agents/lost.toml", button);
        write("scripts/a.sh", "true");
        let (config, problems) = Config::read_from(&path);
        let watched = all_row_files(&path).len();
        fs::remove_dir_all(&directory).unwrap();
        let names: Vec<&str> = config.all_rows().map(|(name, _)| name).collect();
        assert_eq!(
            names,
            [
                "main",
                "agents",
                "main/more",
                "agents/claude",
                "agents/codex"
            ]
        );
        let menu = config.menu_buttons();
        assert_eq!(menu.len(), 1, "no subrows in the menu");
        assert_eq!(menu[0].opens.as_deref(), Some("agents"));
        assert_eq!(config.rows[2].title(), "Claude");
        assert_eq!(config.rows[2].parent(), Some("agents"));
        assert_eq!(watched, 7);
        let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
        assert_eq!(problems.len(), 3, "{problems:?}");
        for wanted in [
            "agents/03-menu.toml: the menu is for",
            "04-agents: its rows aren't used",
            "opens = \"claude\": no such row",
        ] {
            assert!(
                problems.iter().any(|problem| problem.contains(wanted)),
                "{wanted}: {problems:?}"
            );
        }
    }

    #[test]
    fn any_button_can_change_sides() {
        let config = clean(
            "[[extras]]\nicon = \"cpu\"\nside = \"left\"\n[[extras]]\nicon = \"mic\"\ncommand = \"x\"\nside = \"right\"\n[[extras]]\nicon = \"mem\"",
        );
        let sides: Vec<bool> = config.extras.iter().map(|extra| extra.right).collect();
        assert_eq!(sides, [false, true, true]);
    }

    #[test]
    fn a_button_can_have_a_command_for_each_login() {
        let config = clean("[[extras]]\nicon = \"mic\"\ncommand = \"x\"\nat_login = \"unmute\"");
        assert_eq!(config.extras[0].at_login.as_deref(), Some("unmute"));
        let shipped = Config::default_config();
        assert!(shipped.extras.iter().all(|extra| extra.at_login.is_none()));
    }

    #[test]
    fn the_bars_brightness_and_when_it_dims() {
        let usual = clean("");
        assert_eq!((usual.bar_brightness, usual.dim_brightness), (100, 40));
        assert_eq!(usual.dim_after, Some(Duration::from_secs(60)));
        assert_eq!(clean("dim_brightness = \"25%\"").dim_brightness, 25);
        for text in ["70", "\"70\"", "\"70%\"", "\"70 %\""] {
            assert_eq!(
                clean(&format!("bar_brightness = {text}")).bar_brightness,
                70
            );
        }
        assert_eq!(clean("bar_brightness = 1").bar_brightness, 1);
        for (text, seconds) in [
            ("90", 90),
            ("\"30s\"", 30),
            ("\"1m\"", 60),
            ("\"2h\"", 7_200),
        ] {
            let after = clean(&format!("dim_after = {text}")).dim_after;
            assert_eq!(after, Some(Duration::from_secs(seconds)));
        }
        for text in ["off", "\"off\"", "false", "0"] {
            assert_eq!(clean(&format!("dim_after = {text}")).dim_after, None);
        }
        for wrong in [
            "bar_brightness = 0",
            "bar_brightness = 101",
            "bar_brightness = \"on\"",
            "bar_brightness = \"\"",
            "dim_brightness = 0",
            "dim_after = \"on\"",
            "dim_after = true",
            "dim_after = \"soon\"",
            "dim_after = \"2d\"",
        ] {
            let (config, problems) = Config::parse(wrong);
            assert_eq!(problems.len(), 1, "{wrong}");
            assert_eq!(config, clean(""), "{wrong}");
        }
    }

    #[test]
    fn durations_take_a_unit() {
        assert_eq!(parse_duration("90"), Some(90));
        assert_eq!(parse_duration("90s"), Some(90));
        assert_eq!(parse_duration("15m"), Some(900));
        assert_eq!(parse_duration("2h"), Some(7200));
        assert_eq!(parse_duration("1d"), Some(86_400));
        assert_eq!(parse_duration("m"), None);
        assert_eq!(parse_duration("5y"), None);
    }

    #[test]
    fn on_off_settings_take_strings_or_booleans() {
        // Retired, but still read: older configs have it.
        assert_eq!(clean("debug_gestures = \"on\""), clean(""));
        assert_eq!(clean("debug_gestures = true"), clean(""));
        assert!(!clean("startup_animation = false").startup_animation);
        assert!(clean("").startup_animation);
        assert!(Config::default_config().startup_animation);
        assert!(!clean("dark_with_screen = \"off\"").dark_with_screen);
        assert!(clean("").dark_with_screen);
        assert_eq!(clean("").screensaver, None);
        assert_eq!(clean("screensaver = \"off\"").screensaver, None);
        assert_eq!(
            clean("screensaver = \"plasma\"").screensaver,
            Some((SaverArt::Plasma, 100))
        );
        assert_eq!(
            clean("screensaver = \"fire:0.5\"").screensaver,
            Some((SaverArt::Fire, 50))
        );
        for wrong in ["fire:0", "fire:9", "fire:", "fire:x", "omarchy:2"] {
            assert!(saver_art(wrong).is_none(), "{wrong}");
        }
        assert_eq!(saver_speed("1.25"), Some(125));
        for (name, colours) in [("auto", SaverColours::Own), ("theme", SaverColours::Theme)] {
            let config = clean(&format!("screensaver_colors = \"{name}\""));
            assert_eq!(config.screensaver_colors, colours);
        }
        assert_eq!(
            clean("screensaver_colors = \"#010203 #ffffff\"").screensaver_colors,
            SaverColours::These(vec![[1, 2, 3], [255; 3]])
        );
        assert!(
            problem("screensaver_colors = \"blue\"")
                .1
                .contains("colours")
        );
        assert!(saver_colours("").is_err());
        assert!(
            clean("screensaver_effects = \"auto\"")
                .screensaver_effects
                .is_empty()
        );
        assert_eq!(
            clean("screensaver_effects = \"rain  beams\"").screensaver_effects,
            ["rain", "beams"]
        );
        assert!(
            problem("screensaver_effects = \"--help\"")
                .1
                .contains("names")
        );
        assert!(problem("screensaver = \"lava\"").1.contains("plasma"));
        assert_eq!(
            clean("screensaver_status = \"pidof -q saver\"").screensaver_status,
            Some("pidof -q saver".to_owned())
        );
        assert!(
            problem("debug_gestures = \"maybe\"")
                .1
                .contains("\"on\" or \"off\"")
        );
        assert!(problem("theme = true").1.contains("quoted string"));
    }

    /// Every way to write on and off, in every setting that has an on or an off.
    #[test]
    fn on_and_off_can_be_written_in_the_usual_ways() {
        let spellings = |words: [&str; 4]| -> Vec<String> {
            words
                .iter()
                .flat_map(|word| {
                    let mut capital = word.to_string();
                    capital[..1].make_ascii_uppercase();
                    [word.to_string(), capital, word.to_ascii_uppercase()]
                })
                .flat_map(|word| [format!("\"{word}\""), format!("'{word}'"), word])
                .collect()
        };
        let on = spellings(["on", "true", "yes", "1"]);
        let off = spellings(["off", "false", "no", "0"]);
        for (is_on, words) in [(true, on), (false, off)] {
            assert_eq!(words.len(), 36);
            for word in words {
                let set = |key: &str| clean(&format!("{key} = {word}"));
                let refused = |key: &str| {
                    let (config, problems) = Config::parse(&format!("{key} = {word}"));
                    assert_eq!(problems.len(), 1, "{key} = {word}");
                    assert_eq!(config, clean(""), "{key} = {word}");
                };
                assert_eq!(set("startup_animation").startup_animation, is_on, "{word}");
                assert_eq!(set("dark_with_screen").dark_with_screen, is_on, "{word}");
                assert_eq!(set("fn_hold").fn_hold_stays, is_on, "{word}");
                assert_eq!(set("menu").row.menu, is_on, "{word}");
                assert_eq!(set("debug_gestures"), clean(""), "{word}");
                let (lock, touch, clock) = if is_on {
                    (LockedStatus::Auto, TouchActivity::Auto, DEFAULT_CLOCK)
                } else {
                    (LockedStatus::Off, TouchActivity::Off, "")
                };
                assert_eq!(set("locked_status").locked_status, lock, "{word}");
                assert_eq!(set("touch_activity").touch_activity, touch, "{word}");
                assert_eq!(set("locked_clock").locked_clock, clock, "{word}");
                // On doesn't say which one, and off is `screensaver`'s to say.
                if is_on {
                    refused("screensaver");
                    assert_eq!(set("screensaver_status").screensaver_status, None);
                } else {
                    assert_eq!(set("screensaver").screensaver, None);
                    refused("screensaver_status");
                }
                // Neither means anything here.
                for key in [
                    "default_row",
                    "theme",
                    "temperature_unit",
                    "screensaver_colors",
                ] {
                    refused(key);
                }
            }
        }
        // Other words and numbers aren't on or off.
        for word in ["2", "10", "01", "\"\"", "\"o\"", "\"onn\"", "\"y\""] {
            for key in ["startup_animation", "dark_with_screen", "fn_hold"] {
                assert_eq!(
                    Config::parse(&format!("{key} = {word}")).1.len(),
                    1,
                    "{word}"
                );
            }
        }
        // A command that only begins with one is a command.
        assert_eq!(
            clean("locked_status = \"true && pidof x\"").locked_status,
            LockedStatus::Command("true && pidof x".to_owned())
        );
        // And a button's text and thresholds stay as they're written.
        let config = clean(
            "[[extras]]\nicon = \"custom\"\nsource = \"/x\"\nlabel = \"On\"\n\
             bar1 = \"{a}\"\nwarn = 0\nalert = 1\n",
        );
        let button = config.extras[0].custom.as_ref().expect("a custom button");
        assert_eq!(button.label.as_deref(), Some("On"));
        assert_eq!((button.warn, button.alert), (Some(0), Some(1)));
    }

    #[test]
    fn temperature_is_celsius_unless_set_to_fahrenheit() {
        assert!(!clean("").fahrenheit);
        assert!(clean("temperature_unit = \"f\"").fahrenheit);
        assert!(clean("temperature_unit = \"Fahrenheit\"").fahrenheit);
        assert!(!clean("temperature_unit = \"c\"").fahrenheit);
        assert!(!Config::parse("temperature_unit = \"k\"").0.fahrenheit);
    }

    #[test]
    fn theme_and_colors_apply_in_that_order() {
        let config =
            clean("theme = \"mono\"\n[colors]\nlabel = \"#fffff0\"\n[[extras]]\nicon = \"cpu\"\n");
        let mono = Theme::named("mono").unwrap();
        assert_eq!(config.theme.plate, mono.plate);
        assert_eq!(config.theme.label.blue, 0xf0);
        assert_eq!(config.extras.len(), 1);
        assert_eq!(clean("").theme, Theme::DEFAULT);
        assert!(problem("theme = \"neon\"").1.contains("unknown theme"));
        assert_eq!(problem("[colors]\nplate = \"grey\"").0, 2);
    }

    #[test]
    fn fn_hold_is_a_top_level_setting() {
        assert!(clean("").fn_hold_stays);
        assert!(clean("fn_hold = 'stay'").fn_hold_stays);
        assert!(!clean("fn_hold = 'back'").fn_hold_stays);
        assert_eq!(problem("\nfn_hold = 'x'").0, 2);
    }

    #[test]
    fn default_row_is_a_top_level_setting() {
        assert!(clean("default_row = 'function'").function_row_first);
        assert!(!clean("default_row = 'controls'").function_row_first);
        assert_eq!(problem("\ndefault_row = 'x'").0, 2);
        assert!(
            problem("[[extras]]\ndefault_row = 'function'")
                .1
                .contains("belongs above")
        );
    }

    #[test]
    fn problems_name_the_line() {
        let cases = [
            ("color = \"red\"", 1, "unknown setting"),
            ("[buttons]", 1, "unknown section"),
            ("[[extras]]\nicon = mic", 2, "quoted"),
            (
                "[[extras]]\nicon = \"mic\"\ncolour = \"red\"",
                3,
                "unknown key",
            ),
            ("[[extras]]\nicon = \"mic\"\nicon = \"vpn\"", 3, "twice"),
            (
                "[[extras]]\nicon = \"kettle\"\ncommand = \"x\"",
                1,
                "unknown icon",
            ),
            ("[[extras]]\nicon = \"mic\"", 1, "no command"),
            ("[[extras]]\ncommand = \"x\"", 1, "no icon"),
            ("[[extras]]\ncommand = \"x", 2, "unterminated"),
            ("just words", 1, "expected key"),
        ];
        for (text, line, fragment) in cases {
            let (at, message) = problem(text);
            assert_eq!(at, line, "{text}");
            assert!(message.contains(fragment), "{text}: {message}");
        }
    }

    #[test]
    fn a_problem_costs_only_its_own_line_or_button() {
        // A setting from a newer fnstrip, a typo'd value, an unknown section with its
        // entries, and a broken button: everything else still applies.
        let (config, problems) = Config::parse(
            "theme = \"mono\"\n\
             sparkles = \"on\"\n\
             startup_animation = \"maybe\"\n\
             debug_gestures = \"on\"\n\
             [sounds]\n\
             click = \"on\"\n\
             [[extras]]\n\
             icon = \"cpu\"\n\
             [[extras]]\n\
             icon = \"kettle\"\n\
             command = \"x\"\n\
             [[extras]]\n\
             icon = \"mem\"\n\
             speed = \"fast\"\n",
        );
        assert_eq!(config.theme, Theme::named("mono").unwrap());
        assert!(config.startup_animation, "a bad value keeps the default");
        let icons: Vec<_> = config.extras.iter().map(|extra| extra.icon).collect();
        assert_eq!(icons, [ExtraIcon::Cpu, ExtraIcon::Memory]);
        let lines: Vec<_> = problems.iter().map(|problem| problem.line).collect();
        assert_eq!(lines, [2, 3, 5, 9, 14], "{problems:?}");
    }

    #[test]
    fn extras_beyond_ten_are_left_out() {
        let entry = "[[extras]]\nicon = \"mic\"\ncommand = \"x\"\n";
        assert_eq!(clean(&entry.repeat(MAX_EXTRAS)).extras.len(), MAX_EXTRAS);
        let (config, problems) = Config::parse(&entry.repeat(MAX_EXTRAS + 1));
        assert_eq!(config.extras.len(), MAX_EXTRAS);
        assert_eq!(problems.len(), 1);
    }
}
