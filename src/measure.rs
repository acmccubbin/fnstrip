//! `fnstrip --measure`: what the bar costs, as it is and with a screensaver. The command asks
//! the running renderer to play one, by a file in `$XDG_RUNTIME_DIR`, and the renderer counts
//! its frames meanwhile, and answers in another. The CPU time is the kernel's (`/proc`).
//!
//! The request names the command's process: once that's gone, the bar is itself again, however
//! the command ended.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use crate::bar_saver::{Look, effects};
use crate::config::{Config, SaverArt};
use crate::instance;
use crate::saver_choice::{self, Choice};

const SECONDS: u64 = 10;
const MOST_SECONDS: u64 = 3_600;
/// Before counting: the bar has to notice, and an effect to start.
const SETTLES: Duration = Duration::from_millis(1_500);
/// The kernel counts CPU time in these, on every PC.
const TICKS_PER_SECOND: f64 = 100.0;
const HARDWARE_SERVICE: &str = "t1-touchbar-hw";

fn file(name: &str) -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(name))
}

fn request_file() -> Option<PathBuf> {
    file("fnstrip-measure")
}

fn answer_file() -> Option<PathBuf> {
    file("fnstrip-measured")
}

/// Whole or not at all, as the other side may be reading.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    let new = path.with_extension("new");
    fs::write(&new, text)?;
    fs::rename(new, path)
}

// ---- The renderer's side -------------------------------------------------------------------

/// What a running `fnstrip --measure` asks for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Request {
    /// Its process, and which of its measurements.
    id: String,
    /// The screensaver to play; none: the bar as it is.
    pub(crate) words: Option<String>,
}

pub(crate) fn request() -> Option<Request> {
    let path = request_file()?;
    let request = parse_request(&fs::read_to_string(&path).ok()?)?;
    let process = request.id.split(' ').next()?;
    if !Path::new("/proc").join(process).exists() {
        remove_files();
        return None;
    }
    Some(request)
}

fn parse_request(text: &str) -> Option<Request> {
    let (id, words) = text.split_once('\n')?;
    id.split(' ').next()?.parse::<u32>().ok()?;
    let words = words.trim();
    Some(Request {
        id: id.to_owned(),
        words: (!words.is_empty()).then(|| words.to_owned()),
    })
}

/// The frames of one measurement.
pub(crate) struct Frames {
    id: String,
    since: Instant,
    sent: u32,
    lost: u32,
    drawing: Duration,
    /// When a frame last got through, and the longest wait for one.
    last: Instant,
    longest: Duration,
    /// How often it was looked at, and how often the screensaver showed then.
    looks: u32,
    showed: u32,
}

impl Frames {
    fn new(id: String) -> Self {
        let now = Instant::now();
        Self {
            id,
            since: now,
            sent: 0,
            lost: 0,
            drawing: Duration::ZERO,
            last: now,
            longest: Duration::ZERO,
            looks: 0,
            showed: 0,
        }
    }

    pub(crate) fn drew(&mut self, took: Duration) {
        self.drawing += took;
    }

    pub(crate) fn sent(&mut self, lost: bool) {
        self.sent += 1;
        if lost {
            self.lost += 1;
        } else {
            self.longest = self.longest.max(self.last.elapsed());
            self.last = Instant::now();
        }
    }

    /// Says how far it is; starts afresh for a new request.
    pub(crate) fn follow(counted: &mut Option<Self>, request: Option<&Request>, showing: bool) {
        let Some(request) = request else {
            *counted = None;
            return;
        };
        if counted
            .as_ref()
            .is_none_or(|frames| frames.id != request.id)
        {
            *counted = Some(Self::new(request.id.clone()));
        }
        if let (Some(frames), Some(path)) = (counted, answer_file()) {
            frames.looks += 1;
            frames.showed += u32::from(showing);
            let _ = write(&path, &frames.answer());
        }
    }

    fn answer(&self) -> String {
        format!(
            "{}\n{} {} {} {} {} {} {}\n",
            self.id,
            self.since.elapsed().as_millis(),
            self.sent,
            self.lost,
            self.drawing.as_micros(),
            self.longest.max(self.last.elapsed()).as_millis(),
            self.looks,
            self.showed
        )
    }
}

// ---- The command's side --------------------------------------------------------------------

/// What the renderer counted.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Counted {
    seconds: f64,
    sent: f64,
    lost: f64,
    drawing_ms: f64,
    longest_ms: f64,
    /// For how much of the time the screensaver showed, 0 to 1.
    showed: f64,
}

fn parse_answer(text: &str, id: &str) -> Option<Counted> {
    let (whose, numbers) = text.split_once('\n')?;
    if whose != id {
        return None;
    }
    let numbers: Vec<f64> = numbers
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let [ms, sent, lost, drawing, longest, looks, showed] = numbers[..] else {
        return None;
    };
    Some(Counted {
        seconds: ms / 1_000.0,
        sent,
        lost,
        drawing_ms: drawing / 1_000.0,
        longest_ms: longest,
        showed: showed / looks.max(1.0),
    })
}

/// CPU time so far, in ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Cpu {
    fnstrip: f64,
    /// What it runs: effects, commands, sound capture.
    programs: f64,
    hardware: f64,
}

/// From a `/proc/PID/stat`: the parent, its own time, and that of the children it's done with.
fn parse_stat(stat: &str) -> Option<(u32, f64, f64)> {
    // The name, in brackets, can hold anything.
    let fields: Vec<&str> = stat.rsplit_once(") ")?.1.split(' ').collect();
    let number = |index: usize| fields.get(index)?.parse::<f64>().ok();
    Some((
        fields.get(1)?.parse().ok()?,
        number(11)? + number(12)?,
        number(13)? + number(14)?,
    ))
}

fn cpu(renderer: u32) -> Cpu {
    let mut cpu = Cpu::default();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(process) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(text) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some((parent, own, children)) = parse_stat(&text) else {
            continue;
        };
        if process == renderer {
            cpu.fnstrip = own;
            cpu.programs += children;
        } else if parent == renderer {
            cpu.programs += own + children;
        } else if text.contains(&format!("({HARDWARE_SERVICE})")) {
            cpu.hardware += own;
        }
    }
    cpu
}

fn memory_mb(renderer: u32) -> Option<f64> {
    let status = fs::read_to_string(format!("/proc/{renderer}/status")).ok()?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    let kb: f64 = line.split_whitespace().next()?.parse().ok()?;
    Some(kb / 1_024.0)
}

#[derive(Debug, PartialEq)]
struct Wanted {
    seconds: u64,
    /// As words of the config; the bar as it is comes before them.
    looks: Vec<String>,
}

fn parse_arguments(
    arguments: &[String],
    mine: &str,
    is_effect: impl Fn(&str) -> bool,
) -> Result<Wanted, String> {
    let mut seconds = SECONDS;
    let mut looks = Vec::new();
    for argument in arguments {
        let number = argument.strip_suffix('s').unwrap_or(argument);
        if let Ok(given) = number.parse::<u64>() {
            if !(2..=MOST_SECONDS).contains(&given) {
                return Err(format!("from 2 to {MOST_SECONDS} seconds, not {given}"));
            }
            seconds = given;
        } else if argument == "all" {
            let arts = SaverArt::ALL.into_iter();
            looks.extend(
                arts.filter(|art| *art != SaverArt::Omarchy || effects::available())
                    .map(|art| art.name().to_owned()),
            );
        } else {
            if argument.trim().is_empty() {
                return Err("an empty screensaver".to_owned());
            }
            if let Some(unknown) = Look::tried(argument)
                .effects
                .iter()
                .find(|effect| !is_effect(effect))
            {
                return Err(format!(
                    "\"{unknown}\" is no screensaver, colours or effect; try plasma, \
                     \"fire:2 ocean\" or \"rain:3 beams\""
                ));
            }
            looks.push(argument.clone());
        }
    }
    if looks.is_empty() {
        looks.push(mine.to_owned());
    }
    Ok(Wanted { seconds, looks })
}

/// `fnstrip --measure [SECONDS] [SCREENSAVER]...`
pub fn run(arguments: &[String]) -> ExitCode {
    let config = Config::load_quietly();
    let choice = saver_choice::path()
        .and_then(|path| Choice::made_on_the_bar(&config, &path))
        .unwrap_or_else(|| Choice::of(&config));
    let wanted = match parse_arguments(arguments, &choice.look.words(), effects::knows) {
        Ok(wanted) => wanted,
        Err(error) => {
            eprintln!("fnstrip: --measure: {error}; see fnstrip --help");
            return ExitCode::from(2);
        }
    };
    let Some(renderer) = instance::holder().map(|holder| holder.pid) else {
        eprintln!(
            "fnstrip: the bar isn't running, so there's nothing to measure (fnstrip --check says why)"
        );
        return ExitCode::FAILURE;
    };
    let count = wanted.looks.len() as u64 + 1;
    println!(
        "Measuring the bar for {} seconds as it is, and with {}: about {} seconds in all.\n\
         Leave it alone meanwhile: a touch or Fn ends a screensaver. Ctrl-C stops this.\n",
        wanted.seconds,
        match &wanted.looks[..] {
            [one] => one.clone(),
            many => format!("each of {} screensavers", many.len()),
        },
        count * (wanted.seconds + SETTLES.as_secs() + 1)
    );
    println!("{}", heading());
    let looks = std::iter::once(None).chain(wanted.looks.iter().map(Some));
    let mut interrupted = false;
    for (index, look) in looks.enumerate() {
        match measure(renderer, index, look.map(String::as_str), wanted.seconds) {
            Ok((cpu, counted)) => {
                interrupted |= look.is_some() && counted.showed < 0.9;
                println!("{}", row(look.map(String::as_str), cpu, counted));
            }
            Err(error) => {
                eprintln!("fnstrip: {error}");
                remove_files();
                return ExitCode::FAILURE;
            }
        }
    }
    remove_files();
    let memory = memory_mb(renderer).map_or_else(String::new, |mb| {
        format!(" fnstrip has {mb:.0} MB of memory now.")
    });
    println!("\n{EXPLAINED}{memory}");
    if interrupted {
        println!(
            "\n* The screensaver didn't show all the time: the bar was touched, locked or dark, or a \
             Touch ID prompt was up. Measure that one again."
        );
    }
    ExitCode::SUCCESS
}

const EXPLAINED: &str = "\
CPU is in percent of one core: all of it, then fnstrip's own, that of the programs it runs (an\n\
effect of Omarchy's, your commands) and that of T1Bridge's service, which sends the pictures.\n\
Pictures are those that got through in a second. A screensaver aims for 30; the bar as it is\n\
only sends what changes. Lost ones never reached the panel, and are sent again; a few now and\n\
then are normal. Longest is the longest the bar stood still. Drawing is the time that fnstrip\n\
takes for one picture.";

fn remove_files() {
    for path in [request_file(), answer_file()].into_iter().flatten() {
        let _ = fs::remove_file(path);
    }
}

fn measure(
    renderer: u32,
    index: usize,
    look: Option<&str>,
    seconds: u64,
) -> Result<(Cpu, Counted), String> {
    let (Some(request), Some(answer)) = (request_file(), answer_file()) else {
        return Err("no XDG_RUNTIME_DIR, so no way to reach the bar".to_owned());
    };
    let ask = |part: &str| {
        let id = format!("{} {index}{part}", std::process::id());
        write(&request, &format!("{id}\n{}\n", look.unwrap_or_default()))
            .map(|()| id)
            .map_err(|error| format!("{}: {error}", request.display()))
    };
    let read = |id: &str| parse_answer(&fs::read_to_string(&answer).ok()?, id);
    // Once to start it, and once it runs, to count.
    let id = ask("a")?;
    thread::sleep(SETTLES);
    if read(&id).is_none() {
        return Err(
            "the bar doesn't answer: it may run an older fnstrip (fnstrip --restart runs the \
             installed one)"
                .to_owned(),
        );
    }
    let id = ask("b")?;
    let (started, before) = (Instant::now(), cpu(renderer));
    thread::sleep(Duration::from_secs(seconds));
    let (after, took) = (cpu(renderer), started.elapsed().as_secs_f64());
    let counted = read(&id).ok_or("the bar stopped, or restarted, meanwhile")?;
    let percent =
        |before: f64, after: f64| ((after - before) / TICKS_PER_SECOND / took * 100.0).max(0.0);
    Ok((
        Cpu {
            fnstrip: percent(before.fnstrip, after.fnstrip),
            programs: percent(before.programs, after.programs),
            hardware: percent(before.hardware, after.hardware),
        },
        counted,
    ))
}

const NAME_WIDTH: usize = 26;

fn heading() -> String {
    format!(
        "{:NAME_WIDTH$} {:>6} {:>8} {:>9} {:>9} {:>10} {:>5} {:>8} {:>8}",
        "", "CPU", "fnstrip", "programs", "T1Bridge", "pictures", "lost", "longest", "drawing"
    )
}

fn row(look: Option<&str>, cpu: Cpu, counted: Counted) -> String {
    let mut name = look.unwrap_or("the bar as it is").to_owned();
    if look.is_some() && counted.showed < 0.9 {
        name.push_str(" *");
    }
    let mut row = format!(
        "{name:NAME_WIDTH$} {:>5.1}% {:>7.1}% {:>8.1}% {:>8.1}% {:>8.1}/s {:>4.0}%",
        cpu.fnstrip + cpu.programs + cpu.hardware,
        cpu.fnstrip,
        cpu.programs,
        cpu.hardware,
        (counted.sent - counted.lost) / counted.seconds.max(0.001),
        counted.lost / counted.sent.max(1.0) * 100.0,
    );
    if look.is_some() {
        let _ = write!(
            row,
            " {:>6.2} s {:>5.1} ms",
            counted.longest_ms / 1_000.0,
            counted.drawing_ms / counted.sent.max(1.0)
        );
    } else {
        // It stands still while nothing changes.
        let _ = write!(row, " {:>8} {:>8}", "-", "-");
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(words: &[&str]) -> Result<Wanted, String> {
        let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        parse_arguments(&words, "fire auto", |effect| effect.starts_with("rain"))
    }

    #[test]
    fn reads_seconds_and_screensavers() {
        let wanted = arguments(&[]).unwrap();
        assert_eq!(
            (wanted.seconds, &wanted.looks[..]),
            (10, &["fire auto".to_owned()][..])
        );
        let wanted = arguments(&["plasma:2 ocean", "30s", "rain:3"]).unwrap();
        assert_eq!(wanted.seconds, 30);
        assert_eq!(wanted.looks, ["plasma:2 ocean", "rain:3"]);
        assert!(arguments(&["all", "5"]).unwrap().looks.len() >= 4);
        for wrong in ["plsma", "plasma:99", "", "0", "--fast"] {
            assert!(arguments(&[wrong]).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_answer_is_read_as_its_written() {
        let request = parse_request("12 0b\nplasma ocean\n").unwrap();
        assert_eq!(request.words.as_deref(), Some("plasma ocean"));
        assert_eq!(parse_request("12 0b\n\n").unwrap().words, None);
        assert_eq!(parse_request("../x 0\n\n"), None);

        let mut frames = Frames::new(request.id);
        frames.drew(Duration::from_millis(6));
        frames.sent(false);
        frames.sent(true);
        (frames.looks, frames.showed) = (4, 2);
        let counted = parse_answer(&frames.answer(), "12 0b").unwrap();
        assert_eq!((counted.sent, counted.lost), (2.0, 1.0));
        assert_eq!((counted.drawing_ms, counted.showed), (6.0, 0.5));
        assert_eq!(parse_answer(&frames.answer(), "12 1b"), None, "another's");
    }

    #[test]
    fn reads_the_kernels_times() {
        let stat = "7 (a) b) S 3 7 7 0 -1 0 0 0 0 0 10 5 20 1 20 0 1 0 9 9 9";
        assert_eq!(parse_stat(stat), Some((3, 15.0, 21.0)));
        assert_eq!(parse_stat("7 (a"), None);
        assert!(cpu(std::process::id()).fnstrip >= 0.0);
        assert!(memory_mb(std::process::id()).is_some_and(|mb| mb > 0.5));
    }

    #[test]
    fn rows_line_up_with_the_heading() {
        let cpu = Cpu {
            fnstrip: 13.2,
            programs: 0.0,
            hardware: 3.1,
        };
        let counted = Counted {
            seconds: 10.0,
            sent: 300.0,
            lost: 9.0,
            drawing_ms: 1_200.0,
            longest_ms: 130.0,
            showed: 1.0,
        };
        for look in [None, Some("plasma:2 ocean")] {
            let row = row(look, cpu, counted);
            assert_eq!(row.chars().count(), heading().chars().count(), "{row}");
        }
        assert!(row(Some("fire"), cpu, Counted::default()).starts_with("fire *"));
    }
}
