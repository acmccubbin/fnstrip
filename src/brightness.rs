//! Display and keyboard backlight levels for the controls row's sliders: read from sysfs,
//! set by asking logind (through `busctl`), which lets the user at the screen set them: no
//! root, groups or udev rules. `brightnessctl` is only the fallback: Debian's and Ubuntu's
//! builds can't use logind. (The hardware service can only step the levels.) Settings are
//! coalesced on a worker thread: a drag sends many levels, and only the latest one still
//! waiting is applied.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::thread;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Light {
    /// The first `/sys/class/backlight` device (e.g. `gmux_backlight`).
    Display,
    /// The first `/sys/class/leds/*kbd_backlight` device (e.g. `spi::kbd_backlight`).
    Keyboard,
}

impl Light {
    pub(crate) fn device(self) -> Option<PathBuf> {
        self.devices().into_iter().next()
    }

    /// Every device of this kind, by name; the first is the one used.
    pub(crate) fn devices(self) -> Vec<PathBuf> {
        let (class, wanted): (&str, fn(&str) -> bool) = match self {
            Self::Display => ("/sys/class/backlight", |_| true),
            Self::Keyboard => ("/sys/class/leds", |name| name.ends_with("kbd_backlight")),
        };
        let mut devices: Vec<PathBuf> = fs::read_dir(class)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(wanted)
            })
            .collect();
        devices.sort();
        devices
    }

    /// Lowest level a slider sets: the display never goes fully dark.
    const fn minimum(self) -> u8 {
        match self {
            Self::Display => 1,
            Self::Keyboard => 0,
        }
    }
}

fn value(device: &Path, name: &str) -> Option<u64> {
    fs::read_to_string(device.join(name))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Current level in percent of the maximum.
#[must_use]
pub fn read(light: Light) -> Option<u8> {
    let device = light.device()?;
    let (current, maximum) = (
        value(&device, "brightness")?,
        value(&device, "max_brightness")?,
    );
    if maximum == 0 {
        return None;
    }
    u8::try_from((current * 100 + maximum / 2) / maximum).ok()
}

/// The device's own value for `percent`; above 0% it's never 0, which would be off.
fn raw_level(percent: u8, maximum: u64) -> u64 {
    let raw = (u64::from(percent) * maximum + 50) / 100;
    if percent > 0 { raw.max(1) } else { raw }
}

/// logind's name for the caller's session, or from a user service, their session on screen.
const OWN_SESSION: &str = "/org/freedesktop/login1/session/auto";

/// Sets `device` (a directory in `/sys/class/<class>`) to `raw`: through logind, else with
/// `brightnessctl`. The error says why each failed.
fn write(device: &Path, session: &str, raw: u64) -> Result<(), String> {
    let part = |path: Option<&Path>| {
        path.and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .ok_or_else(|| format!("{}: not a device", device.display()))
    };
    let (class, name) = (part(device.parent())?, part(Some(device))?);
    let raw = raw.to_string();
    let logind = finish(
        Command::new("busctl")
            .args(["--system", "--quiet", "--timeout=2", "call"])
            .args(["org.freedesktop.login1", session])
            .args(["org.freedesktop.login1.Session", "SetBrightness", "ssu"])
            .args([&class, &name, &raw]),
    );
    let Err(logind) = logind else {
        return Ok(());
    };
    finish(Command::new("brightnessctl").args([
        "--quiet",
        &format!("--class={class}"),
        &format!("--device={name}"),
        "set",
        &raw,
    ]))
    .map_err(|fallback| format!("logind: {logind}; brightnessctl: {fallback}"))
}

/// Runs `command`; its error is the first line it printed, else its exit status.
fn finish(command: &mut Command) -> Result<(), String> {
    let output = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => "not installed".to_owned(),
            _ => error.to_string(),
        })?;
    if output.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&output.stderr);
    Err(text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map_or_else(|| output.status.to_string(), str::to_owned))
}

/// Whether `light` can be set, for the setup check: sets it to the level it's at, so
/// nothing visible changes.
pub(crate) fn test(light: Light) -> Result<(), String> {
    let device = light.device().ok_or("no device")?;
    let current = value(&device, "brightness").ok_or("can't read its level")?;
    write(&device, &screen_session(), current)
}

/// The user's session on screen, which the renderer's service gets as its own; a terminal
/// over SSH has another, which may not set the brightness.
fn screen_session() -> String {
    Command::new("busctl")
        .args(["--system", "--timeout=2", "get-property"])
        .args([
            "org.freedesktop.login1",
            "/org/freedesktop/login1/user/self",
        ])
        .args(["org.freedesktop.login1.User", "Display"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|output| session_path(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_else(|| OWN_SESSION.to_owned())
}

/// The path in busctl's `(so) "2" "/org/freedesktop/login1/session/_32"`; without a session
/// it's "/".
fn session_path(text: &str) -> Option<String> {
    text.split('"')
        .find(|word| word.starts_with("/org/freedesktop/login1/session/"))
        .map(str::to_owned)
}

/// Sets one light's level on a worker thread, latest first.
pub struct Setter {
    levels: Sender<u8>,
}

impl Setter {
    #[must_use]
    pub fn start(light: Light) -> Self {
        let (levels, receiver) = mpsc::channel::<u8>();
        // Tests don't change the lights of the computer they run on.
        let device = if cfg!(test) { None } else { light.device() };
        thread::spawn(move || {
            while let Ok(mut level) = receiver.recv() {
                while let Ok(newer) = receiver.try_recv() {
                    level = newer;
                }
                let Some(device) = &device else {
                    continue;
                };
                let level = level.clamp(light.minimum(), 100);
                let started = std::time::Instant::now();
                let result = value(device, "max_brightness")
                    .ok_or_else(|| "can't read its maximum".to_owned())
                    .and_then(|maximum| write(device, OWN_SESSION, raw_level(level, maximum)));
                let name = device.display();
                if crate::record::active() {
                    crate::record::event(&format!(
                        "brightness {name} {level}% took {:?}",
                        started.elapsed()
                    ));
                }
                if let Err(error) = result {
                    eprintln!("fnstrip: could not set {name} to {level}%: {error}");
                }
            }
        });
        Self { levels }
    }

    /// One that only says what it's set to.
    #[cfg(test)]
    pub(crate) fn told() -> (Self, mpsc::Receiver<u8>) {
        let (levels, receiver) = mpsc::channel();
        (Self { levels }, receiver)
    }

    pub fn set(&self, percent: u8) {
        let _ = self.levels.send(percent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_percentages_where_a_light_exists() {
        for light in [Light::Display, Light::Keyboard] {
            assert!(read(light).is_none_or(|level| level <= 100));
        }
    }

    #[test]
    fn levels_scale_to_the_device_and_only_0_is_off() {
        assert_eq!(raw_level(0, 255), 0);
        assert_eq!(raw_level(55, 255), 140);
        assert_eq!(raw_level(100, 1023), 1023);
        assert_eq!(raw_level(1, 15), 1);
    }

    #[test]
    fn reads_the_screens_session_from_busctl() {
        assert_eq!(
            session_path("(so) \"2\" \"/org/freedesktop/login1/session/_32\"\n").as_deref(),
            Some("/org/freedesktop/login1/session/_32")
        );
        assert_eq!(session_path("(so) \"\" \"/\"\n"), None);
    }

    #[test]
    fn a_failed_command_says_why() {
        assert_eq!(finish(&mut Command::new("true")), Ok(()));
        assert_eq!(
            finish(Command::new("sh").args(["-c", "echo 'Permission denied' >&2; exit 1"])),
            Err("Permission denied".to_owned())
        );
        assert_eq!(
            finish(&mut Command::new("fnstrip-no-such-command")),
            Err("not installed".to_owned())
        );
    }
}
