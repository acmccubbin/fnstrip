//! The bar's version of Omarchy's screensaver: the same text (the user's own, if they changed
//! it) under the same effects, by the same program, `ttfx`. It writes a terminal's text and
//! colours, which are drawn here with a few pixels a character. So there are no effects to
//! keep up with Omarchy's.

use std::io::{BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PROGRAM: &str = "ttfx";
/// As fast as on the screen; the bar shows about every other frame.
const FRAME_RATE: u32 = 60;
/// Those that look good on the bar, each at the speed that suits its width: all of `ttfx` 0.5.1's
/// were tried on one.
const CHOICE: [&str; 28] = [
    "beams:2",
    "binarypath:4",
    "blackhole:4",
    "bubbles:5",
    "burn:2",
    "colorshift",
    "decrypt:3",
    "expand:2",
    "fireworks:2",
    "highlight",
    "laseretch:5",
    "matrix:3",
    "orbittingvolley:2",
    "overflow",
    "rain:3",
    "randomsequence",
    "rings:3",
    "scattered:2",
    "slide",
    "smoke",
    "spotlights:3",
    "spray:2",
    "swarm:5",
    "sweep",
    "thunderstorm",
    "vhstape",
    "waves",
    "wipe",
];
/// This many effects in a row that show nothing mean that none will.
const MAX_EMPTY: u32 = 3;
/// How long the text stays at the end of an effect.
const REST: Duration = Duration::from_secs(2);
/// Between copies of the text, in characters.
const GAP: usize = 12;
/// More lines than this don't fit the bar's height.
const MAX_LINES: usize = 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Cell {
    character: char,
    /// Blue, green, red, as the bar has them.
    colour: [u8; 3],
}

const BLANK: Cell = Cell {
    character: ' ',
    colour: [0; 3],
};

#[derive(Default)]
struct State {
    frame: Vec<Cell>,
    child: Option<Child>,
    closed: bool,
    /// It can't be shown: there's no `ttfx`, or it doesn't do what's expected.
    failed: bool,
}

/// The text, and the effects while they run. Dropped, they end.
pub(super) struct Effects {
    state: Arc<Mutex<State>>,
    columns: usize,
    /// A character's size in pixels.
    cell: (usize, usize),
    top: usize,
}

impl Drop for Effects {
    fn drop(&mut self) {
        let mut state = lock(&self.state);
        state.closed = true;
        if let Some(child) = &mut state.child {
            let _ = child.kill();
        }
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Omarchy's text for its screensaver.
fn text() -> Option<String> {
    let path =
        PathBuf::from(std::env::var_os("HOME")?).join(".config/omarchy/branding/screensaver.txt");
    std::fs::read_to_string(path)
        .ok()
        .filter(|text| !text.trim().is_empty())
}

/// Whether the program can be run.
fn installed() -> bool {
    Command::new(PROGRAM)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Whether there's such an effect (`rain`, or `rain:3`).
pub(crate) fn knows(effect: &str) -> bool {
    let name = effect.split(':').next().unwrap_or_default();
    Command::new(PROGRAM)
        .arg("--help")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|help| {
            String::from_utf8_lossy(&help.stdout)
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| word == name)
        })
}

/// Whether there's all it takes to show them.
pub(crate) fn available() -> bool {
    text().is_some() && installed()
}

impl Effects {
    /// None if there's nothing to show.
    pub(super) fn start(width: usize, height: usize, only: &[String]) -> Option<Self> {
        let (text, lines) = across(&text()?, width, height)?;
        let cell = cell(height, lines);
        let columns = width / cell.0;
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        let only = only.to_vec();
        thread::Builder::new()
            .name("fnstrip-effects".into())
            .spawn(move || {
                let mut empty = 0;
                while let Some(frames) = run(&shared, &text, choose(&only), (columns, lines)) {
                    if frames == 0 {
                        // This `ttfx` may not have that one.
                        empty += 1;
                        if empty == MAX_EMPTY {
                            lock(&shared).failed = true;
                            return;
                        }
                        continue;
                    }
                    empty = 0;
                    thread::sleep(REST);
                }
            })
            .ok()?;
        Some(Self {
            state,
            columns,
            cell,
            top: (height - lines * cell.1) / 2,
        })
    }

    /// False if it can't be shown.
    pub(super) fn draw(&self, pixels: &mut [u8], stride: usize) -> bool {
        let state = lock(&self.state);
        if state.failed {
            return false;
        }
        pixels.fill(0);
        for (index, cell) in state.frame.iter().enumerate() {
            let left = index % self.columns * self.cell.0;
            let top = self.top + index / self.columns * self.cell.1;
            draw_cell(pixels, stride, (left, top), self.cell, *cell);
        }
        true
    }
}

/// The size of a character, about twice as tall as it's wide.
fn cell(height: usize, lines: usize) -> (usize, usize) {
    let tall = (height / lines).max(2);
    ((tall / 2).max(1), tall)
}

/// The text side by side as often as it fits the bar, and its number of lines.
fn across(text: &str, width: usize, height: usize) -> Option<(String, usize)> {
    let lines: Vec<&str> = text.trim_end().lines().map(str::trim_end).collect();
    let lines = &lines[lines.iter().position(|line| !line.is_empty())?..];
    if lines.len() > MAX_LINES.min(height / 2) {
        return None;
    }
    let long = lines.iter().map(|line| line.chars().count()).max()?;
    let columns = width / cell(height, lines.len()).0;
    let copies = ((columns + GAP) / (long + GAP)).max(1);
    let repeated: Vec<String> = lines
        .iter()
        .map(|line| {
            let one = format!("{line:<0$}", long + GAP);
            one.repeat(copies).trim_end().to_owned()
        })
        .collect();
    Some((repeated.join("\n"), lines.len()))
}

/// Which effect is next, as arguments, and its speed in percent of that on the screen: any
/// of the names, such as `rain` or `rain:3`.
fn choose(only: &[String]) -> (Vec<&str>, u32) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.subsec_micros());
    let pick = nanos as usize;
    let one = if only.is_empty() {
        CHOICE[pick % CHOICE.len()]
    } else {
        &only[pick % only.len()]
    };
    let (name, speed) = one.split_once(':').unwrap_or((one, "1"));
    let speed = crate::config::saver_speed(speed).unwrap_or(100);
    (vec!["--random-effect", "--include-effects", name], speed)
}

/// Runs one effect to its end. The number of frames it gave; None once closed.
fn run(
    shared: &Mutex<State>,
    text: &str,
    (choice, speed): (Vec<&str>, u32),
    (columns, lines): (usize, usize),
) -> Option<usize> {
    let child = Command::new(PROGRAM)
        .arg("--ignore-terminal-dimensions")
        .args(["--anchor-text", "c"])
        .args(["--frame-rate", &(FRAME_RATE * speed / 100).to_string()])
        .args(["--canvas-width", &columns.to_string()])
        .args(["--canvas-height", &lines.to_string()])
        .args(choice)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => {
            eprintln!("fnstrip: screensaver: can't run {PROGRAM}: {error}");
            return Some(0);
        }
    };
    let (input, output) = (child.stdin.take(), child.stdout.take());
    {
        let mut state = lock(shared);
        if state.closed {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        state.child = Some(child);
    }
    if let Some(mut input) = input {
        let _ = input.write_all(text.as_bytes());
    }
    let mut frames = 0;
    if let Some(output) = output {
        read_frames(output, columns, lines, |frame| {
            frames += 1;
            lock(shared).frame.clone_from(frame);
        });
    }
    let child = lock(shared).child.take();
    if let Some(mut child) = child {
        // It has closed its output, so it's ending, unless something's wrong.
        let _ = child.kill();
        let _ = child.wait();
    }
    (!lock(shared).closed).then_some(frames)
}

/// Follows what a terminal would show. `ttfx` writes each frame whole, from the top line, and
/// then moves the cursor back up.
fn read_frames(output: impl Read, columns: usize, lines: usize, mut show: impl FnMut(&Vec<Cell>)) {
    let mut frame = vec![BLANK; columns * lines];
    let (mut column, mut line) = (0, 0);
    let mut colour = [255; 3];
    let mut characters = Characters(BufReader::with_capacity(64 * 1_024, output));
    let mut drawn = false;
    while let Some(character) = characters.next() {
        match character {
            '\x1b' => {
                if characters.next() != Some('[') {
                    continue;
                }
                let mut arguments = String::new();
                let end = loop {
                    match characters.next() {
                        Some(c @ ('0'..='9' | ';' | '?')) if arguments.len() < 64 => {
                            arguments.push(c);
                        }
                        Some(c) => break c,
                        None => return,
                    }
                };
                match end {
                    'm' => colour = sgr(&arguments, colour),
                    'A' => {
                        if drawn {
                            show(&frame);
                        }
                        (column, line, drawn) = (0, 0, false);
                    }
                    _ => {}
                }
            }
            '\n' => (column, line) = (0, line + 1),
            '\r' => column = 0,
            character => {
                if column < columns && line < lines {
                    frame[line * columns + column] = Cell { character, colour };
                    drawn = true;
                }
                column += 1;
            }
        }
    }
    if drawn {
        show(&frame);
    }
}

/// A 24-bit text colour, or the plain one.
fn sgr(arguments: &str, colour: [u8; 3]) -> [u8; 3] {
    let mut numbers = arguments.split(';').map(|n| n.parse::<u8>().unwrap_or(0));
    match (numbers.next(), numbers.next()) {
        (Some(38), Some(2)) => {
            let mut next = || numbers.next().unwrap_or(0);
            let (red, green, blue) = (next(), next(), next());
            [blue, green, red]
        }
        (Some(0), None) => [255; 3],
        _ => colour,
    }
}

/// UTF-8, a character at a time.
struct Characters<R>(BufReader<R>);

impl<R: Read> Characters<R> {
    fn byte(&mut self) -> Option<u8> {
        let mut byte = [0];
        self.0.read_exact(&mut byte).ok()?;
        Some(byte[0])
    }

    fn next(&mut self) -> Option<char> {
        let first = self.byte()?;
        let more = match first {
            0..=0x7f => return Some(char::from(first)),
            0xc0..=0xdf => 1,
            0xe0..=0xef => 2,
            0xf0..=0xf7 => 3,
            _ => return Some('?'),
        };
        let mut bytes = [first, 0, 0, 0];
        for byte in &mut bytes[1..=more] {
            *byte = self.byte()?;
        }
        std::str::from_utf8(&bytes[..=more])
            .ok()
            .and_then(|text| text.chars().next())
            .or(Some('?'))
    }
}

/// Blocks as they are. Of anything else, too small to read, just the look of it.
fn draw_cell(
    pixels: &mut [u8],
    stride: usize,
    (left, top): (usize, usize),
    (wide, tall): (usize, usize),
    Cell { character, colour }: Cell,
) {
    let covers = |x: usize, y: usize| match character {
        ' ' => false,
        '█' | '▓' | '▒' | '░' => true,
        '▀' => y < tall / 2,
        '▄' => y >= tall / 2,
        '▌' => x < wide.div_ceil(2),
        '▐' => x >= wide / 2,
        '|' | '│' | '╎' => x == wide / 2,
        '-' | '─' | '_' => y == tall / 2,
        '.' | ',' | '\'' | '·' | '`' => x == wide / 2 && y / 2 == tall / 4,
        'o' | '*' | '+' | '•' => y >= tall / 4 && y < tall - tall / 4,
        // Three by five dots, some of them lit, different for each character.
        other => {
            let dot = (y * 5 / tall.max(1)) * 3 + x * 3 / wide.max(1);
            y + 1 < tall && (u32::from(other).wrapping_mul(0x9E37_79B1) >> 9) >> dot & 1 == 1
        }
    };
    if character == ' ' {
        return;
    }
    let colour = colour.map(|value| match character {
        '▓' => value / 4 * 3,
        '▒' => value / 2,
        '░' => value / 4,
        _ => value,
    });
    for y in 0..tall {
        for x in 0..wide {
            let at = (top + y) * stride + (left + x) * 4;
            if covers(x, y)
                && let Some(pixel) = pixels.get_mut(at..at + 3)
            {
                pixel.copy_from_slice(&colour);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_is_repeated_across_the_bar() {
        let (text, lines) = across("\n█ █\n ▀\n\n", 100, 60).unwrap();
        assert_eq!(lines, 2);
        assert_eq!(cell(60, 2), (15, 30));
        assert_eq!(text, "█ █\n ▀");
        let (text, _) = across("ab\nc", 15 * 16, 60).unwrap();
        assert_eq!(text, "ab            ab\nc             c");
        assert!(across(" \n", 100, 60).is_none());
        assert!(across(&"x\n".repeat(21), 100, 60).is_none(), "too tall");
    }

    #[test]
    fn follows_the_frames_of_a_terminal() {
        let written = "\x1b[?25l\n\n\x1b8\x1b7\x1b[2A\x1b[38;2;1;2;3m█\x1b[0m b\n▀\
                       \x1b8\x1b7\x1b[2Axyzoverlong\n \x1b[?25h";
        let mut frames = Vec::new();
        read_frames(written.as_bytes(), 3, 2, |frame| frames.push(frame.clone()));
        assert_eq!(frames.len(), 2);
        assert_eq!(
            frames[0][0],
            Cell {
                character: '█',
                colour: [3, 2, 1]
            }
        );
        let text = |frame: &[Cell]| frame.iter().map(|c| c.character).collect::<String>();
        assert_eq!(text(&frames[0]), "█ b▀  ");
        assert_eq!(text(&frames[1]), "xyz   ");
        // Cut short, or no text at all.
        read_frames(&b"\x1b[38;2"[..], 3, 2, |_| panic!());
        read_frames(&b"\xe2\x96"[..], 3, 2, |_| panic!());
    }

    #[test]
    fn an_effect_can_have_a_speed() {
        let choice = |name: &str| {
            let only = [name.to_owned()];
            let (arguments, speed) = choose(&only);
            (arguments.last().map(|name| (*name).to_owned()), speed)
        };
        assert_eq!(choice("rain"), (Some("rain".into()), 100));
        assert_eq!(choice("rain:3"), (Some("rain".into()), 300));
        assert_eq!(choice("rain:0.5"), (Some("rain".into()), 50));
        let (arguments, speed) = choose(&[]);
        assert!(
            CHOICE
                .iter()
                .any(|one| one.split(':').next() == arguments.last().copied())
        );
        assert!((100..=800).contains(&speed));
    }

    #[test]
    fn half_blocks_fill_half() {
        let mut pixels = vec![0; 3 * 6 * 4];
        let cell = Cell {
            character: '▄',
            colour: [9; 3],
        };
        draw_cell(&mut pixels, 12, (0, 0), (3, 6), cell);
        assert!(pixels[..36].iter().all(|byte| *byte == 0));
        assert!(
            pixels[36..]
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[..3] == [9; 3])
        );
    }

    /// `SAVER_FRAMES=file cargo test effects::tests::picture -- --ignored`: 24 frames of 2170 by
    /// 60 pixels, one second apart.
    #[test]
    #[ignore = "writes pictures"]
    fn picture() {
        let effects = Effects::start(2_170, 60, &[]).unwrap();
        let mut frames = Vec::new();
        let mut pixels = vec![0; 2_170 * 60 * 4];
        for _ in 0..24 {
            thread::sleep(Duration::from_secs(1));
            assert!(effects.draw(&mut pixels, 2_170 * 4));
            frames.extend_from_slice(&pixels);
        }
        std::fs::write(std::env::var_os("SAVER_FRAMES").unwrap(), frames).unwrap();
    }
}
