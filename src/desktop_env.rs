//! What the desktop has set for its programs, for the commands in the config. The bar's service can
//! start before the desktop, and what a program is started with never changes. Its commands then
//! couldn't find the desktop: `hyprctl` answers nothing, and a window doesn't open. The desktop tells
//! systemd once it's up, for services that start later, and that's asked here.

use std::ffi::OsStr;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// One of these is there: so is the desktop.
const DESKTOP: [&str; 2] = ["WAYLAND_DISPLAY", "DISPLAY"];
/// These are about the shell that told systemd.
const NOT_THESE: [&str; 4] = ["_", "PWD", "OLDPWD", "SHLVL"];
/// While there's no desktop yet, it's asked at most this often.
const AGAIN: Duration = Duration::from_secs(2);
/// And once there is: the first answer can be from a desktop that was still starting.
const REFRESH: Duration = Duration::from_secs(15);
const ANSWER_WAIT: Duration = Duration::from_millis(500);

type Variables = Vec<(String, String)>;

struct Known {
    asked: Option<Instant>,
    desktop: Variables,
}

impl Known {
    fn refresh(&mut self, now: Instant, ask: impl FnOnce() -> Variables) {
        let wait = if self.desktop.is_empty() {
            AGAIN
        } else {
            REFRESH
        };
        if self
            .asked
            .is_some_and(|asked| now.duration_since(asked) < wait)
        {
            return;
        }
        self.asked = Some(now);
        let answer = ask();
        // No answer: what it said before is the best there is.
        if !answer.is_empty() {
            self.desktop = answer;
        }
    }
}

static KNOWN: Mutex<Known> = Mutex::new(Known {
    asked: None,
    desktop: Vec::new(),
});

/// Starts `command` with what the desktop has set and fnstrip doesn't have. Nothing changes if fnstrip
/// started after the desktop.
pub(crate) fn give(command: &mut Command) {
    if cfg!(test) || DESKTOP.iter().any(|name| is_set(name)) {
        return;
    }
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    known.refresh(Instant::now(), || {
        missing(&ask().unwrap_or_default(), is_set)
    });
    command.envs(known.desktop.iter().map(|(name, value)| (name, value)));
}

fn is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| value != OsStr::new(""))
}

fn ask() -> Option<String> {
    let mut child = Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut output = child.stdout.take()?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        if output.read_to_string(&mut text).is_ok() {
            let _ = sender.send(text);
        }
    });
    let text = receiver.recv_timeout(ANSWER_WAIT).ok();
    if text.is_none() {
        let _ = child.kill();
    }
    let _ = child.wait();
    text
}

/// What `text`, systemd's answer, has and fnstrip doesn't. Nothing until the desktop is there, so
/// that it's asked again.
fn missing(text: &str, has: impl Fn(&str) -> bool) -> Variables {
    let all: Variables = text.lines().filter_map(variable).collect();
    if !all.iter().any(|(name, _)| DESKTOP.contains(&name.as_str())) {
        return Vec::new();
    }
    all.into_iter()
        .filter(|(name, _)| !NOT_THESE.contains(&name.as_str()) && !has(name))
        .collect()
}

/// `NAME=value`, or `NAME=$'a value'` with anything a shell would trip over. With a backslash in it, it
/// would take a shell to read, and is left out.
fn variable(line: &str) -> Option<(String, String)> {
    let (name, value) = line.split_once('=')?;
    let value = match value.strip_prefix("$'") {
        Some(quoted) => quoted
            .strip_suffix('\'')
            .filter(|value| !value.contains('\\'))?,
        None => value,
    };
    let named = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    (named && !value.is_empty()).then(|| (name.to_owned(), value.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A button tapped before the desktop is there, while it starts, and after.
    #[test]
    fn a_command_that_comes_too_early_spoils_nothing() {
        let mut known = Known {
            asked: None,
            desktop: Vec::new(),
        };
        let start = Instant::now();
        let mut tap = |second: u64, text: &str| {
            let now = start + Duration::from_secs(second);
            known.refresh(now, || missing(text, |_| false));
            let names: Vec<_> = known.desktop.iter().map(|(name, _)| name.clone()).collect();
            names.join(" ")
        };
        let half = "WAYLAND_DISPLAY=wayland-1\n";
        let whole = "WAYLAND_DISPLAY=wayland-1\nHYPRLAND_INSTANCE_SIGNATURE=x\n";
        assert_eq!(tap(0, "LANG=C\n"), "");
        assert_eq!(tap(1, whole), "", "asked a moment ago");
        assert_eq!(tap(3, half), "WAYLAND_DISPLAY");
        assert_eq!(tap(5, whole), "WAYLAND_DISPLAY");
        let all = "WAYLAND_DISPLAY HYPRLAND_INSTANCE_SIGNATURE";
        assert_eq!(tap(18, whole), all);
        assert_eq!(tap(40, ""), all, "no answer changes nothing");
    }

    #[test]
    fn commands_get_what_the_desktop_has_set_and_the_bar_lacks() {
        let early = "HOME=/home/x\nPATH=/usr/bin\n";
        assert_eq!(missing(early, |_| false), [], "no desktop yet");
        let text = "HOME=/home/x\nPATH=/other/bin\nWAYLAND_DISPLAY=wayland-1\n\
                    GDK_BACKEND=$'wayland,x11,*'\nODD=$'a\\nb'\nOPTS=a=b\nEMPTY=\n_=/usr/bin/x\nSHLVL=1\n\
                    PWD=/home/x\nnot a variable\nBAD NAME=1\n=2\n";
        let got = missing(text, |name| matches!(name, "HOME" | "PATH"));
        let expected = [
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("GDK_BACKEND", "wayland,x11,*"),
            ("OPTS", "a=b"),
        ];
        assert_eq!(
            got,
            expected.map(|(name, value)| (name.to_owned(), value.to_owned()))
        );
    }
}
