//! Custom buttons (`icon = "custom"`): values from a file or a command, laid out by the
//! config as a label and up to two rows of bars and text. Nothing about any one program is
//! built in: the config names the values (`{rate_limits.five_hour.used_percentage}`), and
//! this module reads them, fills in the templates and draws the face.
//!
//! The source is read while the extras row shows (each second), never otherwise. It holds
//! JSON (an object; nested keys are joined with dots, array items by their index), or
//! `key=value` / `key: value` lines. A source that can't be read, or doesn't parse (such as a
//! file caught half-written), keeps the last values it gave, greyed out.
//!
//! Templates: `{name}` is a value as given; `{name|round}` a number rounded to a whole one;
//! `{name|left}` the time until a moment, given in Unix seconds or as an ISO 8601 time
//! ("3h 5m", "2d 4h", "now"); `{name|percent}` a fraction (0 to 1) as a percentage;
//! `{name|invert}` 100 less it (used, from what remains). Filters chain. A value the source doesn't have shows as `--`.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::Read as _;
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::{CustomConfig, CustomSource};
use crate::picture::{self, Picture};
use crate::text::{Font, TEXT};
use crate::theme::FaceTint;

/// The most of a source that's read.
const READ_LIMIT: u64 = 64 * 1024;
/// How long a `source_command` may take.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
/// Shown for a value the source doesn't have.
const MISSING: &str = "--";

/// Values by name.
pub type Data = BTreeMap<String, String>;

// ---- Reading the source ------------------------------------------------------------------

/// The values in `text`: a JSON object, or `key=value` (or `key: value`) lines. None if it
/// looks like JSON but isn't valid (such as a file read while it was being written).
#[must_use]
pub fn parse_data(text: &str) -> Option<Data> {
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') {
        let mut parser = Json {
            text: trimmed.as_bytes(),
            at: 0,
        };
        let mut data = Data::new();
        parser.value("", &mut data, 0)?;
        parser.space();
        return (parser.at == parser.text.len()).then_some(data);
    }
    Some(
        text.lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    return None;
                }
                let (key, value) = match (line.find('='), line.find(':')) {
                    (Some(equals), Some(colon)) if colon < equals => line.split_at(colon),
                    (Some(equals), _) => line.split_at(equals),
                    (None, Some(colon)) => line.split_at(colon),
                    (None, None) => return None,
                };
                let value = value[1..].trim().trim_matches('"');
                Some((key.trim().to_owned(), value.to_owned()))
            })
            .collect(),
    )
}

/// A small JSON reader that flattens what it reads into `Data`.
struct Json<'a> {
    text: &'a [u8],
    at: usize,
}

impl Json<'_> {
    /// Nesting deeper than this is refused (no stack overflow on hostile input).
    const MAX_DEPTH: usize = 32;

    fn space(&mut self) {
        while self.text.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> Option<()> {
        self.space();
        (self.text.get(self.at) == Some(&byte)).then(|| self.at += 1)
    }

    fn value(&mut self, key: &str, data: &mut Data, depth: usize) -> Option<()> {
        if depth > Self::MAX_DEPTH {
            return None;
        }
        self.space();
        let join = |child: &str| {
            if key.is_empty() {
                child.to_owned()
            } else {
                format!("{key}.{child}")
            }
        };
        match self.text.get(self.at)? {
            b'{' => {
                self.at += 1;
                if self.eat(b'}').is_some() {
                    return Some(());
                }
                loop {
                    self.space();
                    let name = self.string()?;
                    self.eat(b':')?;
                    self.value(&join(&name), data, depth + 1)?;
                    if self.eat(b',').is_none() {
                        return self.eat(b'}');
                    }
                }
            }
            b'[' => {
                self.at += 1;
                if self.eat(b']').is_some() {
                    return Some(());
                }
                for index in 0.. {
                    self.value(&join(&index.to_string()), data, depth + 1)?;
                    if self.eat(b',').is_none() {
                        break;
                    }
                }
                self.eat(b']')
            }
            b'"' => {
                let text = self.string()?;
                data.insert(key.to_owned(), text);
                Some(())
            }
            _ => {
                let start = self.at;
                while self
                    .text
                    .get(self.at)
                    .is_some_and(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(byte))
                {
                    self.at += 1;
                }
                let word = std::str::from_utf8(&self.text[start..self.at]).ok()?;
                match word {
                    // An absent value.
                    "null" => {}
                    "true" | "false" => {
                        data.insert(key.to_owned(), word.to_owned());
                    }
                    _ if word.parse::<f64>().is_ok() => {
                        data.insert(key.to_owned(), word.to_owned());
                    }
                    _ => return None,
                }
                Some(())
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        if self.text.get(self.at) != Some(&b'"') {
            return None;
        }
        self.at += 1;
        let mut bytes = Vec::new();
        loop {
            let byte = *self.text.get(self.at)?;
            self.at += 1;
            match byte {
                b'"' => return String::from_utf8(bytes).ok(),
                b'\\' => {
                    let escaped = *self.text.get(self.at)?;
                    self.at += 1;
                    let char = match escaped {
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'u' => {
                            let first = self.hex4()?;
                            let code = if (0xd800..0xdc00).contains(&first) {
                                // A surrogate pair.
                                (self.text.get(self.at..self.at + 2)? == b"\\u").then_some(())?;
                                self.at += 2;
                                let second = self.hex4()?;
                                0x10000 + ((first - 0xd800) << 10) + (second.checked_sub(0xdc00)?)
                            } else {
                                first
                            };
                            char::from_u32(code)?
                        }
                        other => char::from(other),
                    };
                    let mut buffer = [0; 4];
                    bytes.extend_from_slice(char.encode_utf8(&mut buffer).as_bytes());
                }
                _ => bytes.push(byte),
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let digits = std::str::from_utf8(self.text.get(self.at..self.at + 4)?).ok()?;
        self.at += 4;
        u32::from_str_radix(digits, 16).ok()
    }
}

/// `~` and `$NAME` / `${NAME}` in a source path, from the environment.
#[must_use]
pub fn expand_path(path: &str) -> PathBuf {
    let path = match path.strip_prefix("~/") {
        Some(rest) => format!("${{HOME}}/{rest}"),
        None => path.to_owned(),
    };
    let mut expanded = String::new();
    let mut rest = path.as_str();
    while let Some(at) = rest.find('$') {
        expanded.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, next) = if let Some(braced) = after.strip_prefix('{') {
            match braced.split_once('}') {
                Some((name, next)) => (name, next),
                None => (braced, ""),
            }
        } else {
            let end = after
                .find(|char: char| !(char.is_ascii_alphanumeric() || char == '_'))
                .unwrap_or(after.len());
            after.split_at(end)
        };
        match std::env::var(name) {
            Ok(value) => expanded.push_str(&value),
            // XDG_RUNTIME_DIR, if the environment lacks it (it's the same everywhere).
            Err(_) if name == "XDG_RUNTIME_DIR" => {
                expanded.push_str("/run/user/");
                expanded.push_str(&user_id().to_string());
            }
            Err(_) => {}
        }
        rest = next;
    }
    expanded.push_str(rest);
    PathBuf::from(expanded)
}

fn user_id() -> u32 {
    use std::os::unix::fs::MetadataExt as _;
    fs::metadata("/proc/self").map_or(0, |metadata| metadata.uid())
}

/// Runs `command` with `sh -c`, and returns what it printed (at most [`READ_LIMIT`]). It
/// gets its own process group, so stopping it also stops what it started: it's run every
/// second, and leftovers would pile up. `search`: a `PATH` other than ours.
///
/// # Errors
///
/// Says why it gave nothing: it couldn't start, failed, or took too long.
pub fn run_command(command: &str, search: Option<&OsStr>) -> Result<String, String> {
    let mut shell = Command::new("sh");
    crate::desktop_env::give(&mut shell);
    if let Some(search) = search {
        shell.env("PATH", search);
    }
    let mut child = shell
        .arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|error| format!("couldn't run it: {error}"))?;
    let group = child.id();
    let mut stdout = child.stdout.take().ok_or("no output")?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = (&mut stdout).take(READ_LIMIT).read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                kill_group(group);
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "took longer than {} s; stopped",
                    COMMAND_TIMEOUT.as_secs()
                ));
            }
            Err(error) => return Err(error.to_string()),
        }
    };
    if !status.success() {
        return Err(format!("failed ({status})"));
    }
    // Its output, unless something it started in the background still holds it open.
    let bytes = receiver
        .recv_timeout(Duration::from_millis(500))
        .map_err(|_| {
            kill_group(group);
            "it left a process running that keeps its output open; stopped".to_owned()
        })?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Kills every process in `group` (through the shell's `kill`: std only kills one process).
pub(crate) fn kill_group(group: u32) {
    let _ = Command::new("sh")
        .arg("-c")
        .arg(format!("kill -9 -{group}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// What one read of a source gave.
#[derive(Debug)]
pub struct Reading {
    /// The values, if it could be read and parsed.
    pub data: Result<Data, String>,
    /// A file's age in seconds (from its modification time).
    pub age: Option<u64>,
}

impl Reading {
    /// Whether it's a file older than `limit` seconds.
    #[must_use]
    pub fn is_stale(&self, limit: Option<u64>) -> bool {
        matches!((self.age, limit), (Some(age), Some(limit)) if age > limit)
    }
}

/// Reads `source` once (a command with `search` as its `PATH`, if given).
#[must_use]
pub fn read(source: &CustomSource, search: Option<&OsStr>) -> Reading {
    match source {
        CustomSource::None => Reading {
            data: Ok(Data::new()),
            age: None,
        },
        CustomSource::File(path) => {
            let path = expand_path(path);
            let metadata = fs::metadata(&path);
            // Opening a pipe would wait for its writer.
            if metadata.as_ref().is_ok_and(|metadata| !metadata.is_file()) {
                return Reading {
                    data: Err(format!("{}: not a file", path.display())),
                    age: None,
                };
            }
            let age = metadata
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| SystemTime::now().duration_since(modified).ok())
                .map(|age| age.as_secs());
            let data = fs::File::open(&path)
                .and_then(|file| {
                    let mut text = String::new();
                    file.take(READ_LIMIT).read_to_string(&mut text)?;
                    Ok(text)
                })
                .map_err(|error| format!("{}: {error}", path.display()))
                .and_then(|text| {
                    parse_data(&text).ok_or_else(|| format!("{}: not valid JSON", path.display()))
                });
            Reading { data, age }
        }
        CustomSource::Command(command) => Reading {
            data: run_command(command, search).and_then(|text| {
                parse_data(&text).ok_or_else(|| "its output isn't valid JSON".to_owned())
            }),
            age: None,
        },
    }
}

// ---- Templates -----------------------------------------------------------------------------

/// `template` with its `{placeholders}` filled in from `data` at Unix time `now`; the
/// names `data` lacks are added to `missing`.
#[must_use]
pub fn fill(template: &str, data: &Data, now: u64, missing: &mut Vec<String>) -> String {
    let mut filled = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|close| open + close) else {
            break;
        };
        filled.push_str(&rest[..open]);
        let inner = &rest[open + 1..close];
        let mut parts = inner.split('|').map(str::trim);
        let name = parts.next().unwrap_or_default();
        let value = data.get(name).and_then(|value| {
            parts.try_fold(value.clone(), |value, filter| apply(&value, filter, now))
        });
        if let Some(value) = value {
            filled.push_str(&value);
        } else {
            filled.push_str(MISSING);
            if !missing.iter().any(|known| known == name) {
                missing.push(name.to_owned());
            }
        }
        rest = &rest[close + 1..];
    }
    filled.push_str(rest);
    filled
}

/// One value through its filter; None if the filter doesn't fit it.
fn apply(value: &str, filter: &str, now: u64) -> Option<String> {
    let number = || {
        value
            .trim()
            .trim_end_matches('%')
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())
    };
    match filter {
        "" => Some(value.to_owned()),
        "round" => number().map(|number| number.round().to_string()),
        "percent" => number().map(|number| (number * 100.0).to_string()),
        "invert" => number().map(|number| (100.0 - number).to_string()),
        "left" => moment(value).map(|at| time_left(at.saturating_sub(now))),
        _ => None,
    }
}

/// A moment as Unix seconds: a number (of seconds, or as JavaScript's `Date.now()` gives,
/// milliseconds), or an ISO 8601 time ("2026-12-21T19:40:00Z", with
/// a `+01:00`-style offset, or none for UTC).
fn moment(value: &str) -> Option<u64> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<f64>() {
        // As seconds, this is past the year 5000.
        let seconds = if seconds >= 1e11 {
            seconds / 1000.0
        } else {
            seconds
        };
        return (seconds >= 0.0).then(|| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let seconds = seconds as u64;
            seconds
        });
    }
    let (date, time) = value.split_once(['T', ' '])?;
    let mut date = date.splitn(3, '-').map(str::parse::<i64>);
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    // The offset: "Z", "+hh:mm", "-hh:mm" or "+hhmm".
    let (clock, offset) = if let Some(clock) = time.strip_suffix(['Z', 'z']) {
        (clock, 0)
    } else if let Some(at) = time.rfind(['+', '-']) {
        let (clock, zone) = time.split_at(at);
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        let digits: String = zone[1..].chars().filter(char::is_ascii_digit).collect();
        if digits.len() != 4 {
            return None;
        }
        let hours: i64 = digits[..2].parse().ok()?;
        let minutes: i64 = digits[2..].parse().ok()?;
        (clock, sign * (hours * 3600 + minutes * 60))
    } else {
        (time, 0)
    };
    let mut clock = clock.splitn(3, ':');
    let hour: i64 = clock.next()?.parse().ok()?;
    let minute: i64 = clock.next()?.parse().ok()?;
    let second = clock
        .next()
        .map_or(Some(0.0), |second| second.parse::<f64>().ok())?;
    let valid = (1970..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && (0..=24).contains(&hour)
        && (0..=59).contains(&minute)
        && (0.0..=60.0).contains(&second);
    if !valid {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    let seconds =
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second as i64
            - offset;
    u64::try_from(seconds).ok()
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// "now", "<1m", "45m", "3h 5m", "2d 4h".
fn time_left(seconds: u64) -> String {
    let minutes = seconds / 60;
    match seconds {
        0 => "now".to_owned(),
        1..60 => "<1m".to_owned(),
        60..3600 => format!("{minutes}m"),
        3600..86_400 => format!("{}h {}m", minutes / 60, minutes % 60),
        _ => format!("{}d {}h", minutes / 1440, minutes / 60 % 24),
    }
}

// ---- The face ------------------------------------------------------------------------------

/// How full a bar is, and its colour.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
    Normal,
    Warn,
    Alert,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// A bar's fill (0 to 100), and its percentage printed at its left; None: text only,
    /// or a bar whose value is missing (an empty bar with `--`).
    pub bar: Option<Option<f64>>,
    pub text: String,
    pub tone: Tone,
}

/// A custom button's face, filled in: what to draw.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Face {
    pub labels: Vec<String>,
    pub picture: Option<Arc<Picture>>,
    pub rows: Vec<Row>,
    /// Old or unreadable values: everything in grey.
    pub dim: bool,
}

impl Face {
    /// The face of `config` with `data` at Unix time `now`; names it lacks go to `missing`.
    #[must_use]
    pub fn new(
        config: &CustomConfig,
        data: &Data,
        dim: bool,
        now: u64,
        missing: &mut Vec<String>,
    ) -> Self {
        let labels = config
            .label
            .as_deref()
            .map(|label| {
                fill(label, data, now, missing)
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .take(2)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let rows = config
            .rows
            .iter()
            .map(|row| {
                let bar = row.bar.as_deref().map(|bar| {
                    fill(bar, data, now, missing)
                        .trim()
                        .trim_end_matches('%')
                        .parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite())
                        .map(|value| value.clamp(0.0, 100.0))
                });
                // As it's printed, so a bar that says 75% is one that reached 75.
                let percent = bar.flatten().unwrap_or(0.0).round();
                let reached = |threshold: Option<u8>| {
                    threshold.is_some_and(|threshold| percent >= f64::from(threshold))
                };
                let tone = if bar.flatten().is_none() {
                    Tone::Normal
                } else if reached(config.alert) {
                    Tone::Alert
                } else if reached(config.warn) {
                    Tone::Warn
                } else {
                    Tone::Normal
                };
                Row {
                    bar,
                    text: row
                        .text
                        .as_deref()
                        .map(|text| fill(text, data, now, missing))
                        .unwrap_or_default(),
                    tone,
                }
            })
            .collect();
        Self {
            labels,
            picture: None,
            rows,
            dim,
        }
    }

    /// The face as text, for `--check`: "Opus; 24% 3h 5m; 81% 2d 4h".
    #[must_use]
    pub fn describe(&self) -> String {
        let label = self.labels.join(" ");
        let rows = self.rows.iter().map(|row| {
            let bar = row.bar.map(shown_percent).unwrap_or_default();
            format!("{bar} {}", row.text).trim().to_owned()
        });
        std::iter::once(label)
            .chain(rows)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// A bar's value as it's printed; `--` for a missing one.
fn shown_percent(percent: Option<f64>) -> String {
    percent.map_or_else(|| MISSING.to_owned(), |percent| format!("{percent:.0}%"))
}

/// Keeps a custom button's last good values, so a failed read shows them greyed out.
#[derive(Debug, Default)]
pub struct Reader {
    last: Option<Data>,
    /// The last error, so each one is logged once.
    error: Option<String>,
    /// When it was last read (for `every`).
    read_at: Option<Instant>,
    /// The last picture it looked for, by name, and what it found.
    picture: Option<(String, Option<Arc<Picture>>)>,
}

impl Reader {
    /// Reads `config`'s source and returns the face to show, and the error if this read
    /// failed for a new reason (to log once).
    pub fn face(&mut self, config: &CustomConfig, now: u64) -> (Face, Option<String>) {
        let (mut face, mut news) = self.values(config, now);
        if let Some(image) = &config.image {
            let empty = Data::new();
            let data = self.last.as_ref().unwrap_or(&empty);
            let mut missing = Vec::new();
            let image = fill(image, data, now, &mut missing);
            let picture = match &self.picture {
                Some((name, picture)) if *name == image => picture.clone(),
                // No value for it (yet), so no picture.
                _ if !missing.is_empty() || image.trim().is_empty() => None,
                _ => {
                    let picture = picture::load(&image);
                    let picture = picture.map_err(|error| news = Some(error)).ok();
                    self.picture = Some((image, picture.clone()));
                    picture
                }
            };
            face.picture.clone_from(&picture);
            if picture.is_none() && face.labels.is_empty() && face.rows.is_empty() {
                face.labels = vec!["no image".to_owned()];
            }
        }
        (face, news)
    }

    /// The face without its picture.
    fn values(&mut self, config: &CustomConfig, now: u64) -> (Face, Option<String>) {
        if let (Some(every), Some(read_at)) = (config.every, self.read_at)
            && read_at.elapsed() < Duration::from_secs(every)
        {
            // Not due: the same values, but the time left goes on.
            let empty = Data::new();
            let data = self.last.as_ref().unwrap_or(&empty);
            let failed = self.error.is_some();
            return (Face::new(config, data, failed, now, &mut Vec::new()), None);
        }
        self.read_at = Some(Instant::now());
        let reading = read(&config.source, None);
        let stale = reading.is_stale(config.stale);
        let (failed, news) = match reading.data {
            Ok(data) => {
                self.last = Some(data);
                (
                    false,
                    self.error.take().map(|_| "reading it again".to_owned()),
                )
            }
            Err(error) => {
                let news = (self.error.as_ref() != Some(&error)).then(|| error.clone());
                self.error = Some(error);
                (true, news)
            }
        };
        let empty = Data::new();
        let data = self.last.as_ref().unwrap_or(&empty);
        let face = Face::new(config, data, failed || stale, now, &mut Vec::new());
        (face, news)
    }
}

/// The time now, in Unix seconds.
#[must_use]
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

// ---- Drawing -------------------------------------------------------------------------------

/// Spacing (native pixels at the 60-high plate).
const MARGIN: usize = 6;
const LABEL_PAD: usize = 5;
const MIN_LABEL_WIDTH: usize = 44;
const MAX_LABEL_WIDTH: usize = 80;
const INSET: usize = 5;
const ROW_GAP: usize = 2;
const BAR_RADIUS: usize = 4;

const fn bgrx(red: u8, green: u8, blue: u8) -> [u8; 4] {
    [blue, green, red, 0]
}

const PLATE: [u8; 4] = bgrx(26, 28, 34);
const TRACK: [u8; 4] = bgrx(48, 52, 62);
const FILL: [u8; 4] = bgrx(92, 132, 214);
/// As the meters' warnings: amber and red keep their colour in every theme.
const FILL_WARN: [u8; 4] = bgrx(240, 175, 50);
const FILL_ALERT: [u8; 4] = bgrx(235, 75, 60);
const BRIGHT: [u8; 4] = bgrx(242, 242, 242);
const SOFT: [u8; 4] = bgrx(190, 192, 198);
const GREY: [u8; 4] = bgrx(128, 128, 128);
const HALO: [u8; 4] = [0, 0, 0, 0];

/// A face's colours: its own in the theme's tint, or all grey while its values are old.
#[derive(Clone, Copy)]
struct Palette {
    dim: bool,
    tint: FaceTint,
}

impl Palette {
    fn surface(self, base: [u8; 4]) -> [u8; 4] {
        if self.dim {
            FaceTint::Grey.apply(base)
        } else {
            self.tint.apply(base)
        }
    }

    fn fill(self, tone: Tone) -> [u8; 4] {
        match tone {
            Tone::Warn if !self.dim => FILL_WARN,
            Tone::Alert if !self.dim => FILL_ALERT,
            Tone::Normal => self.surface(FILL),
            Tone::Warn => self.surface(FILL_WARN),
            Tone::Alert => self.surface(FILL_ALERT),
        }
    }

    const fn bright(self) -> [u8; 4] {
        if self.dim { GREY } else { BRIGHT }
    }

    const fn soft(self) -> [u8; 4] {
        if self.dim { GREY } else { SOFT }
    }
}

impl Face {
    /// Draws the face into plate rows (XRGB8888, `width` pixels each), in `tint`; `lit`: on
    /// a plate of this colour (blue, green, red, unused), for a button that's on.
    pub fn draw<'a>(
        &self,
        rows: impl Iterator<Item = &'a mut [u8]>,
        width: usize,
        height: usize,
        tint: FaceTint,
        lit: Option<[u8; 4]>,
    ) {
        let mut rows: Vec<&mut [u8]> = rows.collect();
        let palette = Palette {
            dim: self.dim,
            tint,
        };
        let plate = (0, 0, width, height);
        let colour = lit.unwrap_or_else(|| palette.surface(PLATE));
        fill_rect(&mut rows, plate, 0, colour);
        let mut width = width;
        if let Some(picture) = &self.picture {
            let alone = self.labels.is_empty() && self.rows.is_empty();
            let room = if alone {
                width
            } else {
                (picture.width + LABEL_PAD).min(width)
            };
            let left = if alone {
                room.saturating_sub(picture.width) / 2
            } else {
                LABEL_PAD
            };
            let top = height.saturating_sub(picture.height) / 2;
            draw_picture(&mut rows, picture, (left, top), palette);
            if alone {
                return;
            }
            // The rest goes beside it.
            width -= room;
            for row in &mut rows {
                *row = &mut std::mem::take(row)[room * 4..];
            }
        }
        let column = self.draw_label(&mut rows, width, height, palette);

        // The rows, right of it.
        let left = if column == 0 { MARGIN } else { column };
        let right = width.saturating_sub(MARGIN);
        let count = self.rows.len().min(2);
        if count == 0 || right <= left {
            return;
        }
        let row_height = (height.saturating_sub(2 * INSET + (count - 1) * ROW_GAP)) / count;
        for (index, row) in self.rows.iter().take(2).enumerate() {
            let top = INSET + index * (row_height + ROW_GAP);
            row.draw(&mut rows, (left, top, right - left, row_height), palette);
        }
    }

    /// The label: the left column, or the whole plate with no rows. Returns the column's
    /// width.
    fn draw_label(
        &self,
        rows: &mut [&mut [u8]],
        width: usize,
        height: usize,
        palette: Palette,
    ) -> usize {
        let line = TEXT.height() as usize;
        let labels = self.label_lines(if self.rows.is_empty() {
            width.saturating_sub(2 * LABEL_PAD)
        } else {
            MAX_LABEL_WIDTH - 2 * LABEL_PAD
        });
        let column = if self.rows.is_empty() {
            width
        } else if labels.is_empty() {
            0
        } else {
            let widest = labels
                .iter()
                .map(|text| TEXT.width(text) as usize)
                .max()
                .unwrap_or(0);
            (widest + 2 * LABEL_PAD)
                .clamp(MIN_LABEL_WIDTH, MAX_LABEL_WIDTH)
                .min(width / 2)
        };
        let room = u32::try_from(column.saturating_sub(2 * LABEL_PAD)).unwrap_or(0);
        let mut top = height.saturating_sub(labels.len() * line) / 2;
        for (index, text) in labels.iter().enumerate() {
            let text = TEXT.fit(text, room);
            let left = column.saturating_sub(TEXT.width(&text) as usize) / 2;
            let colour = if index == 0 {
                palette.bright()
            } else {
                palette.soft()
            };
            draw_text(rows, TEXT, left, top, &text, colour);
            top += line;
        }
        column
    }

    /// The label as at most two lines. A single line too wide for `room` is split at the
    /// space nearest its middle, or if a half is still too wide, after the words that fit.
    fn label_lines(&self, room: usize) -> Vec<String> {
        let fits = |text: &str| TEXT.width(text) as usize <= room;
        let [only] = self.labels.as_slice() else {
            return self.labels.clone();
        };
        if fits(only) {
            return self.labels.clone();
        }
        let spaces = || only.match_indices(' ').map(|(at, _)| at);
        let halves = |at: usize| (only[..at].trim(), only[at..].trim());
        let split = spaces()
            .min_by_key(|at| at.abs_diff(only.len() / 2))
            .map(halves)
            .filter(|(first, second)| fits(first) && fits(second))
            .or_else(|| {
                spaces()
                    .map(halves)
                    .rfind(|(first, _)| fits(first))
                    .or_else(|| spaces().next().map(halves))
            });
        match split {
            Some((first, second)) => vec![first.to_owned(), second.to_owned()],
            None => self.labels.clone(),
        }
    }
}

/// `text` for the end of a bar `room` wide: whole words from its start ("3h" of "3h 5m"), or
/// if not even one fits, cut short.
fn fit_words(text: &str, room: u32) -> String {
    let mut words = text.trim_end();
    while TEXT.width(words) > room {
        let Some((fewer, _)) = words.rsplit_once(' ') else {
            return TEXT.fit(text, room);
        };
        words = fewer.trim_end();
    }
    words.to_owned()
}

impl Row {
    /// Draws the row into (`left`, `top`, `width`, `height`) of `rows`: its bar with the
    /// percentage at the left and the text at the right, or the text alone from the left.
    fn draw(
        &self,
        rows: &mut [&mut [u8]],
        (left, top, width, height): (usize, usize, usize, usize),
        palette: Palette,
    ) {
        let text_top = top + height.saturating_sub(TEXT.height() as usize) / 2;
        let right = left + width;
        let Some(bar) = self.bar else {
            let text = TEXT.fit(&self.text, u32::try_from(width).unwrap_or(0));
            draw_text(rows, TEXT, left, text_top, &text, palette.bright());
            return;
        };
        let track = (left, top, width, height);
        fill_rect(rows, track, BAR_RADIUS, palette.surface(TRACK));
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            clippy::cast_sign_loss
        )]
        let filled = (width as f64 * bar.unwrap_or(0.0) / 100.0).round() as usize;
        let fill = (left, top, filled, height);
        fill_rect(rows, fill, BAR_RADIUS, palette.fill(self.tone));
        let shown = shown_percent(bar);
        let shown_left = left + MARGIN;
        draw_text(rows, TEXT, shown_left, text_top, &shown, palette.bright());
        let used = shown_left + MARGIN + TEXT.width(&shown) as usize;
        let room = u32::try_from(right.saturating_sub(used + MARGIN)).unwrap_or(0);
        let text = fit_words(&self.text, room);
        let x = right.saturating_sub(MARGIN + TEXT.width(&text) as usize);
        draw_text(rows, TEXT, x, text_top, &text, palette.soft());
    }
}

/// Blends `picture` in at (`left`, `top`): in its own colours, or grey as the face is.
fn draw_picture(
    rows: &mut [&mut [u8]],
    picture: &Picture,
    (left, top): (usize, usize),
    palette: Palette,
) {
    let lines = picture.pixels.chunks_exact(picture.width.max(1));
    for (row, line) in rows.iter_mut().skip(top).zip(lines) {
        let under = row.as_chunks_mut::<4>().0.iter_mut().skip(left);
        for (pixel, &[blue, green, red, alpha]) in under.zip(line) {
            let mut over = [blue, green, red, 0];
            if palette.dim || palette.tint == FaceTint::Grey {
                over = FaceTint::Grey.apply(over);
            }
            // An old value's picture is half there.
            let strength = if palette.dim { 128 } else { 255 };
            let below = 255 - u32::from(alpha) * strength / 255;
            for (channel, over) in pixel.iter_mut().zip(over) {
                let mixed = u32::from(over) * strength + u32::from(*channel) * below;
                *channel = u8::try_from(mixed / 255).unwrap_or(u8::MAX);
            }
        }
    }
}

/// Fills the rectangle (`left`, `top`, `width`, `height`) of `rows`, its corners rounded by
/// `radius` (drawn square if narrower than two radii).
fn fill_rect(
    rows: &mut [&mut [u8]],
    (left, top, width, height): (usize, usize, usize, usize),
    radius: usize,
    colour: [u8; 4],
) {
    let radius = if width < 2 * radius || height < 2 * radius {
        0
    } else {
        radius
    };
    for (y, row) in rows.iter_mut().enumerate().skip(top).take(height) {
        for (x, pixel) in row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
            .skip(left)
            .take(width)
        {
            let (dx, dy) = (x - left, y - top);
            let corner = |along: usize, size: usize| {
                if along < radius {
                    Some(radius - along)
                } else if along + radius >= size {
                    Some(along + radius + 1 - size)
                } else {
                    None
                }
            };
            if let (Some(cx), Some(cy)) = (corner(dx, width), corner(dy, height)) {
                #[allow(clippy::cast_precision_loss)]
                let (cx, cy, radius) = (cx as f64 - 0.5, cy as f64 - 0.5, radius as f64);
                if cx.hypot(cy) > radius {
                    continue;
                }
            }
            *pixel = colour;
        }
    }
}

/// Writes `text` with its pen at `x` and the line's top at `top`, over a dark halo so it
/// reads on any fill; clipped to `rows`.
fn draw_text(
    rows: &mut [&mut [u8]],
    font: Font,
    x: usize,
    top: usize,
    text: &str,
    colour: [u8; 4],
) {
    const AROUND: [(i64, i64); 8] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ];
    let glyphs: Vec<_> = text.chars().filter_map(|char| font.glyph(char)).collect();
    // The halo under all of the text first, so it never covers a neighbour's ink.
    for (offsets, colour) in [(&AROUND[..], HALO), (&[(0, 0)][..], colour)] {
        let mut pen = i64::try_from(x).unwrap_or(0);
        for glyph in &glyphs {
            for &(ox, oy) in offsets {
                let left = pen + i64::from(glyph.left) + ox;
                let glyph_top = i64::try_from(top).unwrap_or(0) + i64::from(glyph.top) + oy;
                let width = glyph.width as usize;
                for (gy, ink) in glyph.pixels.chunks_exact(width.max(1)).enumerate() {
                    let Some(row) = usize::try_from(glyph_top + i64::try_from(gy).unwrap_or(0))
                        .ok()
                        .and_then(|y| rows.get_mut(y))
                    else {
                        continue;
                    };
                    let pixels = row.as_chunks_mut::<4>().0;
                    for (gx, &alpha) in ink.iter().enumerate() {
                        if let Some(pixel) = usize::try_from(left + i64::try_from(gx).unwrap_or(0))
                            .ok()
                            .and_then(|column| pixels.get_mut(column))
                        {
                            blend(pixel, colour, alpha);
                        }
                    }
                }
            }
            pen += i64::from(glyph.advance);
        }
    }
}

fn blend(pixel: &mut [u8; 4], colour: [u8; 4], alpha: u8) {
    if alpha == 0 {
        return;
    }
    let alpha = u16::from(alpha);
    for (channel, source) in pixel.iter_mut().zip(colour).take(3) {
        let mixed = (u16::from(source) * alpha + u16::from(*channel) * (255 - alpha) + 127) / 255;
        *channel = u8::try_from(mixed).unwrap_or(u8::MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CustomRow;

    /// Claude Code's status line input, cut down (see its docs, "statusline").
    const STATUS: &str = r#"{
        "model": { "id": "claude-opus-5-5", "display_name": "Opus" },
        "rate_limits": {
            "five_hour": { "used_percentage": 23.5, "resets_at": 1738425600 },
            "seven_day": { "used_percentage": 81.2, "resets_at": 1738857600 }
        },
        "workspace": { "current_dir": "/home/me/a \"quoted\" dir" },
        "tags": ["x", 2, null, true],
        "nothing": null
    }"#;

    fn claude() -> CustomConfig {
        CustomConfig {
            source: CustomSource::File("unused".to_owned()),
            label: Some("{model.display_name}".to_owned()),
            image: None,
            rows: vec![
                CustomRow {
                    bar: Some("{rate_limits.five_hour.used_percentage}".to_owned()),
                    text: Some("{rate_limits.five_hour.resets_at|left}".to_owned()),
                },
                CustomRow {
                    bar: Some("{rate_limits.seven_day.used_percentage}".to_owned()),
                    text: Some("{rate_limits.seven_day.resets_at|left}".to_owned()),
                },
            ],
            warn: Some(75),
            alert: Some(95),
            stale: Some(900),
            every: None,
        }
    }

    #[test]
    fn a_picture_sits_left_of_the_rest_or_alone_in_the_middle() {
        let red = Picture {
            width: 40,
            height: 40,
            pixels: vec![[0, 0, 255, 255]; 1_600],
        };
        let red_columns = |face: &Face| {
            let mut pixels = vec![0; 182 * 60 * 4];
            let rows = pixels.as_chunks_mut::<{ 182 * 4 }>().0;
            let rows = rows.iter_mut().map(<[u8; 182 * 4]>::as_mut_slice);
            face.draw(rows, 182, 60, FaceTint::None, None);
            let row = &pixels[30 * 182 * 4..31 * 182 * 4];
            let is_red = |x: &usize| row[x * 4..x * 4 + 3] == [0, 0, 255];
            (0..182).filter(is_red).collect::<Vec<_>>()
        };
        let mut face = Face {
            picture: Some(Arc::new(red)),
            ..Face::default()
        };
        assert_eq!(red_columns(&face), (71..111).collect::<Vec<_>>());
        face.labels = vec!["Hello".to_owned()];
        assert_eq!(red_columns(&face), (5..45).collect::<Vec<_>>());
        // Old values: neither red nor gone.
        face.dim = true;
        assert!(red_columns(&face).is_empty());
    }

    #[test]
    fn a_missing_picture_leaves_the_text_and_is_said_once() {
        let mut config = CustomConfig {
            image: Some("/nowhere/logo.png".to_owned()),
            source: CustomSource::None,
            rows: Vec::new(),
            ..claude()
        };
        config.label = Some("Logo".to_owned());
        let mut reader = Reader::default();
        let (face, news) = reader.face(&config, 0);
        assert_eq!((face.labels, face.picture), (vec!["Logo".to_owned()], None));
        assert!(news.expect("an error").contains("/nowhere/logo.png"));
        assert_eq!(reader.face(&config, 1).1, None);
        config.label = None;
        assert_eq!(reader.face(&config, 2).0.labels, ["no image"]);
    }

    #[test]
    fn a_picture_can_come_from_a_value() {
        let config = CustomConfig {
            source: CustomSource::Command("cat \"$FILE\"".to_owned()),
            image: Some("{icon}".to_owned()),
            label: None,
            rows: Vec::new(),
            ..claude()
        };
        let mut reader = Reader {
            last: Some(parse_data("icon=/nowhere/sun.png").unwrap()),
            read_at: Some(Instant::now()),
            ..Reader::default()
        };
        let config = CustomConfig {
            every: Some(60),
            ..config
        };
        let news = reader.face(&config, 0).1;
        assert!(news.expect("an error").contains("/nowhere/sun.png"));
        assert_eq!(reader.face(&config, 0).1, None, "said once");
        reader.last = Some(parse_data("icon=/nowhere/moon.png").unwrap());
        let news = reader.face(&config, 0).1;
        assert!(news.expect("another").contains("/nowhere/moon.png"));
        // Without the value, there's nothing to look for.
        reader.last = Some(parse_data("other=1").unwrap());
        let (face, news) = reader.face(&config, 0);
        assert_eq!((face.labels, news), (vec!["no image".to_owned()], None));
    }

    #[test]
    fn json_is_flattened_with_dots() {
        let data = parse_data(STATUS).unwrap();
        assert_eq!(data["model.display_name"], "Opus");
        assert_eq!(data["rate_limits.five_hour.used_percentage"], "23.5");
        assert_eq!(data["workspace.current_dir"], "/home/me/a \"quoted\" dir");
        assert_eq!(data["tags.0"], "x");
        assert_eq!(data["tags.1"], "2");
        assert_eq!(data["tags.3"], "true");
        assert!(!data.contains_key("tags.2") && !data.contains_key("nothing"));
    }

    #[test]
    fn broken_json_is_refused_and_lines_are_read() {
        assert_eq!(parse_data(&STATUS[..STATUS.len() / 2]), None);
        assert_eq!(parse_data("{\"a\": 1} trailing"), None);
        assert_eq!(parse_data(&"[".repeat(100).replace('[', "{\"a\":")), None);
        assert_eq!(
            parse_data("{\"s\": \"\\u00e9\\ud83d\\ude00\"}").unwrap()["s"],
            "é😀"
        );
        let data = parse_data("# comment\nmodel=Opus 5.5\nweek: 81\nurl = http://x:1\n").unwrap();
        assert_eq!(data["model"], "Opus 5.5");
        assert_eq!(data["week"], "81");
        assert_eq!(data["url"], "http://x:1");
    }

    #[test]
    fn templates_fill_in_and_name_what_is_missing() {
        let data = parse_data(STATUS).unwrap();
        let mut missing = Vec::new();
        let at = 1_738_425_600 - 3 * 3600 - 5 * 60;
        assert_eq!(
            fill(
                "{model.display_name} · {rate_limits.five_hour.used_percentage|round}% · {rate_limits.five_hour.resets_at|left}",
                &data,
                at,
                &mut missing
            ),
            "Opus · 24% · 3h 5m"
        );
        assert!(missing.is_empty());
        assert_eq!(
            fill("{nope} and {model.id|bogus}", &data, at, &mut missing),
            "-- and --"
        );
        assert_eq!(missing, ["nope", "model.id"]);
        assert_eq!(
            fill("no {placeholder", &data, at, &mut missing),
            "no {placeholder"
        );
    }

    #[test]
    fn filters_chain_from_what_remains_to_what_is_used() {
        let data = parse_data("{\"q\": {\"gemini-weekly\": {\"left\": 0.9378}}}").unwrap();
        let mut missing = Vec::new();
        let used = "{q.gemini-weekly.left|percent|invert|round}%";
        assert_eq!(fill(used, &data, 0, &mut missing), "6%");
        assert!(missing.is_empty());
    }

    #[test]
    fn a_slow_source_is_read_only_when_due() {
        let file = std::env::temp_dir().join(format!("fnstrip-every-{}", std::process::id()));
        let mut config = claude();
        config.source = CustomSource::Command(format!("echo x >> '{0}'; echo a=1", file.display()));
        config.every = Some(3600);
        let mut reader = Reader::default();
        for _ in 0..3 {
            let (face, news) = reader.face(&config, 0);
            assert!(!face.dim && news.is_none());
        }
        let runs = fs::read_to_string(&file).unwrap();
        fs::remove_file(&file).unwrap();
        assert_eq!(runs, "x\n");
    }

    #[test]
    fn times_left_read_numbers_and_iso_times() {
        assert_eq!(moment("2026-12-21T19:40:00Z"), Some(1_797_882_000));
        assert_eq!(moment("2026-12-21T20:40:00+01:00"), Some(1_797_882_000));
        assert_eq!(moment("2026-12-21 19:40:00.5"), Some(1_797_882_000));
        assert_eq!(moment("1797882000"), Some(1_797_882_000));
        assert_eq!(moment("1797882000123"), Some(1_797_882_000), "milliseconds");
        assert_eq!(moment("tomorrow"), None);
        assert_eq!(moment("9223372036854775807-01-01T00:00:00Z"), None);
        assert_eq!(time_left(0), "now");
        assert_eq!(time_left(30), "<1m");
        assert_eq!(time_left(45 * 60), "45m");
        assert_eq!(time_left(3 * 3600 + 5 * 60), "3h 5m");
        assert_eq!(time_left(2 * 86_400 + 4 * 3600), "2d 4h");
    }

    #[test]
    fn bars_take_their_tone_from_the_thresholds() {
        let data = parse_data(STATUS).unwrap();
        let face = Face::new(&claude(), &data, false, 1_738_400_000, &mut Vec::new());
        assert_eq!(face.labels, ["Opus"]);
        assert_eq!(face.rows[0].bar, Some(Some(23.5)));
        assert_eq!(face.rows[0].tone, Tone::Normal);
        assert_eq!(face.rows[1].tone, Tone::Warn);
        let mut full = data.clone();
        full.insert(
            "rate_limits.five_hour.used_percentage".to_owned(),
            "120".to_owned(),
        );
        let face = Face::new(&claude(), &full, false, 0, &mut Vec::new());
        assert_eq!(
            (face.rows[0].bar, face.rows[0].tone),
            (Some(Some(100.0)), Tone::Alert)
        );
        // A window that's gone (its reset passed): an empty bar with dashes.
        let mut missing = Vec::new();
        let face = Face::new(&claude(), &Data::new(), false, 0, &mut missing);
        assert_eq!(face.rows[0].bar, Some(None));
        assert_eq!(face.rows[0].text, "--");
        assert_eq!(missing.len(), 5);
    }

    #[test]
    fn faces_draw_at_any_size_without_panicking() {
        let data = parse_data(STATUS).unwrap();
        let mut configs = vec![claude()];
        let mut text_only = claude();
        text_only.rows = vec![CustomRow {
            bar: None,
            text: Some("a long line of text, longer than the plate".to_owned()),
        }];
        text_only.label = Some("Two words\nthree".to_owned());
        configs.push(text_only);
        let mut label_only = claude();
        label_only.rows.clear();
        configs.push(label_only);
        for config in &configs {
            for dim in [false, true] {
                let face = Face::new(config, &data, dim, 0, &mut Vec::new());
                for (width, height) in [(182, 60), (364, 120), (10, 4), (0, 0)] {
                    let mut pixels = vec![0; width * height * 4];
                    face.draw(
                        pixels.chunks_exact_mut((width * 4).max(1)),
                        width,
                        height,
                        FaceTint::Grey,
                        dim.then_some([1, 2, 3, 0]),
                    );
                }
            }
        }
    }

    #[test]
    fn a_long_label_wraps_at_a_space() {
        let face = Face {
            labels: vec!["Sonnet 5.6 (1M context)".to_owned()],
            ..Face::default()
        };
        assert_eq!(face.label_lines(130), ["Sonnet 5.6", "(1M context)"]);
        assert_eq!(face.label_lines(70), ["Sonnet", "5.6 (1M context)"]);
        assert_eq!(face.label_lines(5), ["Sonnet", "5.6 (1M context)"]);
        assert_eq!(face.label_lines(10_000), ["Sonnet 5.6 (1M context)"]);
    }

    #[test]
    fn a_tight_bar_drops_the_smaller_unit() {
        let wide = TEXT.width("3h 5m");
        assert_eq!(fit_words("3h 5m", wide), "3h 5m");
        assert_eq!(fit_words("3h 5m", wide - 1), "3h");
        assert_eq!(fit_words("3h 5m", 0), TEXT.fit("3h 5m", 0));
    }

    #[test]
    fn paths_expand_home_and_variables() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(expand_path("~/x"), PathBuf::from(format!("{home}/x")));
        assert_eq!(expand_path("$HOME/y"), PathBuf::from(format!("{home}/y")));
        assert_eq!(expand_path("${HOME}z"), PathBuf::from(format!("{home}z")));
        assert_eq!(
            expand_path("/a/$NO_SUCH_VARIABLE_FNSTRIP/b"),
            PathBuf::from("/a//b")
        );
    }

    #[test]
    fn a_failed_read_keeps_the_last_values_greyed() {
        let directory = std::env::temp_dir().join(format!("fnstrip-custom-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let file = directory.join("status.json");
        fs::write(&file, STATUS).unwrap();
        let mut config = claude();
        config.source = CustomSource::File(file.display().to_string());
        let mut reader = Reader::default();
        let (face, news) = reader.face(&config, 0);
        assert!(!face.dim && news.is_none());
        assert_eq!(face.labels, ["Opus"]);
        fs::write(&file, "{ \"half\": ").unwrap();
        let (face, news) = reader.face(&config, 0);
        assert!(
            face.dim,
            "a half-written file shows the last values, greyed"
        );
        assert_eq!(face.labels, ["Opus"]);
        assert!(news.unwrap().contains("not valid JSON"));
        assert!(
            reader.face(&config, 0).1.is_none(),
            "the same error is logged once"
        );
        fs::write(&file, STATUS).unwrap();
        let (face, news) = reader.face(&config, 0);
        assert!(!face.dim);
        assert_eq!(news.as_deref(), Some("reading it again"));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn commands_give_their_output_or_say_why_not() {
        assert_eq!(run_command("printf 'a=1'", None).unwrap(), "a=1");
        assert!(run_command("exit 3", None).unwrap_err().contains("failed"));
        let started = Instant::now();
        assert!(run_command("sleep 5", None).unwrap_err().contains("longer"));
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn a_stopped_command_leaves_nothing_running() {
        let file = std::env::temp_dir().join(format!("fnstrip-group-{}", std::process::id()));
        let command = format!("sleep 30 & echo $! > '{}'; wait", file.display());
        assert!(run_command(&command, None).unwrap_err().contains("longer"));
        let started = fs::read_to_string(&file).unwrap();
        fs::remove_file(&file).unwrap();
        // Gone, or a zombie its new parent hasn't collected yet. On a busy machine a killed
        // process takes a moment to go.
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let state = fs::read_to_string(format!("/proc/{}/stat", started.trim()));
            if state.as_deref().unwrap_or(") Z").contains(") Z") {
                break;
            }
            assert!(Instant::now() < deadline, "still running: {state:?}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_pipe_or_folder_as_the_source_is_refused() {
        let reading = read(&CustomSource::File("/proc".to_owned()), None);
        assert!(reading.data.unwrap_err().contains("not a file"));
    }

    #[test]
    fn a_face_describes_itself() {
        let data = parse_data(STATUS).unwrap();
        let at = 1_738_425_600 - 3 * 3600 - 5 * 60;
        let face = Face::new(&claude(), &data, false, at, &mut Vec::new());
        assert_eq!(face.describe(), "Opus; 24% 3h 5m; 81% 5d 3h");
    }
}
