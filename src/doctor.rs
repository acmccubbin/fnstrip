//! Checks what fnstrip needs on this machine: t1bridge, the renderer link, the config, the
//! desktop provider, the tools it starts and the sensors its meters read.
//!
//! - `fnstrip --setup`, or `fnstrip` in a terminal when it isn't set up yet: the full report, then offers (each asked first, y/N) to
//!   write what's missing in your home folder, and to restart the service. It never
//!   replaces a file of yours, except the installed fnstrip binary, and only when asked.
//!   Anything that needs root (packages, kernel modules) is printed for you to run.
//! - `fnstrip --check [config]`: the same report without questions; exits 1 on a problem.
//! - At renderer start: the problems only, one line each, in the journal.

use std::collections::BTreeMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, IsTerminal, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::brightness::{self, Light};
use crate::config::{
    self, Config, ConfigError, CustomSource, FileProblem, LockedStatus, TouchActivity,
};
use crate::custom;
use crate::desktop_provider::{
    self, DesktopCapabilities, PROVIDER_ENVIRONMENT, resolve_provider_path,
};
use crate::instance;
use crate::live::CAMERA_DEVICE;
use crate::lock;
use crate::meters;
use crate::saver_choice::{self, Choice};
use crate::stock_slice::ExtraIcon;

const SERVICE: &str = "t1-touchbar.service";
const T1BRIDGE_URL: &str = "https://github.com/standardagents/t1bridge";
/// The computers with a T1 chip and a Touch Bar.
const T1_MACS: [&str; 4] = [
    "MacBookPro13,2",
    "MacBookPro13,3",
    "MacBookPro14,2",
    "MacBookPro14,3",
];
const GNOME_POWER: &str = "org.gnome.settings-daemon.plugins.power";
const RELEASES_URL: &str = "https://github.com/acmccubbin/fnstrip/releases";
/// Why `[[extras]]` became `[[button]]`.
const BUTTON_URL: &str = "https://www.mccubbin.info/fnstrip/#button-name";
const HELP_URL: &str = "https://github.com/acmccubbin/fnstrip/blob/main/TROUBLESHOOTING.md";
/// What a graphical login starts, and what `t1-touchbar.service` stops with.
const SESSION_TARGET: &str = "graphical-session.target";
/// Programs that remap keys by taking the keyboard for themselves: t1bridge then sees no Fn.
const KEY_REMAPPERS: [&str; 4] = ["keyd", "kanata", "xremap", "input-remapper"];
const PROVIDER_SCRIPT: &str = include_str!("../contrib/desktop-provider/fnstrip-desktop-provider");
const PROVIDER_NAME: &str = "fnstrip-desktop-provider";
const DROP_IN_NAME: &str = "fnstrip-provider.conf";
const PATH_DROP_IN_NAME: &str = "fnstrip-path.conf";
const DROP_IN: &str =
    "[Service]\nEnvironment=T1BRIDGE_DESKTOP_PROVIDER=%h/.local/bin/fnstrip-desktop-provider\n";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// `fnstrip --setup`: report, then offer to fix.
    Interactive,
    /// `fnstrip --check`: report only.
    Report,
    /// The renderer starting: problems only, to the journal.
    Startup,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Level {
    Good,
    Note,
    Problem,
}

#[derive(Debug)]
enum Fix {
    /// Something fnstrip can do, once you say yes.
    Offer { question: String, steps: Vec<Step> },
    /// A command for you to run.
    Tell(String),
}

#[derive(Debug)]
enum Step {
    /// A new file (never replaces one).
    Write {
        path: PathBuf,
        text: String,
        executable: bool,
    },
    /// This fnstrip binary, copied to `to` (replacing it: a new file, so a running copy
    /// keeps going until it restarts).
    InstallSelf { to: PathBuf },
    /// A new symlink.
    Link { path: PathBuf, target: PathBuf },
}

#[derive(Debug)]
struct Finding {
    level: Level,
    text: String,
    fix: Option<Fix>,
}

struct Section {
    title: &'static str,
    findings: Vec<Finding>,
}

/// A command fnstrip starts, and the package it comes in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Tool {
    command: &'static str,
    /// Arch, Debian/Ubuntu, Fedora.
    packages: [&'static str; 3],
}

const PW_RECORD: Tool = Tool {
    command: "pw-record",
    packages: ["pipewire", "pipewire-bin", "pipewire-utils"],
};
const WPCTL: Tool = Tool {
    command: "wpctl",
    packages: ["wireplumber", "wireplumber", "wireplumber"],
};
const BUSCTL: Tool = Tool {
    command: "busctl",
    packages: ["systemd", "systemd", "systemd"],
};
const DBUS_MONITOR: Tool = Tool {
    command: "dbus-monitor",
    packages: ["dbus", "dbus", "dbus-tools"],
};
const FFMPEG: Tool = Tool {
    command: "ffmpeg",
    packages: ["ffmpeg", "ffmpeg", "ffmpeg-free"],
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Distro {
    Arch,
    Debian,
    Fedora,
    Other,
}

impl Distro {
    fn detect() -> Self {
        Self::from_os_release(&fs::read_to_string("/etc/os-release").unwrap_or_default())
    }

    fn from_os_release(text: &str) -> Self {
        let mut ids = Vec::new();
        for line in text.lines() {
            if let Some(value) = line
                .strip_prefix("ID=")
                .or_else(|| line.strip_prefix("ID_LIKE="))
            {
                ids.extend(
                    value
                        .trim_matches('"')
                        .split_whitespace()
                        .map(str::to_owned),
                );
            }
        }
        let has = |names: &[&str]| ids.iter().any(|id| names.contains(&id.as_str()));
        if has(&["arch", "archarm", "manjaro", "endeavouros"]) {
            Self::Arch
        } else if has(&["debian", "ubuntu"]) {
            Self::Debian
        } else if has(&["fedora", "rhel", "centos"]) {
            Self::Fedora
        } else {
            Self::Other
        }
    }

    /// The command that installs `tools`' packages, or just the package names.
    fn install_command(self, tools: &[Tool]) -> String {
        let column = match self {
            Self::Arch | Self::Other => 0,
            Self::Debian => 1,
            Self::Fedora => 2,
        };
        let mut packages: Vec<&str> = tools.iter().map(|tool| tool.packages[column]).collect();
        packages.sort_unstable();
        packages.dedup();
        let packages = packages.join(" ");
        match self {
            Self::Arch => format!("sudo pacman -S --needed {packages}"),
            Self::Debian => format!("sudo apt install {packages}"),
            Self::Fedora => format!("sudo dnf install {packages}"),
            Self::Other => format!("install these with your package manager: {packages}"),
        }
    }
}

/// What `systemctl --user show` says about t1bridge's service.
#[derive(Debug, Default)]
struct Service {
    load_state: String,
    active_state: String,
    main_pid: u32,
    environment: Vec<(String, String)>,
    /// The targets that start it.
    wanted_by: Vec<String>,
    /// Its unit file.
    fragment: PathBuf,
}

impl Service {
    fn query() -> Option<Self> {
        let output = Command::new("systemctl")
            .args(["--user", "show", "-p", "LoadState", "-p", "ActiveState"])
            .args(["-p", "MainPID", "-p", "Environment", "-p", "WantedBy"])
            .args(["-p", "FragmentPath", SERVICE])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| Self::parse(&String::from_utf8_lossy(&output.stdout)))
    }

    fn parse(text: &str) -> Self {
        let mut service = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "LoadState" => value.clone_into(&mut service.load_state),
                "ActiveState" => value.clone_into(&mut service.active_state),
                "MainPID" => service.main_pid = value.parse().unwrap_or(0),
                "WantedBy" => {
                    service.wanted_by = value.split_whitespace().map(str::to_owned).collect();
                }
                "FragmentPath" => service.fragment = PathBuf::from(value),
                "Environment" => {
                    service.environment = split_words(value)
                        .into_iter()
                        .filter_map(|word| {
                            let (name, value) = word.split_once('=')?;
                            Some((name.to_owned(), value.to_owned()))
                        })
                        .collect();
                }
                _ => {}
            }
        }
        service
    }

    fn variable(&self, name: &str) -> Option<&str> {
        self.environment
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn found(&self) -> bool {
        !self.load_state.is_empty() && self.load_state != "not-found"
    }
}

/// systemd's `Environment=` list: words split at spaces, a word in double quotes kept whole.
fn split_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut started) = (false, false);
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if quoted => word.extend(characters.next()),
            ' ' if !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            _ => {
                word.push(character);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// Everything the checks look at, found once.
struct Machine {
    mode: Mode,
    home: Option<PathBuf>,
    config_home: Option<PathBuf>,
    this: Option<PathBuf>,
    /// Where tools are looked up: the service's `PATH`, else ours.
    search: OsString,
    /// None at startup (we are the service) or without systemd.
    service: Option<Service>,
    /// The desktop provider setting the renderer gets.
    provider: Option<OsString>,
    distro: Distro,
    /// Commands that were missing, for the install line at the end.
    missing: Vec<Tool>,
    /// A drop-in exists or was written that the service hasn't loaded.
    needs_reload: bool,
    /// The running renderer is out of date.
    needs_restart: bool,
    /// Whether to try setting the lights. Not as the service starts: it may start before
    /// logind has the session on screen, and that would log a problem that isn't one.
    test_lights: bool,
}

impl Machine {
    fn find(mode: Mode) -> Self {
        let home = env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from);
        let config_home = env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join(".config")));
        let service = (mode != Mode::Startup).then(Service::query).flatten();
        let (search, provider) = match service.as_ref() {
            Some(service) => (
                service
                    .variable("PATH")
                    .map_or_else(|| env::var_os("PATH").unwrap_or_default(), OsString::from),
                service.variable(PROVIDER_ENVIRONMENT).map(OsString::from),
            ),
            None => (
                env::var_os("PATH").unwrap_or_default(),
                env::var_os(PROVIDER_ENVIRONMENT),
            ),
        };
        Self {
            mode,
            home,
            config_home,
            this: env::current_exe().ok(),
            search,
            service,
            provider,
            distro: Distro::detect(),
            missing: Vec::new(),
            needs_reload: false,
            needs_restart: false,
            test_lights: mode != Mode::Startup,
        }
    }

    /// `text` as it's shown: the user's home directory as `~`.
    fn shown(&self, text: &str) -> String {
        let Some(home) = &self.home else {
            return text.to_owned();
        };
        // A running program's path has symlinks resolved, so the home may be spelled so too.
        let mut homes = vec![home.clone()];
        homes.extend(fs::canonicalize(home).ok().filter(|real| real != home));
        shorten_home(text, &homes)
    }

    fn bin_dir(&self) -> Option<PathBuf> {
        self.home.as_ref().map(|home| home.join(".local/bin"))
    }

    fn installed(&self) -> Option<PathBuf> {
        self.bin_dir().map(|bin| bin.join("fnstrip"))
    }

    fn renderer_link(&self) -> Option<PathBuf> {
        self.config_home
            .as_ref()
            .map(|config| config.join("t1bridge/renderer"))
    }

    /// The folder of the user's own systemd units.
    fn units(&self) -> Option<PathBuf> {
        self.config_home
            .as_ref()
            .map(|config| config.join("systemd/user"))
    }

    fn drop_in(&self, name: &str) -> Option<PathBuf> {
        self.units()
            .map(|units| units.join(format!("{SERVICE}.d")).join(name))
    }

    /// Whether `tool` is on the search path; if not, remembers it for the install line.
    fn has(&mut self, tool: Tool) -> bool {
        let found = find_command(&self.search, tool.command).is_some();
        if !found && !self.missing.contains(&tool) {
            self.missing.push(tool);
        }
        found
    }

    /// How a startup line points to the full report.
    fn in_a_terminal(&self) -> String {
        let program = self
            .this
            .as_deref()
            .map_or_else(|| "fnstrip".to_owned(), |path| path.display().to_string());
        format!("run {program} --setup in a terminal to set this up")
    }
}

/// `text` with each home directory in `homes` as `~`, so the output can be shared without the
/// user's name. A quoted path keeps its `~` outside the quotes, where the shell expands it.
fn shorten_home(text: &str, homes: &[PathBuf]) -> String {
    let in_a_name = |character: char| character.is_alphanumeric() || "/._-".contains(character);
    let mut text = text.to_owned();
    for home in homes.iter().filter_map(|home| home.to_str()) {
        let home = home.trim_end_matches('/');
        if home.is_empty() {
            continue;
        }
        let mut short = String::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find(home) {
            let (before, after) = (&rest[..at], &rest[at + home.len()..]);
            short.push_str(before);
            let starts = !short.chars().next_back().is_some_and(in_a_name);
            let ends = after.starts_with('/') || !after.chars().next().is_some_and(in_a_name);
            rest = after;
            if !(starts && ends) {
                short.push_str(home);
            } else if let (true, Some(inside)) = (short.ends_with('\''), after.strip_prefix('/')) {
                short.pop();
                short.push_str("~/'");
                rest = inside;
            } else {
                short.push('~');
            }
        }
        short.push_str(rest);
        text = short;
    }
    text
}

/// `name` on `search` (a `PATH`), if it's an executable file.
fn find_command(search: &OsStr, name: &str) -> Option<PathBuf> {
    env::split_paths(search)
        .map(|directory| directory.join(name))
        .find(|path| {
            fs::metadata(path).is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        })
}

fn finding(level: Level, text: impl Into<String>) -> Finding {
    Finding {
        level,
        text: text.into(),
        fix: None,
    }
}

fn good(text: impl Into<String>) -> Finding {
    finding(Level::Good, text)
}

fn note(text: impl Into<String>) -> Finding {
    finding(Level::Note, text)
}

fn problem(text: impl Into<String>) -> Finding {
    finding(Level::Problem, text)
}

impl Finding {
    fn tell(mut self, command: impl Into<String>) -> Self {
        self.fix = Some(Fix::Tell(command.into()));
        self
    }

    fn offer(mut self, question: impl Into<String>, steps: Vec<Step>) -> Self {
        self.fix = Some(Fix::Offer {
            question: question.into(),
            steps,
        });
        self
    }
}

// ---- The checks --------------------------------------------------------------------------

/// The machine in a few lines, so a report says what it's from.
fn describe_system() -> Vec<Finding> {
    let read = |path: &str| {
        fs::read_to_string(path)
            .ok()
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    let model = read("/sys/class/dmi/id/product_name").unwrap_or_else(|| "unknown".to_owned());
    let mac = if T1_MACS.contains(&model.as_str()) {
        good(format!("Mac: {model}"))
    } else {
        note(format!(
            "computer: {model}, not a MacBook Pro with a T1 chip ({})",
            T1_MACS.join(", ")
        ))
    };
    let system = [
        read("/etc/os-release").and_then(|text| distro_name(&text)),
        read("/proc/sys/kernel/osrelease").map(|release| format!("kernel {release}")),
        output("systemctl", &["--version"])
            .and_then(|text| Some(format!("systemd {}", text.split_whitespace().nth(1)?))),
        desktop().map(|desktop| format!("{desktop} desktop")),
    ];
    vec![
        check_build(),
        mac,
        good(format!(
            "system: {}",
            system.into_iter().flatten().collect::<Vec<_>>().join(", ")
        )),
        check_t1bridge_version(t1bridge_version(Path::new("/usr/src"))),
    ]
}

/// Whether this fnstrip is built from a release's source as published, or from changed
/// source (see `build.rs`): a report from a patched build should say so.
fn check_build() -> Finding {
    build_finding(crate::RELEASE_SOURCE, crate::VERSION, crate::SOURCE)
}

fn build_finding(release: bool, version: &str, source: &str) -> Finding {
    if release {
        good(format!(
            "fnstrip {version}, built from its release's source ({source})"
        ))
    } else if crate::is_development(version) {
        good(format!(
            "fnstrip {version}+{source}: a development build, not a release"
        ))
    } else {
        note(format!(
            "fnstrip {version}+modified.{source}: built from changed source, not {version}'s \
             release (a patched release, or a build between releases). If you didn't build it \
             yourself, ask whoever changed it first, or say what was changed when you report \
             a problem"
        ))
    }
}

/// The distribution and its version, from `/etc/os-release`.
fn distro_name(text: &str) -> Option<String> {
    let value = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .map(|value| value.trim_matches(['"', '\'']))
            .filter(|value| !value.is_empty())
    };
    let name = value("PRETTY_NAME").or_else(|| value("NAME"))?;
    Some(match value("VERSION_ID") {
        Some(version) if !name.contains(version) => format!("{name} {version}"),
        _ => name.to_owned(),
    })
}

/// The desktop's name: ours, or over SSH, the one on screen.
fn desktop() -> Option<String> {
    env::var("XDG_CURRENT_DESKTOP")
        .ok()
        .or_else(|| {
            output("systemctl", &["--user", "show-environment"])?
                .lines()
                .find_map(|line| line.strip_prefix("XDG_CURRENT_DESKTOP="))
                .map(str::to_owned)
        })
        .filter(|desktop| !desktop.is_empty())
}

/// What `program` prints, if it succeeds.
fn output(program: &str, arguments: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The installed version of t1bridge. Its programs don't say, but its kernel modules' source,
/// which DKMS builds from, is in a directory named with it (`t1bridge-dkms-0.1.12`).
fn t1bridge_version(sources: &Path) -> Option<[u32; 3]> {
    fs::read_dir(sources)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let (package, version) = name.to_str()?.rsplit_once('-')?;
            package
                .starts_with("t1bridge")
                .then(|| parse_version(version))?
        })
        .max()
}

fn parse_version(text: &str) -> Option<[u32; 3]> {
    let mut numbers = text.trim_start_matches('v').split('.');
    let version = [
        numbers.next()?.parse().ok()?,
        numbers.next()?.parse().ok()?,
        numbers.next()?.parse().ok()?,
    ];
    numbers.next().is_none().then_some(version)
}

fn check_t1bridge_version(installed: Option<[u32; 3]>) -> Finding {
    let Some(installed) = installed else {
        return note(format!(
            "T1Bridge: couldn't tell its version; this fnstrip is made for {}",
            crate::T1BRIDGE
        ));
    };
    let [major, minor, patch] = installed;
    let shown = format!("T1Bridge: v{major}.{minor}.{patch}");
    if Some(installed) == parse_version(crate::T1BRIDGE) {
        good(shown)
    } else {
        note(format!(
            "{shown}, but this fnstrip is made for {}: if the bar misbehaves, that may be why",
            crate::T1BRIDGE
        ))
    }
}

fn check_t1bridge(machine: &mut Machine) -> Vec<Finding> {
    let mut findings = Vec::new();
    match machine.service.as_ref() {
        None => findings.push(note(format!(
            "couldn't ask systemd about {SERVICE} (systemctl --user failed)"
        ))),
        Some(service) if !service.found() => findings.push(
            problem(format!("{SERVICE} not found: install T1Bridge first"))
                .tell(format!("see {T1BRIDGE_URL}")),
        ),
        Some(service) if service.active_state != "active" => findings.push(
            problem(format!("{SERVICE} is {}", service.active_state))
                .tell(format!("systemctl --user enable --now {SERVICE}")),
        ),
        Some(_) => findings.push(good(format!("{SERVICE} is running"))),
    }
    findings.push(check_renderer_link(machine));
    findings.extend(check_running(machine));
    findings.extend(check_login_start(machine));
    findings.extend(check_key_remappers(&running_programs()));
    findings
}

/// Rare, so it's only brought up once the service has stopped. t1bridge 0.1.12 stops it when
/// you log out of the desktop, and starts it when your user services start. If those kept
/// running in between (another device connected over SSH, lingering, or logging in again
/// within seconds), nothing starts it again. (t1bridge pull requests 53 and 80.)
fn check_login_start(machine: &mut Machine) -> Option<Finding> {
    let service = machine.service.as_ref().filter(|service| service.found())?;
    // Never enabled is another matter: the finding before this one says how.
    if service.active_state != "inactive"
        || service.wanted_by.is_empty()
        || service.wanted_by.iter().any(|unit| unit == SESSION_TARGET)
    {
        return None;
    }
    let fragment = service.fragment.clone();
    let link = machine
        .units()?
        .join(format!("{SESSION_TARGET}.wants"))
        .join(SERVICE);
    if fs::symlink_metadata(&link).is_ok() {
        machine.needs_reload = true;
        return Some(note(format!(
            "{} is there, but systemd hasn't loaded it yet",
            link.display()
        )));
    }
    let finding = note(
        "if this happened after you logged out of the desktop and back in, fnstrip can make the \
         bar start with every login",
    );
    Some(if fragment.is_absolute() {
        finding.offer(
            format!(
                "Start the bar with every login, by linking {} to {}?",
                link.display(),
                fragment.display()
            ),
            vec![Step::Link {
                path: link,
                target: fragment,
            }],
        )
    } else {
        finding.tell(format!(
            "systemctl --user add-wants {SESSION_TARGET} {SERVICE}"
        ))
    })
}

/// The names of the programs running now, anyone's (cut to 15 characters by the kernel).
fn running_programs() -> Vec<String> {
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| fs::read_to_string(entry.path().join("comm")).ok())
        .map(|name| name.trim_end().to_owned())
        .collect()
}

/// A note, not a problem: it may be set to leave the built-in keyboard alone.
fn check_key_remappers(programs: &[String]) -> Option<Finding> {
    let found = KEY_REMAPPERS
        .into_iter()
        .find(|remapper| programs.iter().any(|program| program.starts_with(remapper)))?;
    Some(
        note(format!(
            "{found} is running: if it remaps the built-in keyboard, T1Bridge can't see Fn, so \
             the F-keys and your rows won't show"
        ))
        .tell(format!("if Fn does nothing: {HELP_URL}#fn-does-nothing")),
    )
}

/// The fnstrip binary to link to: the installed one if it's this one, else this one
/// installed first.
fn install_steps(machine: &Machine, link: &Path) -> Option<(String, Vec<Step>)> {
    let this = machine.this.clone()?;
    let installed = machine.installed()?;
    let link_step = Step::Link {
        path: link.to_owned(),
        target: installed.clone(),
    };
    if same_file(&this, &installed) || same_contents(&this, &installed) {
        return Some((
            format!("Link {} to {}?", link.display(), installed.display()),
            vec![link_step],
        ));
    }
    let replacing = if installed.exists() {
        ", replacing it"
    } else {
        ""
    };
    Some((
        format!(
            "Install this fnstrip as {}{replacing}, and link {} to it?",
            installed.display(),
            link.display()
        ),
        vec![Step::InstallSelf { to: installed }, link_step],
    ))
}

fn check_renderer_link(machine: &Machine) -> Finding {
    let Some(link) = machine.renderer_link() else {
        return problem("no HOME: can't find ~/.config/t1bridge/renderer");
    };
    let Ok(metadata) = fs::symlink_metadata(&link) else {
        if link.parent().is_some_and(crate::stop::is_stopped) {
            return note("fnstrip is stopped (fnstrip --stop): T1Bridge draws its own bar")
                .tell("to start it: fnstrip --start");
        }
        let finding = problem(format!(
            "{} isn't set: T1Bridge draws its built-in bar, not fnstrip",
            link.display()
        ));
        return match install_steps(machine, &link) {
            Some((question, steps)) => finding.offer(question, steps),
            None => finding,
        };
    };
    let Ok(target) = fs::canonicalize(&link) else {
        let shown = fs::read_link(&link).unwrap_or_default();
        return problem(format!(
            "{} points to {}, which doesn't exist: T1Bridge falls back to its built-in bar",
            link.display(),
            shown.display()
        ))
        .tell(format!(
            "ln -sfn {} {}",
            machine
                .installed()
                .unwrap_or_else(|| PathBuf::from("~/.local/bin/fnstrip"))
                .display(),
            link.display()
        ));
    };
    let shown = if metadata.file_type().is_symlink() {
        format!("{} → {}", link.display(), target.display())
    } else {
        link.display().to_string()
    };
    if !is_fnstrip(&target, machine.this.as_deref()) {
        return note(format!(
            "{shown}: another renderer, so fnstrip isn't in use"
        ))
        .tell(format!(
            "to use fnstrip: ln -sfn {} {}",
            machine
                .installed()
                .unwrap_or_else(|| PathBuf::from("~/.local/bin/fnstrip"))
                .display(),
            link.display()
        ));
    }
    // Run from somewhere else (a new download or build): offer to install it.
    if let Some(this) = machine.this.as_deref()
        && !same_file(this, &target)
        && !same_contents(this, &target)
    {
        let finding = note(format!(
            "renderer: {shown}, a different build from this one ({})",
            this.display()
        ));
        if machine
            .installed()
            .is_some_and(|installed| same_file(&installed, &target))
        {
            return finding.offer(
                format!(
                    "Install this fnstrip ({}) as {}, replacing it?",
                    crate::BUILD,
                    target.display()
                ),
                vec![Step::InstallSelf { to: target }],
            );
        }
        return finding;
    }
    good(format!("renderer: {shown}"))
}

/// The binary is fnstrip: named so, or the same file as this one.
fn is_fnstrip(path: &Path, this: Option<&Path>) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.starts_with("fnstrip"))
        || this.is_some_and(|this| same_file(this, path))
}

fn same_file(first: &Path, second: &Path) -> bool {
    match (fs::canonicalize(first), fs::canonicalize(second)) {
        (Ok(first), Ok(second)) => first == second,
        _ => false,
    }
}

fn same_contents(first: &Path, second: &Path) -> bool {
    match (fs::read(first), fs::read(second)) {
        (Ok(first), Ok(second)) => first == second,
        _ => false,
    }
}

/// The renderer t1bridge is running: the lock's holder, else the service's child process.
fn check_running(machine: &mut Machine) -> Option<Finding> {
    let service = machine.service.as_ref().filter(|service| service.found())?;
    let holder = instance::holder();
    let pid = holder
        .as_ref()
        .map(|holder| holder.pid)
        .or_else(|| children(service.main_pid).into_iter().next());
    let Some(pid) = pid else {
        if service.active_state != "active" {
            return None;
        }
        let set = machine
            .renderer_link()
            .and_then(|link| fs::canonicalize(link).ok())
            .is_some_and(|target| is_fnstrip(&target, machine.this.as_deref()));
        return Some(if set {
            // `run` then prints the restart, or offers it.
            machine.needs_restart = true;
            problem(
                "fnstrip is set as the renderer but isn't running: it stopped, or was set up \
                 after the service started. T1Bridge starts a renderer once, then shows its \
                 built-in bar until the service restarts",
            )
            .tell(format!(
                "to see why it stopped: journalctl --user -u {SERVICE} -b | grep fnstrip"
            ))
        } else {
            note("T1Bridge is drawing its built-in bar")
        });
    };
    let exe = fs::read_link(format!("/proc/{pid}/exe")).unwrap_or_default();
    let exe = exe.to_string_lossy();
    let (exe, replaced) = match exe.strip_suffix(" (deleted)") {
        Some(exe) => (exe.to_owned(), true),
        None => (exe.into_owned(), false),
    };
    let what = match holder {
        Some(holder) => format!("fnstrip {}", holder.version),
        None if is_fnstrip(Path::new(&exe), None) => {
            "fnstrip (0.2.0 or older: it records no version)".to_owned()
        }
        None => format!("another renderer ({exe})"),
    };
    if replaced {
        machine.needs_restart = true;
        return Some(problem(format!(
            "running: {what}, PID {pid}, but {exe} was replaced since it started: restart to \
             run the new one"
        )));
    }
    Some(good(format!("running: {what}, PID {pid}, {exe}")))
}

/// A process's children, from every one of its threads.
fn children(pid: u32) -> Vec<u32> {
    if pid == 0 {
        return Vec::new();
    }
    let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
        return Vec::new();
    };
    tasks
        .flatten()
        .filter_map(|task| fs::read_to_string(task.path().join("children")).ok())
        .flat_map(|text| {
            text.split_whitespace()
                .filter_map(|pid| pid.parse().ok())
                .collect::<Vec<u32>>()
        })
        .collect()
}

/// The config: where it is, what's wrong in it, and the buttons it makes.
fn check_config(machine: &Machine, given: Option<&Path>) -> (Vec<Finding>, Config) {
    let path = given.map(Path::to_owned).or_else(config::config_path);
    let own = given.is_none();
    let Some(path) = path else {
        return (
            vec![note("no HOME: using the built-in default config")],
            Config::default_config(),
        );
    };
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound && given.is_none() => {
            let finding = note(format!(
                "{} doesn't exist: using the built-in default",
                path.display()
            ));
            let finding = if machine.mode == Mode::Interactive {
                finding.offer(
                    format!(
                        "Write the default config, with every setting explained, to {}?",
                        path.display()
                    ),
                    vec![Step::Write {
                        path: path.clone(),
                        text: config::DEFAULT_CONFIG.to_owned(),
                        executable: false,
                    }],
                )
            } else {
                finding.tell(format!(
                    "to make your own: fnstrip --print-default-config > {}",
                    path.display()
                ))
            };
            let (config, problems) = Config::read();
            let mut findings = vec![finding];
            findings.extend(check_rows(&config, &problems));
            return (findings, config);
        }
        Err(error) => {
            return (
                vec![problem(format!(
                    "{}: {error}: using the built-in default",
                    path.display()
                ))],
                Config::default_config(),
            );
        }
    };
    let (config, problems) = Config::parse(&text);
    let mut findings = vec![if problems.is_empty() {
        good(format!("{}: {}", path.display(), summary(&config)))
    } else {
        note(format!(
            "{}: {} (the lines below are skipped)",
            path.display(),
            summary(&config)
        ))
    }];
    findings.extend(
        problems
            .iter()
            .map(|ConfigError { line, message }| problem(format!("line {line}: {message}"))),
    );
    if !own {
        findings.extend(old_buttons(&[path]));
        findings.extend(maybe_newer(problems.iter().map(|known| &known.message)));
        return (findings, config);
    }
    let missing = crate::new_config::missing(&text);
    if !missing.is_empty() {
        findings.push(good(format!(
            "settings it doesn't mention, so at their defaults: {} (fnstrip --new-config explains \
             them in a copy)",
            missing.join(", ")
        )));
    }
    let (config, problems) = Config::read();
    let rows = config.rows.iter().chain(&config.menu_file);
    let files: Vec<PathBuf> = std::iter::once(path.clone())
        .chain(rows.map(|row| row.file.clone()))
        .collect();
    let known = problems.iter().filter(|known| {
        // The lines above, but not a button that opens no row.
        known.path != path || !known.message.starts_with("line ")
    });
    let known: Vec<FileProblem> = known.cloned().collect();
    findings.extend(check_rows(&config, &known));
    findings.extend(old_buttons(&files));
    findings.extend(maybe_newer(problems.iter().map(|known| &known.message)));
    (findings, config)
}

/// Which of the files have the older name for a button. Nothing's wrong with that.
fn old_buttons(files: &[PathBuf]) -> Option<Finding> {
    let old = files
        .iter()
        .filter(|file| fs::read_to_string(file).is_ok_and(|text| config::has_old_buttons(&text)));
    let files = match old.count() {
        0 => return None,
        1 => "1 file has".to_owned(),
        count => format!("{count} files have"),
    };
    Some(good(format!(
        "{files} [[extras]], the older name of [[button]]. It still works; fnstrip --new-config \
         changes it in a copy. Why: {BUTTON_URL}"
    )))
}

/// Where to get a newer fnstrip, if a mistake may come from not having it.
fn maybe_newer<'a>(mut messages: impl Iterator<Item = &'a String>) -> Option<Finding> {
    messages
        .any(|message| message.contains(config::MAYBE_NEWER))
        .then(|| {
            note(format!(
                "a file made for a newer fnstrip? This is {}; the newest: {RELEASES_URL}",
                crate::VERSION
            ))
        })
}

/// The rows beside the config, in order, and what's wrong in them.
fn check_rows(config: &Config, problems: &[FileProblem]) -> Vec<Finding> {
    let mut findings: Vec<Finding> = config
        .rows
        .iter()
        .map(|row| {
            let names: Vec<&str> = row.extras.iter().map(|extra| name(extra.icon)).collect();
            good(format!("{}: {}", row.file.display(), names.join(", ")))
        })
        .collect();
    findings.extend(config.menu_file.as_ref().map(|menu| {
        good(format!(
            "{}: not needed any more, as the menu is always there: you can delete it",
            menu.file.display()
        ))
    }));
    findings.extend(
        problems
            .iter()
            .map(|FileProblem { path, message }| problem(format!("{}: {message}", path.display()))),
    );
    findings
}

fn summary(config: &Config) -> String {
    let names: Vec<&str> = config.extras.iter().map(|extra| name(extra.icon)).collect();
    let row = if config.function_row_first {
        "F-keys first"
    } else {
        "controls first"
    };
    if names.is_empty() {
        format!("{row}, no extras buttons")
    } else {
        format!("{row}, extras: {}", names.join(", "))
    }
}

fn name(icon: ExtraIcon) -> &'static str {
    ExtraIcon::NAMES
        .into_iter()
        .find(|name| ExtraIcon::from_name(name) == Some(icon))
        .unwrap_or("?")
}

/// With several display backlights fnstrip can't tell which one is the screen's.
fn check_other_backlights(devices: &[PathBuf]) -> Option<Finding> {
    let (used, others) = devices.split_first()?;
    let name = |path: &PathBuf| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    (!others.is_empty()).then(|| {
        note(format!(
            "this computer has other display backlights: {}. fnstrip uses {}: if its slider \
             doesn't change the screen, please report it",
            others.iter().map(name).collect::<Vec<_>>().join(", "),
            name(used)
        ))
    })
}

/// GNOME's automatic brightness puts its own level back after another program sets one.
fn check_automatic_brightness() -> Option<Finding> {
    let gnome = desktop()?.split(':').any(|name| name == "GNOME");
    let on = || {
        output("gsettings", &["get", GNOME_POWER, "ambient-enabled"])
            .is_some_and(|value| value.trim() == "true")
    };
    (gnome && has_light_sensor(Path::new("/sys/bus/iio/devices")) && on()).then(|| {
        note(
            "GNOME's automatic screen brightness is on: it may undo the brightness slider \
             after a moment",
        )
        .tell(format!(
            "to turn it off: gsettings set {GNOME_POWER} ambient-enabled false"
        ))
    })
}

/// GNOME has the setting on by default, but it does nothing without a light sensor.
fn has_light_sensor(devices: &Path) -> bool {
    let files = |path: &Path| fs::read_dir(path).into_iter().flatten().flatten();
    files(devices).any(|device| {
        files(&device.path()).any(|file| {
            file.file_name()
                .to_string_lossy()
                .starts_with("in_illuminance")
        })
    })
}

fn check_controls(machine: &mut Machine) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (light, what, missing) in [
        (
            Light::Display,
            "display brightness",
            "no /sys/class/backlight device: the brightness slider can't show or set the level",
        ),
        (
            Light::Keyboard,
            "keyboard backlight",
            "no *kbd_backlight device in /sys/class/leds: the keyboard slider can't show or set \
             the level",
        ),
    ] {
        findings.push(match light.device() {
            Some(device) => {
                let tested = if machine.test_lights {
                    brightness::test(light)
                } else {
                    Ok(())
                };
                match tested {
                    Ok(()) => good(format!("{what}: {}", device.display())),
                    Err(error) => problem(format!(
                        "{what}: {}, but its slider can't set it ({error})",
                        device.display()
                    )),
                }
            }
            None => note(missing),
        });
        if light == Light::Display && machine.mode != Mode::Startup {
            findings.extend(check_other_backlights(&light.devices()));
            findings.extend(check_automatic_brightness());
        }
    }
    findings.push(check_provider(machine));
    let (busctl, dbus_monitor) = (machine.has(BUSCTL), machine.has(DBUS_MONITOR));
    if !(busctl && dbus_monitor) {
        findings.push(note(
            "busctl or dbus-monitor missing: play/pause won't light up while something plays",
        ));
    }
    if !machine.has(PW_RECORD) {
        findings.push(note(
            "pw-record (PipeWire) missing: no spectrum on play/pause while something plays",
        ));
    }
    findings
}

/// Whether the bar can tell that the computer is locked. `own`: the config is the user's, so
/// its command may run.
fn check_lock(machine: &Machine, config: &Config, own: bool) -> Finding {
    if matches!(config.locked_status, LockedStatus::Command(_)) && !own {
        return note("lock: locked_status wasn't run, as this isn't your own config");
    }
    let answer = lock::test(&config.locked_status, &machine.search);
    lock_finding(answer, desktop().as_deref())
}

fn lock_finding(
    answer: Option<(lock::Source, Result<bool, String>)>,
    desktop: Option<&str>,
) -> Finding {
    let Some((source, answer)) = answer else {
        return note(
            "lock: off (locked_status), so your buttons work for anyone while the screen is locked",
        );
    };
    let locked = match answer {
        Ok(locked) => locked,
        Err(error) => {
            return problem(format!(
                "lock: can't tell whether the screen is locked ({error}), so your buttons work for \
                 anyone while it is"
            ))
            .tell("see locked_status in fnstrip --print-default-config");
        }
    };
    let now = if locked { "locked" } else { "unlocked" };
    match source {
        lock::Source::Command => good(format!("lock: locked_status says {now}")),
        lock::Source::Hyprland => good(format!("lock: Hyprland says {now}")),
        // logind only repeats what the lock screen told it, and many tell it nothing.
        lock::Source::Logind => note(format!(
            "lock: {} doesn't say when it locks, except perhaps through logind (now: {now}). Lock \
             the screen and look: if the bar doesn't show a padlock, your buttons work for anyone",
            desktop.unwrap_or("your desktop")
        ))
        .tell("then set locked_status: see fnstrip --print-default-config"),
    }
}

/// Whether the bar can go dark with the screen. `off`: what the kernel says.
fn dark_finding(wanted: bool, off: Option<bool>) -> Finding {
    match (wanted, off) {
        (false, _) => good("screen off: the bar stays lit (dark_with_screen)".to_owned()),
        (true, Some(off)) => good(format!(
            "screen off: the bar goes dark too (the kernel says it's {} now)",
            if off { "off" } else { "on" }
        )),
        (true, None) => note(
            "screen off: the kernel doesn't say when, so the bar stays lit unless your desktop \
             provider knows",
        ),
    }
}

/// Whether touching the bar counts as using the computer.
fn touch_finding(how: &TouchActivity, hyprland: bool, desktop: Option<&str>) -> Finding {
    match how {
        TouchActivity::Off => {
            good("touches: don't count as using the computer (touch_activity)".to_owned())
        }
        TouchActivity::Command(_) => {
            good("touches: touch_activity tells your desktop about them".to_owned())
        }
        TouchActivity::Auto if hyprland => {
            good("touches: count as using the computer, for Hyprland".to_owned())
        }
        TouchActivity::Auto => note(format!(
            "touches: {} doesn't hear of them, so the screen can turn off while you only use the bar",
            desktop.unwrap_or("your desktop")
        ))
        .tell("a command can tell it: see touch_activity in fnstrip --print-default-config"),
    }
}

/// Whether Fn held for a key of the keyboard can be told from Fn held by itself.
fn fn_finding(told: bool, desktop: Option<&str>) -> Finding {
    if told {
        return good("Fn: held by itself, the F-keys stay; used with a key, they don't".to_owned());
    }
    note(format!(
        "Fn: {} doesn't say when a key is pressed, so the F-keys stay after Fn with Page Down too",
        desktop.unwrap_or("your desktop")
    ))
    .tell("if that bothers you: fn_hold = \"back\" in config.toml, and they never stay")
}

/// Whether the bar can dim when nobody's using the computer.
fn dim_finding(config: &Config, told: bool, desktop: Option<&str>) -> Finding {
    let (usual, dimmed) = (config.bar_brightness, config.dim_brightness);
    if dimmed >= usual {
        return note(format!(
            "dimming: dim_brightness ({dimmed}%) isn't below bar_brightness ({usual}%), so the bar \
             doesn't dim"
        ));
    }
    if told {
        let seconds = config.dim_after.map_or(0, |after| after.as_secs());
        return good(format!(
            "dimming: from {usual}% to {dimmed}% after {seconds} seconds without input"
        ));
    }
    note(format!(
        "dimming: {} doesn't say when there's no input, so the bar doesn't dim (dim_after)",
        desktop.unwrap_or("your desktop")
    ))
    .tell("bar_brightness works on any desktop")
}

/// Whether the bar's screensaver can follow the desktop's. None: it's off.
fn screen_findings(config: &Config, lock: Finding) -> Vec<Finding> {
    let hyprland = lock::hyprland("j/version", |answer| {
        answer.contains("version").then_some(())
    });
    let (hyprland, desktop) = (hyprland.is_some(), desktop());
    let mut findings = vec![
        lock,
        dark_finding(config.dark_with_screen, crate::screen::off()),
        touch_finding(&config.touch_activity, hyprland, desktop.as_deref()),
    ];
    if config.fn_hold_stays || config.dim_after.is_some() {
        let told = crate::input_watch::available();
        if config.fn_hold_stays {
            findings.push(fn_finding(told, desktop.as_deref()));
        }
        if config.dim_after.is_some() {
            findings.push(dim_finding(config, told, desktop.as_deref()));
        }
    }
    let on_the_bar = saver_choice::path().and_then(|path| Choice::made_on_the_bar(config, &path));
    findings.push(saver_finding(
        config,
        on_the_bar.as_ref(),
        hyprland,
        desktop.as_deref(),
    ));
    findings
}

fn saver_finding(
    config: &Config,
    on_the_bar: Option<&Choice>,
    hyprland: bool,
    desktop: Option<&str>,
) -> Finding {
    let configured = Choice::of(config);
    let choice = on_the_bar.unwrap_or(&configured);
    let chosen = if on_the_bar.is_some() {
        "chosen on the bar"
    } else {
        "from the config"
    };
    let art = choice.look.art;
    if !choice.on {
        return good(format!(
            "screensaver: off ({chosen}); to try them, double-tap Fn and hold, tap About, then Screensaver"
        ));
    }
    let name = format!("screensaver: {}, {chosen}", art.name());
    if art == config::SaverArt::Omarchy && !crate::bar_saver::effects::available() {
        note(format!(
            "{name}; Omarchy's text or its effects (ttfx) aren't here, so the bar shows plasma"
        ))
    } else if config.screensaver_status.is_some() {
        good(format!("{name}; it runs when screensaver_status says so"))
    } else if hyprland {
        good(format!(
            "{name}; it runs while Hyprland shows one, such as Omarchy's"
        ))
    } else {
        note(format!(
            "{name}, but fnstrip can't tell when {}'s runs, so it never starts by itself",
            desktop.unwrap_or("your desktop")
        ))
        .tell("a command can tell it: see screensaver_status in fnstrip --print-default-config")
    }
}

fn check_provider(machine: &mut Machine) -> Finding {
    match machine.provider.clone() {
        Some(value) => match resolve_provider_path(Some(&value)) {
            Some(path) => {
                let ours = path.file_name() == Some(OsStr::new(PROVIDER_NAME));
                let (wpctl, busctl) = (machine.has(WPCTL), machine.has(BUSCTL));
                if ours && !(wpctl && busctl) {
                    problem(format!(
                        "desktop provider: {}, but it needs wpctl (volume, mute) and busctl \
                         (media)",
                        path.display()
                    ))
                } else if machine.mode == Mode::Startup {
                    // The renderer asks it itself, every second.
                    good(format!("desktop provider: {}", path.display()))
                } else {
                    let state = desktop_provider::test(&path, &machine.search)
                        .map(|state| state.capabilities)
                        .map_err(|error| error.to_string());
                    tested_provider(&path, ours, state)
                }
            }
            None => broken_provider(machine, Path::new(&value)),
        },
        None => missing_provider(machine),
    }
}

/// What the provider at `path` answered: whether it runs, and controls the volume.
fn tested_provider(
    path: &Path,
    ours: bool,
    answer: Result<DesktopCapabilities, String>,
) -> Finding {
    let shown = format!("desktop provider: {}", path.display());
    let capabilities = match answer {
        Ok(capabilities) => capabilities,
        Err(error) => {
            return problem(format!(
                "{shown}, but it doesn't work ({error}): volume, mute and media buttons are hidden"
            ))
            .tell(format!("to see why: '{}' v1 status", path.display()));
        }
    };
    if !capabilities.contains(DesktopCapabilities::AUDIO) {
        let finding = problem(format!(
            "{shown}, but it can't control the volume: the volume slider and mute are hidden"
        ));
        return if ours {
            finding.tell(
                "to see why: wpctl get-volume @DEFAULT_AUDIO_SINK@ (it needs PipeWire, not \
                 PulseAudio)",
            )
        } else {
            finding
        };
    }
    // An older copy of ours (or a changed one: a merged-in `retry` is found too).
    if ours && fs::read_to_string(path).is_ok_and(|text| !text.contains("fnstrip-retry")) {
        return note(format!(
            "{shown} works, but it's an older version: it doesn't start fnstrip again if it \
             stops"
        ))
        .tell(format!(
            "to update it (if you changed it, merge your changes): mv '{0}' '{0}.old', then run \
             fnstrip --setup",
            path.display()
        ));
    }
    // No media is normal: most providers offer it only while a player runs.
    let media = if capabilities.contains(DesktopCapabilities::MEDIA) {
        "volume and media work"
    } else {
        "volume works; no media player is running"
    };
    good(format!("{shown} ({media})"))
}

/// The service is set to use the provider at `path`, which can't be used: if it's fnstrip's
/// and nothing is there, offers to install it.
fn broken_provider(machine: &Machine, path: &Path) -> Finding {
    let finding = unusable_provider(path);
    let ours = machine.bin_dir().map(|bin| bin.join(PROVIDER_NAME));
    if ours.as_deref() != Some(path) || fs::symlink_metadata(path).is_ok() {
        return finding;
    }
    if machine.mode == Mode::Startup {
        return finding.tell(machine.in_a_terminal());
    }
    finding.offer(
        format!("Install fnstrip's desktop provider as {}?", path.display()),
        vec![Step::Write {
            path: path.to_owned(),
            text: PROVIDER_SCRIPT.to_owned(),
            executable: true,
        }],
    )
}

/// Why the provider at `path` can't be used, and what to do about it. fnstrip doesn't move
/// or change what's there: it may not be ours.
fn unusable_provider(path: &Path) -> Finding {
    let shown = path.display();
    let hidden = "volume, mute and media buttons are hidden";
    if !path.is_absolute() {
        return problem(format!(
            "desktop provider {shown} isn't an absolute path: {hidden}"
        ));
    }
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => problem(format!(
            "desktop provider {shown} isn't executable: {hidden}"
        ))
        .tell(format!("chmod +x '{shown}'")),
        Ok(_) => problem(format!(
            "desktop provider {shown} is a folder, not a program: {hidden}"
        ))
        .tell(format!(
            "move it away, then run fnstrip --setup: mv '{shown}' '{shown}.old'"
        )),
        Err(_) => problem(format!("desktop provider {shown} is missing: {hidden}")),
    }
}

fn missing_provider(machine: &mut Machine) -> Finding {
    let finding = problem("no desktop provider: volume, mute and media buttons are hidden");
    if machine.mode == Mode::Startup {
        let hint = machine.in_a_terminal();
        return finding.tell(hint);
    }
    let (Some(bin), Some(drop_in)) = (machine.bin_dir(), machine.drop_in(DROP_IN_NAME)) else {
        return finding;
    };
    if drop_in.exists() {
        // Written, but the service hasn't read it since.
        machine.needs_reload = true;
        return note(format!(
            "desktop provider: set in {}, which the service hasn't loaded yet",
            drop_in.display()
        ));
    }
    // The provider needs these; missing ones go on the install line.
    let _ = (machine.has(WPCTL), machine.has(BUSCTL));
    let script = bin.join(PROVIDER_NAME);
    if script.exists() && resolve_provider_path(Some(script.as_os_str())).is_none() {
        return unusable_provider(&script);
    }
    let mut steps = Vec::new();
    if !script.exists() {
        steps.push(Step::Write {
            path: script.clone(),
            text: PROVIDER_SCRIPT.to_owned(),
            executable: true,
        });
    }
    steps.push(Step::Write {
        path: drop_in.clone(),
        text: DROP_IN.to_owned(),
        executable: false,
    });
    finding.offer(
        format!(
            "Set up fnstrip's desktop provider ({}, volume through wpctl and media through \
             busctl), in {}?",
            script.display(),
            drop_in.display()
        ),
        steps,
    )
}

fn check_extras(machine: &mut Machine, config: &Config) -> Vec<Finding> {
    let icons: Vec<ExtraIcon> = config
        .all_rows()
        .flat_map(|(_, extras)| extras)
        .map(|extra| extra.icon)
        .collect();
    if icons.is_empty() {
        return vec![note("no extras buttons in the config")];
    }
    let (temperature, fans, battery) = meters::sensors();
    let mut findings = Vec::new();
    let mut seen = Vec::new();
    for icon in icons {
        if seen.contains(&icon) {
            continue;
        }
        seen.push(icon);
        let found = match icon {
            ExtraIcon::Camera => {
                let device = Path::new(CAMERA_DEVICE).exists();
                if !machine.has(FFMPEG) {
                    problem(
                        "camera: ffmpeg isn't installed, so a lit camera button shows no picture",
                    )
                } else if device {
                    good("camera: the T1 camera and ffmpeg")
                } else {
                    problem(format!("camera: {CAMERA_DEVICE} not found"))
                }
            }
            ExtraIcon::Mic => {
                if machine.has(PW_RECORD) {
                    good("mic: pw-record (PipeWire)")
                } else {
                    problem("mic: pw-record (PipeWire) isn't installed, so no spectrum")
                }
            }
            ExtraIcon::Temperature => match &temperature {
                Some(path) => good(format!("temp: {}", path.display())),
                None => {
                    problem("temp: no CPU sensor (the coretemp driver), so the meter stays empty")
                        .tell("sudo modprobe coretemp")
                }
            },
            ExtraIcon::Fan => {
                if fans > 0 {
                    good(format!("fan: {fans} fans (applesmc)"))
                } else {
                    problem("fan: no fans found (the applesmc driver), so the meter stays empty")
                        .tell("sudo modprobe applesmc")
                }
            }
            ExtraIcon::Battery => match &battery {
                Some(name) => good(format!("battery: {name}")),
                None => note("battery: none found in /sys/class/power_supply"),
            },
            // Your own commands; the kernel's counters. Custom buttons: `check_custom`.
            ExtraIcon::Custom
            | ExtraIcon::Vpn
            | ExtraIcon::Cpu
            | ExtraIcon::Memory
            | ExtraIcon::Disk
            | ExtraIcon::Network => continue,
        };
        findings.push(found);
    }
    findings
}

/// The program a button's command starts, if it's named without a path: what `PATH` is for.
/// Only the first is looked at, so a longer script's others aren't checked.
fn first_program(command: &str) -> Option<&str> {
    let word = command.split_whitespace().find(|word| {
        // NAME=value before a command sets a variable for it.
        word.split_once('=')
            .is_none_or(|(name, _)| !is_variable(name))
    })?;
    word.chars()
        .all(|character| character.is_alphanumeric() || "._+-".contains(character))
        .then_some(word)
}

fn is_variable(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|first: char| first.is_ascii_digit())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// The programs your buttons start that are on `ours` (this terminal's `PATH`) but not on
/// `theirs` (the running bar's), and the folder each is in.
fn unreachable_programs(
    config: &Config,
    ours: &OsStr,
    theirs: &OsStr,
) -> BTreeMap<String, PathBuf> {
    config
        .all_rows()
        .flat_map(|(_, extras)| extras)
        .flat_map(|extra| {
            let source = match extra.custom.as_ref().map(|custom| &custom.source) {
                Some(CustomSource::Command(command)) => Some(command.as_str()),
                _ => None,
            };
            [
                Some(extra.command.as_str()),
                extra.hold_command.as_deref(),
                extra.double_tap_command.as_deref(),
                extra.status.as_deref(),
                extra.at_login.as_deref(),
                source,
            ]
        })
        .flatten()
        .filter_map(first_program)
        .filter(|program| find_command(theirs, program).is_none())
        .filter_map(|program| {
            let path = find_command(ours, program)?;
            let folder = path.parent().filter(|folder| folder.is_absolute())?;
            Some((program.to_owned(), folder.to_owned()))
        })
        .collect()
}

/// `PATH` for a service, as a drop-in. systemd reads `%` and, in quotes, `\` and `"` specially.
fn path_drop_in(path: &str) -> String {
    let path = path
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("[Service]\nEnvironment=\"PATH={path}\"\n")
}

/// The bar can start before the desktop has set `PATH`, and then doesn't find commands that
/// work in a terminal, such as those in `~/.local/bin`. (t1bridge issue 35.)
fn check_commands(machine: &mut Machine, config: &Config) -> Option<Finding> {
    let holder = instance::holder()?;
    let environment = fs::read(format!("/proc/{}/environ", holder.pid)).ok()?;
    let theirs = environment
        .split(|byte| *byte == 0)
        .find_map(|variable| variable.strip_prefix(b"PATH="))?;
    let theirs = String::from_utf8(theirs.to_vec()).ok()?;
    commands_finding(machine, config, &env::var_os("PATH")?, &theirs)
}

fn commands_finding(
    machine: &mut Machine,
    config: &Config,
    ours: &OsStr,
    theirs: &str,
) -> Option<Finding> {
    let missing = unreachable_programs(config, ours, OsStr::new(theirs));
    if missing.is_empty() {
        return None;
    }
    let names: Vec<&str> = missing.keys().map(String::as_str).collect();
    let mut folders: Vec<String> = missing
        .values()
        .map(|folder| folder.display().to_string())
        .collect();
    folders.sort_unstable();
    folders.dedup();
    let folders = folders.join(":");
    let finding = problem(format!(
        "your buttons use {}, which the running bar can't find: {folders} isn't on its PATH \
         (it may have started before your desktop set it)",
        names.join(", ")
    ));
    let set = machine
        .service
        .as_ref()
        .and_then(|service| service.variable("PATH"));
    if set.is_some() {
        return Some(finding.tell(format!(
            "add {folders} to the PATH set for the service (systemctl --user cat {SERVICE} shows \
             where), then restart it"
        )));
    }
    let drop_in = machine.drop_in(PATH_DROP_IN_NAME)?;
    if drop_in.exists() {
        machine.needs_reload = true;
        return Some(finding.tell(format!(
            "{} is there, but the service hasn't loaded it yet",
            drop_in.display()
        )));
    }
    Some(finding.offer(
        format!("Add {folders} to the bar's PATH, in {}?", drop_in.display()),
        vec![Step::Write {
            path: drop_in,
            text: path_drop_in(&format!("{theirs}:{folders}")),
            executable: false,
        }],
    ))
}

/// How many of a source's names a finding lists.
const MAX_NAMES: usize = 40;

/// Each custom button: what it shows now, from one read of its source. Its command runs
/// only if it's your `own` config: one given to `--check` may be one you haven't read yet.
fn check_custom(machine: &Machine, config: &Config, own: bool) -> Vec<Finding> {
    config
        .all_rows()
        .flat_map(|(row, extras)| {
            (1..)
                .zip(extras)
                .map(move |(number, extra)| (row, number, extra))
        })
        .filter_map(|(row, number, extra): (&str, u32, &config::ExtraConfig)| {
            let button = extra.custom.as_ref()?;
            let shown = if row == config::MAIN_ROW {
                format!("custom (button {number})")
            } else {
                format!("custom (row {row}, button {number})")
            };
            let fixed = button.image.as_deref().filter(|image| !image.contains('{'));
            if let Some(Err(error)) = fixed.map(crate::picture::load) {
                return Some(problem(format!("{shown}: {error}")));
            }
            match &button.source {
                // Fixed text: nothing to check.
                CustomSource::None => return None,
                CustomSource::Command(_) if !own => {
                    return Some(note(format!(
                        "{shown}: its source_command wasn't run, as this isn't your own config"
                    )));
                }
                CustomSource::File(path) if !custom::expand_path(path).exists() => {
                    return Some(note(format!(
                        "{shown}: {} doesn't exist (yet?): it shows dashes until something \
                         writes it",
                        custom::expand_path(path).display()
                    )));
                }
                _ => {}
            }
            let reading = custom::read(&button.source, Some(&machine.search));
            let stale = reading.is_stale(button.stale);
            let data = match reading.data {
                Ok(data) => data,
                Err(error) => {
                    return Some(problem(format!("{shown}: can't read its values: {error}")));
                }
            };
            let mut missing = Vec::new();
            let face = custom::Face::new(button, &data, stale, custom::now(), &mut missing);
            if let Some(image) = button.image.as_deref().filter(|image| image.contains('{')) {
                let mut unknown = Vec::new();
                let image = custom::fill(image, &data, custom::now(), &mut unknown);
                if unknown.is_empty()
                    && !image.trim().is_empty()
                    && let Err(error) = crate::picture::load(&image)
                {
                    return Some(problem(format!("{shown}: {error}")));
                }
                missing.append(&mut unknown);
            }
            let mut text = format!("{shown}: \"{}\"", face.describe());
            if stale {
                text.push_str(", in grey, as its file is older than `stale`");
            }
            Some(if missing.is_empty() {
                good(text)
            } else {
                // What it could use instead, for a misspelled name.
                let names: Vec<&str> = data.keys().map(String::as_str).collect();
                let (listed, more) = names.split_at(names.len().min(MAX_NAMES));
                let more = match more.len() {
                    0 => String::new(),
                    count => format!(" and {count} more"),
                };
                note(format!(
                    "{text}; its source has no usable {} now",
                    missing.join(", ")
                ))
                .tell(if names.is_empty() {
                    "it gives no values at all".to_owned()
                } else {
                    format!("it has: {}{more}", listed.join(", "))
                })
            })
        })
        .collect()
}

// ---- At a glance -------------------------------------------------------------------------

/// What plain `fnstrip` says once it's set up, instead of checking everything (which runs
/// your buttons' commands). None if this fnstrip isn't the one set up as the renderer, such as
/// a new download: then it's here to be installed.
#[must_use]
pub fn at_a_glance() -> Option<String> {
    let config_home = env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".config")))?;
    let this = env::current_exe().ok()?;
    let directory = config_home.join("t1bridge");
    let stopped = crate::stop::is_stopped(&directory);
    let renderer = directory.join(if stopped { "renderer.off" } else { "renderer" });
    if !same_file(&renderer, &this) && !same_contents(&renderer, &this) {
        return None;
    }
    if stopped {
        return Some(format!(
            "fnstrip {} is stopped, and T1Bridge draws its own bar. To start it: fnstrip --start",
            crate::BUILD
        ));
    }
    let running = instance::holder().map(|holder| holder.version);
    Some(glance(crate::BUILD, running.as_deref()))
}

/// `running`: the version of the fnstrip that draws the bar, if one does.
fn glance(this: &str, running: Option<&str>) -> String {
    let state = match running {
        Some(version) if version == this => format!("fnstrip {this} is running."),
        Some(version) => format!(
            "fnstrip {this} is installed, but {version} is still running: restart it to change over."
        ),
        None => format!(
            "fnstrip {this} is set up, but isn't running: fnstrip --setup finds out why, and \
             offers to start it."
        ),
    };
    format!(
        "{state}\n\n\
         \x20 fnstrip --check      check everything\n\
         \x20 fnstrip --setup      check, and offer to fix what's missing\n\
         \x20 fnstrip --restart    restart the bar\n\
         \x20 fnstrip --help       all the options"
    )
}

// ---- Running it ------------------------------------------------------------------------------

/// Runs the checks in `mode`, with the config at `given` instead of the user's (`--check
/// <file>`). Returns whether everything needed was found.
#[must_use]
pub fn run(mode: Mode, given: Option<&Path>) -> bool {
    let mut machine = Machine::find(mode);
    let mut sections = Vec::new();
    if mode != Mode::Startup {
        sections.push(Section {
            title: "System",
            findings: describe_system(),
        });
        sections.push(Section {
            title: "T1Bridge",
            findings: check_t1bridge(&mut machine),
        });
    }
    // At startup the config's mistakes are already logged as it's read.
    let (findings, config) = check_config(&machine, given);
    if mode != Mode::Startup {
        sections.push(Section {
            title: "Config",
            findings,
        });
    }
    sections.push(Section {
        title: "Controls row",
        findings: check_controls(&mut machine),
    });
    let lock = check_lock(&machine, &config, given.is_none());
    if mode == Mode::Startup {
        if lock.level == Level::Problem {
            sections.push(Section {
                title: "Screen",
                findings: vec![lock],
            });
        }
    } else {
        sections.push(Section {
            title: "Screen",
            findings: screen_findings(&config, lock),
        });
    }
    let mut extras = check_extras(&mut machine, &config);
    if mode != Mode::Startup {
        // The renderer reads them itself, and logs what it can't.
        extras.extend(check_custom(&machine, &config, given.is_none()));
        if given.is_none() {
            extras.extend(check_commands(&mut machine, &config));
        }
    }
    sections.push(Section {
        title: "Extras row",
        findings: extras,
    });
    if !machine.missing.is_empty() {
        let command = machine.distro.install_command(&machine.missing);
        let names: Vec<&str> = machine.missing.iter().map(|tool| tool.command).collect();
        sections.push(Section {
            title: "To install",
            findings: vec![note(format!("missing: {}", names.join(", "))).tell(command)],
        });
    }
    let all_good = sections
        .iter()
        .flat_map(|section| &section.findings)
        .all(|finding| finding.level != Level::Problem);
    for finding in sections
        .iter_mut()
        .flat_map(|section| &mut section.findings)
    {
        finding.text = machine.shown(&finding.text);
        match &mut finding.fix {
            Some(Fix::Tell(text) | Fix::Offer { question: text, .. }) => {
                *text = machine.shown(text);
            }
            None => {}
        }
    }
    match mode {
        Mode::Startup => log(&machine, &sections),
        Mode::Report | Mode::Interactive => {
            print(&sections, mode);
            if mode == Mode::Interactive {
                fix(&mut machine, sections);
            } else if machine.needs_reload || machine.needs_restart {
                let reload = if machine.needs_reload {
                    "systemctl --user daemon-reload && "
                } else {
                    ""
                };
                println!("\nTo apply: {reload}systemctl --user restart {SERVICE}");
            }
        }
    }
    all_good
}

/// What the startup check finds missing (as the journal lines say it, without the fixes),
/// for the About page.
#[must_use]
pub fn startup_findings() -> Vec<String> {
    let mut machine = Machine::find(Mode::Startup);
    machine.test_lights = true;
    let config = Config::load_quietly();
    let mut findings = check_controls(&mut machine);
    findings.extend(check_extras(&mut machine, &config));
    let lock = check_lock(&machine, &config, true);
    findings.extend((lock.level == Level::Problem).then_some(lock));
    findings
        .into_iter()
        .filter(|finding| finding.level != Level::Good)
        .map(|finding| machine.shown(&finding.text))
        .collect()
}

fn log(machine: &Machine, sections: &[Section]) {
    for line in startup_lines(machine, sections) {
        eprintln!("{}", machine.shown(&line));
    }
}

/// What the renderer logs at start: each problem or note, with its fix, then where the
/// full report is; nothing when all is well.
fn startup_lines(machine: &Machine, sections: &[Section]) -> Vec<String> {
    let mut lines: Vec<String> = sections
        .iter()
        .flat_map(|section| &section.findings)
        .filter(|finding| finding.level != Level::Good)
        .map(|finding| {
            let fix = match &finding.fix {
                Some(Fix::Tell(command)) => format!("; {command}"),
                Some(Fix::Offer { .. }) => format!("; {}", machine.in_a_terminal()),
                None => String::new(),
            };
            format!("fnstrip: check: {}{fix}", finding.text)
        })
        .collect();
    if !lines.is_empty() {
        lines.push(format!(
            "fnstrip: check: for the full report, run {} --check",
            machine
                .this
                .as_deref()
                .map_or_else(|| "fnstrip".to_owned(), |path| path.display().to_string())
        ));
    }
    lines
}

struct Style {
    on: bool,
}

impl Style {
    fn paint(&self, code: &str, text: &str) -> String {
        if self.on {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }
}

fn print(sections: &[Section], mode: Mode) {
    let style = Style {
        on: io::stdout().is_terminal() && env::var_os("NO_COLOR").is_none(),
    };
    println!(
        "{}",
        style.paint(
            "1",
            &format!(
                "fnstrip {} (for T1Bridge {}): checking this machine",
                crate::BUILD,
                crate::T1BRIDGE
            )
        )
    );
    for section in sections {
        println!("\n{}", style.paint("1", section.title));
        for finding in &section.findings {
            let mark = match finding.level {
                Level::Good => style.paint("32", "✓"),
                Level::Note => style.paint("33", "!"),
                Level::Problem => style.paint("31", "✗"),
            };
            println!("  {mark} {}", crate::config::printable(&finding.text));
            match &finding.fix {
                Some(Fix::Tell(command)) => println!("      → {command}"),
                Some(Fix::Offer { .. }) if mode == Mode::Interactive => {
                    println!("      → fnstrip can do this for you (below)");
                }
                Some(Fix::Offer { .. }) => {
                    println!("      → run fnstrip --setup to set this up");
                }
                None => {}
            }
        }
    }
}

fn ask(question: &str) -> bool {
    print!("\n{question} [y/N] ");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    if io::stdin().lock().read_line(&mut answer).unwrap_or(0) == 0 {
        println!();
        return false;
    }
    matches!(answer.trim(), "y" | "Y" | "yes" | "Yes")
}

/// Asks about each offer, then about restarting the service.
fn fix(machine: &mut Machine, sections: Vec<Section>) {
    let offers: Vec<(String, Vec<Step>)> = sections
        .into_iter()
        .flat_map(|section| section.findings)
        .filter_map(|finding| match finding.fix {
            Some(Fix::Offer { question, steps }) => Some((question, steps)),
            _ => None,
        })
        .collect();
    let mut changed = false;
    for (question, steps) in offers {
        if !ask(&question) {
            continue;
        }
        for step in steps {
            match apply(&step) {
                Ok(done) => {
                    println!("  ✓ {}", machine.shown(&done));
                    changed = true;
                    if let Step::Write { path, .. } | Step::Link { path, .. } = &step
                        && machine.units().is_some_and(|units| path.starts_with(units))
                    {
                        machine.needs_reload = true;
                    }
                }
                Err(error) => {
                    println!("  ✗ {}", machine.shown(&error));
                    break;
                }
            }
        }
    }
    let service_found = machine.service.as_ref().is_some_and(Service::found);
    if !(changed || machine.needs_reload || machine.needs_restart) {
        if service_found {
            println!("\nNothing to change.");
        }
        return;
    }
    if !service_found {
        println!("\nOnce T1Bridge is installed, restart {SERVICE} to use this.");
        return;
    }
    if ask(&format!(
        "Restart {SERVICE} now, to apply this? (the bar goes blank for a moment)"
    )) {
        let reload = !machine.needs_reload || systemctl(&["daemon-reload"]);
        if reload && systemctl(&["restart", SERVICE]) {
            println!("  ✓ restarted; fnstrip --check says whether it's running");
        }
    } else {
        let reload = if machine.needs_reload {
            "systemctl --user daemon-reload && "
        } else {
            ""
        };
        println!("\nTo apply it later: {reload}systemctl --user restart {SERVICE}");
    }
}

fn systemctl(arguments: &[&str]) -> bool {
    let status = Command::new("systemctl")
        .arg("--user")
        .args(arguments)
        .stdin(Stdio::null())
        .status();
    match status {
        Ok(status) if status.success() => true,
        Ok(status) => {
            println!(
                "  ✗ systemctl --user {} failed ({status})",
                arguments.join(" ")
            );
            false
        }
        Err(error) => {
            println!("  ✗ systemctl: {error}");
            false
        }
    }
}

fn apply(step: &Step) -> Result<String, String> {
    let parent = |path: &Path| -> Result<(), String> {
        match path.parent() {
            Some(parent) => {
                fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))
            }
            None => Ok(()),
        }
    };
    match step {
        Step::Write {
            path,
            text,
            executable,
        } => {
            parent(path)?;
            let mode = if *executable { 0o755 } else { 0o644 };
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(path)
                .and_then(|mut file| file.write_all(text.as_bytes()))
                .map_err(|error| format!("{}: {error}", path.display()))?;
            Ok(format!("wrote {}", path.display()))
        }
        Step::InstallSelf { to } => {
            parent(to)?;
            let this = env::current_exe().map_err(|error| format!("this program: {error}"))?;
            // A new file renamed into place: a running copy keeps its own until it restarts.
            let mut temporary = to.clone().into_os_string();
            temporary.push(".new");
            let temporary = PathBuf::from(temporary);
            fs::copy(&this, &temporary)
                .and_then(|_| fs::set_permissions(&temporary, fs::Permissions::from_mode(0o755)))
                .and_then(|()| fs::rename(&temporary, to))
                .map_err(|error| {
                    let _ = fs::remove_file(&temporary);
                    format!("{}: {error}", to.display())
                })?;
            Ok(format!("installed {}", to.display()))
        }
        Step::Link { path, target } => {
            parent(path)?;
            symlink(target, path).map_err(|error| format!("{}: {error}", path.display()))?;
            Ok(format!("linked {} → {}", path.display(), target.display()))
        }
    }
}

/// The report as text, for tests.
#[cfg(test)]
fn render(sections: &[Section]) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for section in sections {
        let _ = writeln!(text, "{}", section.title);
        for finding in &section.findings {
            let _ = writeln!(text, "{:?} {}", finding.level, finding.text);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_distro_from_os_release() {
        assert_eq!(
            Distro::from_os_release("ID=omarchy\nID_LIKE=arch\n"),
            Distro::Arch
        );
        assert_eq!(
            Distro::from_os_release("ID=ubuntu\nID_LIKE=debian\n"),
            Distro::Debian
        );
        assert_eq!(
            Distro::from_os_release("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n"),
            Distro::Fedora
        );
        assert_eq!(Distro::from_os_release("ID=nixos\n"), Distro::Other);
    }

    #[test]
    fn names_each_distros_packages() {
        let tools = [WPCTL, PW_RECORD];
        assert_eq!(
            Distro::Arch.install_command(&tools),
            "sudo pacman -S --needed pipewire wireplumber"
        );
        assert_eq!(
            Distro::Debian.install_command(&tools),
            "sudo apt install pipewire-bin wireplumber"
        );
        assert_eq!(
            Distro::Fedora.install_command(&[FFMPEG, DBUS_MONITOR]),
            "sudo dnf install dbus-tools ffmpeg-free"
        );
    }

    #[test]
    fn reads_the_services_environment() {
        let service = Service::parse(
            "LoadState=loaded\nActiveState=active\nMainPID=42\n\
             Environment=T1BRIDGE_DESKTOP_PROVIDER=/home/u/.local/bin/p \"PATH=/a b:/usr/bin\"\n",
        );
        assert!(service.found());
        assert_eq!(service.main_pid, 42);
        assert_eq!(
            service.variable(PROVIDER_ENVIRONMENT),
            Some("/home/u/.local/bin/p")
        );
        assert_eq!(service.variable("PATH"), Some("/a b:/usr/bin"));
        assert!(!Service::parse("LoadState=not-found\n").found());
    }

    #[test]
    fn a_bar_stopped_by_logging_out_is_offered_a_start_with_every_login() {
        let home = env::temp_dir().join(format!("fnstrip-login-{}", std::process::id()));
        let mut machine = Machine::find(Mode::Report);
        machine.config_home = Some(home.join(".config"));
        machine.needs_reload = false;
        let shown = |state: &str, wanted_by: &str| {
            Some(Service::parse(&format!(
                "LoadState=loaded\nActiveState={state}\nWantedBy={wanted_by}\nFragmentPath=/usr/lib/t1-touchbar.service\n"
            )))
        };
        machine.service = shown("inactive", "default.target graphical-session.target");
        assert!(check_login_start(&mut machine).is_none());
        // Nothing to say while the bar runs, or if the service was never enabled.
        machine.service = shown("active", "default.target");
        assert!(check_login_start(&mut machine).is_none());
        machine.service = shown("inactive", "");
        assert!(check_login_start(&mut machine).is_none());
        machine.service = Some(Service::parse("LoadState=not-found\n"));
        assert!(check_login_start(&mut machine).is_none());

        machine.service = shown("inactive", "default.target");
        let finding = check_login_start(&mut machine).unwrap();
        assert_eq!(finding.level, Level::Note);
        let Some(Fix::Offer { steps, .. }) = finding.fix else {
            panic!("no offer");
        };
        apply(&steps[0]).unwrap();
        let link =
            home.join(".config/systemd/user/graphical-session.target.wants/t1-touchbar.service");
        assert_eq!(
            fs::read_link(link).unwrap(),
            Path::new("/usr/lib/t1-touchbar.service")
        );
        // Made, but not loaded: say so rather than offer it again.
        assert!(!machine.needs_reload);
        let finding = check_login_start(&mut machine).unwrap();
        fs::remove_dir_all(&home).unwrap();
        assert!(finding.fix.is_none() && machine.needs_reload);
    }

    #[test]
    fn a_glance_says_whether_the_bar_runs() {
        let running = glance("0.7.0", Some("0.7.0"));
        assert!(
            running.starts_with("fnstrip 0.7.0 is running.\n"),
            "{running}"
        );
        let older = glance("0.7.0", Some("0.6.0"));
        assert!(older.contains("0.6.0 is still running"), "{older}");
        let stopped = glance("0.7.0", None);
        assert!(
            stopped.contains("isn't running: fnstrip --setup"),
            "{stopped}"
        );
        for text in [running, older, stopped] {
            assert!(text.contains("\n  fnstrip --check "), "{text}");
        }
    }

    #[test]
    fn key_remappers_are_named() {
        let programs = |names: &[&str]| {
            names
                .iter()
                .map(|&name| name.to_owned())
                .collect::<Vec<_>>()
        };
        assert!(check_key_remappers(&programs(&["bash", "systemd", "mykeyd"])).is_none());
        let finding = check_key_remappers(&programs(&["bash", "input-remapper-"])).unwrap();
        assert_eq!(finding.level, Level::Note);
        assert!(finding.text.starts_with("input-remapper is running"));
        // This test is running, so the list isn't empty.
        assert!(!running_programs().is_empty());
    }

    #[test]
    fn finds_the_program_a_command_starts() {
        assert_eq!(first_program("webcam toggle"), Some("webcam"));
        assert_eq!(first_program("A=1 B_2=x wg-toggle"), Some("wg-toggle"));
        for other in [
            "",
            "  ",
            "~/bin/x",
            "/usr/bin/x",
            "$HOME/x",
            "'a b'",
            "(x)",
            "A=1",
        ] {
            assert_eq!(first_program(other), None, "{other}");
        }
    }

    #[test]
    fn commands_the_bar_cannot_find_are_offered_a_path() {
        let home = env::temp_dir().join(format!("fnstrip-path-{}", std::process::id()));
        let bin = home.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("my-toggle"), "").unwrap();
        fs::set_permissions(bin.join("my-toggle"), fs::Permissions::from_mode(0o755)).unwrap();
        let mut machine = Machine::find(Mode::Report);
        machine.config_home = Some(home.join(".config"));
        machine.service = Some(Service::default());
        let (config, problems) = Config::parse(
            "[[extras]]\nicon = \"vpn\"\ncommand = \"my-toggle on\"\nstatus = \"nowhere-at-all\"\n",
        );
        assert!(problems.is_empty());
        let ours = bin.as_os_str();

        // On the bar's PATH too: nothing to say. Nor about what isn't found anywhere.
        let both = format!("/none:{}", bin.display());
        assert!(commands_finding(&mut machine, &config, ours, &both).is_none());

        let finding = commands_finding(&mut machine, &config, ours, "/none").unwrap();
        assert!(
            finding.text.contains("use my-toggle, which"),
            "{}",
            finding.text
        );
        let Some(Fix::Offer { steps, .. }) = finding.fix else {
            panic!("no offer");
        };
        let [Step::Write { path, text, .. }] = steps.as_slice() else {
            panic!("{steps:?}");
        };
        assert!(path.ends_with("t1-touchbar.service.d/fnstrip-path.conf"));
        assert_eq!(
            *text,
            format!("[Service]\nEnvironment=\"PATH=/none:{}\"\n", bin.display())
        );

        // A PATH someone set is theirs to change.
        machine.service = Some(Service::parse("Environment=PATH=/none\n"));
        let finding = commands_finding(&mut machine, &config, ours, "/none").unwrap();
        fs::remove_dir_all(&home).unwrap();
        assert!(matches!(finding.fix, Some(Fix::Tell(_))));
    }

    #[test]
    fn a_path_is_escaped_for_systemd() {
        assert_eq!(
            path_drop_in("/a b/%h:/c\"d\\e"),
            "[Service]\nEnvironment=\"PATH=/a b/%%h:/c\\\"d\\\\e\"\n"
        );
    }

    #[test]
    fn config_problems_are_listed_by_line() {
        let directory = env::temp_dir().join(format!("fnstrip-doctor-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("config.toml");
        fs::write(&path, "theme = \"nope\"\n[[extras]]\nicon = \"cpu\"\n").unwrap();
        let machine = Machine::find(Mode::Report);
        let (findings, config) = check_config(&machine, Some(&path));
        fs::remove_dir_all(&directory).unwrap();
        let text = render(&[Section {
            title: "Config",
            findings,
        }]);
        assert!(text.contains("extras: cpu"), "{text}");
        assert!(text.contains("Problem line 1: "), "{text}");
        assert_eq!(config.extras.len(), 1);
    }

    #[test]
    fn startup_logs_only_whats_missing_with_its_fix() {
        let mut machine = Machine::find(Mode::Startup);
        machine.provider = None;
        let sections = vec![Section {
            title: "Controls row",
            findings: vec![
                good("display brightness: x"),
                check_provider(&mut machine),
                problem("temp: no sensor").tell("sudo modprobe coretemp"),
            ],
        }];
        let lines = startup_lines(&machine, &sections);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].starts_with("fnstrip: check: no desktop provider"));
        assert!(
            lines[0].contains("in a terminal to set this up"),
            "{lines:?}"
        );
        assert_eq!(
            lines[1],
            "fnstrip: check: temp: no sensor; sudo modprobe coretemp"
        );
        assert!(lines[2].ends_with(" --check"));
        let quiet = [Section {
            title: "Controls row",
            findings: vec![good("fine")],
        }];
        assert!(startup_lines(&machine, &quiet).is_empty());
    }

    #[test]
    fn startup_check_runs_without_systemd_or_questions() {
        let _ = run(Mode::Startup, None);
    }

    #[test]
    fn says_whether_the_bar_can_lock() {
        let level = |answer| lock_finding(answer, Some("sway")).level;
        let failed = Err("no".to_owned());
        assert_eq!(level(None), Level::Note);
        assert_eq!(level(Some((lock::Source::Command, failed))), Level::Problem);
        assert_eq!(level(Some((lock::Source::Hyprland, Ok(true)))), Level::Good);
        assert_eq!(level(Some((lock::Source::Logind, Ok(false)))), Level::Note);
    }

    #[test]
    fn a_folder_or_plain_file_in_the_providers_place_is_named_not_built_on() {
        let home = env::temp_dir().join(format!("fnstrip-provider-{}", std::process::id()));
        let script = home.join(".local/bin").join(PROVIDER_NAME);
        fs::create_dir_all(&script).unwrap();
        let mut machine = Machine::find(Mode::Report);
        machine.home = Some(home.clone());
        machine.config_home = Some(home.join(".config"));
        let fix = |finding: &Finding| match &finding.fix {
            Some(Fix::Tell(command)) => command.clone(),
            Some(Fix::Offer { .. }) => "offer".to_owned(),
            None => String::new(),
        };

        machine.provider = None;
        let folder = check_provider(&mut machine);
        machine.provider = Some(script.clone().into_os_string());
        let folder_set = check_provider(&mut machine);
        fs::remove_dir(&script).unwrap();
        let missing_set = check_provider(&mut machine);
        fs::write(&script, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).unwrap();
        let plain = check_provider(&mut machine);
        fs::remove_file(&script).unwrap();
        machine.provider = None;
        let absent = check_provider(&mut machine);
        fs::remove_dir_all(&home).unwrap();

        for finding in [&folder, &folder_set] {
            assert!(finding.text.contains("is a folder"), "{finding:?}");
            assert!(fix(finding).contains("mv "), "{finding:?}");
        }
        assert!(missing_set.text.contains("is missing"), "{missing_set:?}");
        assert!(plain.text.contains("isn't executable"), "{plain:?}");
        assert!(fix(&plain).starts_with("chmod +x "), "{plain:?}");
        assert_eq!(fix(&missing_set), "offer");
        assert_eq!(fix(&absent), "offer");
    }

    #[test]
    fn a_modified_build_is_named_as_one() {
        let release = build_finding(true, "0.6.0", "0123456789abcdef");
        assert_eq!(release.level, Level::Good);
        assert!(
            release.text.contains("release's source"),
            "{}",
            release.text
        );
        let modified = build_finding(false, "0.6.0", "0123456789abcdef");
        assert_eq!(modified.level, Level::Note);
        assert!(
            modified
                .text
                .starts_with("fnstrip 0.6.0+modified.0123456789abcdef"),
            "{}",
            modified.text
        );
        let development = build_finding(false, "0.7.0-dev", "0123456789abcdef");
        assert_eq!(development.level, Level::Good);
        assert!(
            development
                .text
                .starts_with("fnstrip 0.7.0-dev+0123456789abcdef: a development build"),
            "{}",
            development.text
        );
    }

    #[test]
    fn names_the_distro_with_its_version_once() {
        let name = |text| distro_name(text).unwrap();
        assert_eq!(
            name("NAME=\"Linux Mint\"\nVERSION_ID=\"23\"\nPRETTY_NAME=\"Linux Mint 23\"\n"),
            "Linux Mint 23"
        );
        assert_eq!(
            name("PRETTY_NAME=\"Omarchy\"\nVERSION_ID=\"4.6.1\"\n"),
            "Omarchy 4.6.1"
        );
        assert_eq!(name("NAME=Arch\n"), "Arch");
        assert_eq!(distro_name("ID=x\n"), None);
    }

    #[test]
    fn finds_t1bridges_version_and_says_when_it_differs() {
        let sources = env::temp_dir().join(format!("fnstrip-sources-{}", std::process::id()));
        for name in ["linux-7.0.0", "t1bridge-dkms-0.1.9", "t1bridge-dkms-0.1.12"] {
            fs::create_dir_all(sources.join(name)).unwrap();
        }
        let found = t1bridge_version(&sources);
        fs::remove_dir_all(&sources).unwrap();
        assert_eq!(found, Some([0, 1, 12]));
        assert_eq!(t1bridge_version(&sources), None);

        let same = parse_version(crate::T1BRIDGE);
        assert!(same.is_some());
        assert_eq!(check_t1bridge_version(same).level, Level::Good);
        let newer = check_t1bridge_version(Some([9, 0, 0]));
        assert_eq!(newer.level, Level::Note);
        assert!(newer.text.contains("v9.0.0, but"), "{newer:?}");
        assert_eq!(check_t1bridge_version(None).level, Level::Note);
    }

    #[test]
    fn several_backlights_are_listed() {
        let device = |name: &str| Path::new("/sys/class/backlight").join(name);
        assert!(check_other_backlights(&[]).is_none());
        assert!(check_other_backlights(&[device("gmux_backlight")]).is_none());
        let two = [device("acpi_video0"), device("intel_backlight")];
        let finding = check_other_backlights(&two).unwrap();
        assert!(
            finding.text.contains("backlights: intel_backlight."),
            "{finding:?}"
        );
        assert!(finding.text.contains("uses acpi_video0"), "{finding:?}");
    }

    #[test]
    fn a_provider_is_run_not_just_found() {
        let directory = env::temp_dir().join(format!("fnstrip-run-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(PROVIDER_NAME);
        let check = |script: &str| {
            // Moved into place: a file still open for writing can't be run.
            let new = directory.join("new");
            fs::write(&new, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
            fs::rename(&new, &path).unwrap();
            let state = desktop_provider::test(&path, OsStr::new("/service/path"));
            tested_provider(
                &path,
                true,
                state
                    .map(|state| state.capabilities)
                    .map_err(|error| error.to_string()),
            )
        };
        let volume = check(
            "# fnstrip-retry\n[ \"$PATH\" = /service/path ] && echo T1BRIDGE-DESKTOP 1 1 40 0",
        );
        let both = check("# fnstrip-retry\necho T1BRIDGE-DESKTOP 1 3 40 0");
        let older = check("echo T1BRIDGE-DESKTOP 1 3 40 0");
        let silent = check("echo T1BRIDGE-DESKTOP 1 2 - -");
        let broken = check("exit 1");
        fs::remove_dir_all(&directory).unwrap();
        assert_eq!(volume.level, Level::Good, "{volume:?}");
        assert!(volume.text.contains("no media player"), "{volume:?}");
        assert!(both.text.contains("volume and media work"), "{both:?}");
        assert_eq!(older.level, Level::Note);
        assert!(older.text.contains("older version"), "{older:?}");
        assert_eq!(silent.level, Level::Problem);
        assert!(
            silent.text.contains("can't control the volume"),
            "{silent:?}"
        );
        assert_eq!(broken.level, Level::Problem);
        assert!(broken.text.contains("doesn't work"), "{broken:?}");
    }

    /// Runs fnstrip's provider with stand-ins for the programs it calls.
    #[test]
    fn the_provider_starts_a_stopped_fnstrip_again_three_times() {
        let directory = env::temp_dir().join(format!("fnstrip-retry-{}", std::process::id()));
        let bin = directory.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let log = directory.join("log");
        for (name, script) in [
            ("systemctl", "cat \"$XDG_RUNTIME_DIR/state\""),
            ("systemd-run", "echo \"run $*\" >> \"$XDG_RUNTIME_DIR/log\""),
            (
                "notify-send",
                "echo \"notify $*\" >> \"$XDG_RUNTIME_DIR/log\"",
            ),
        ] {
            let path = bin.join(name);
            fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut path = bin.into_os_string();
        path.push(":");
        path.push(env::var_os("PATH").unwrap());
        let fall_back = |state: &str, reason: &str| {
            fs::write(directory.join("state"), state).unwrap();
            let _ = fs::remove_file(&log);
            let status = Command::new("sh")
                .args(["-c", PROVIDER_SCRIPT, "provider", "v1"])
                .args(["notify-renderer-fallback", reason])
                .env("PATH", &path)
                .env("XDG_RUNTIME_DIR", &directory)
                .status()
                .unwrap();
            assert!(status.success(), "{state} {reason}: {status}");
            fs::read_to_string(&log).unwrap()
        };
        let stopping = fall_back("deactivating", "selection-exited");
        let unavailable = fall_back("active", "selection-unavailable");
        let tries: Vec<String> = (0..4)
            .map(|_| fall_back("active", "selection-exited"))
            .collect();
        // Half an hour later.
        fs::write(directory.join("fnstrip-retries"), "1000\n1010\n1020\n").unwrap();
        let later = fall_back("active", "selection-exited");
        fs::remove_dir_all(&directory).unwrap();
        for once in tries[..3].iter().chain([&later]) {
            assert!(
                once.contains("try-restart t1-touchbar.service"),
                "{tries:?}"
            );
            assert!(once.contains("in 10 seconds"), "{once}");
        }
        for never in [&tries[3], &stopping, &unavailable] {
            assert!(!never.contains("run --user"), "{never}");
            assert!(never.contains("notify"), "{never}");
        }
    }

    #[test]
    fn custom_buttons_are_checked_from_their_source() {
        let directory = env::temp_dir().join(format!("fnstrip-check-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let file = directory.join("status");
        fs::write(&file, "used=42\n").unwrap();
        let machine = Machine::find(Mode::Report);
        let check = |source: &str, own: bool| {
            let (config, problems) = Config::parse(&format!(
                "[[extras]]\nicon = \"cpu\"\n[[extras]]\nicon = \"custom\"\n{source}\n\
                 label = \"disk\"\nbar1 = \"{{used}}\"\n"
            ));
            assert!(problems.is_empty(), "{problems:?}");
            check_custom(&machine, &config, own).remove(0)
        };
        let good = check(&format!("source = \"{}\"", file.display()), false);
        let absent = check(&format!("source = \"{}x\"", file.display()), true);
        fs::remove_dir_all(&directory).unwrap();
        assert_eq!(good.level, Level::Good);
        assert!(good.text.contains("button 2): \"disk; 42%\""), "{good:?}");
        assert_eq!(absent.level, Level::Note);
        let not_run = check("source_command = \"exit 1\"", false);
        assert!(not_run.text.contains("wasn't run"), "{not_run:?}");
        let failing = check("source_command = \"exit 1\"", true);
        assert_eq!(failing.level, Level::Problem);
        let lacking = check("source_command = \"echo a=1\"", true);
        assert_eq!(lacking.level, Level::Note);
        assert!(lacking.text.contains("no usable used"), "{lacking:?}");
    }

    #[test]
    fn the_home_directory_is_shown_as_a_tilde() {
        let homes = [PathBuf::from("/home/ann"), PathBuf::from("/data/ann/")];
        for (text, shown) in [
            (
                "/home/ann/.config/x → /data/ann/.local/bin/fnstrip",
                "~/.config/x → ~/.local/bin/fnstrip",
            ),
            ("(/home/ann/a) in /home/ann", "(~/a) in ~"),
            ("chmod +x '/home/ann/my bin/x'", "chmod +x ~/'my bin/x'"),
            (
                "/home/anna/x /mnt/home/ann/x /sys/class/leds",
                "/home/anna/x /mnt/home/ann/x /sys/class/leds",
            ),
        ] {
            assert_eq!(shorten_home(text, &homes), shown);
        }
        assert_eq!(shorten_home("/usr/bin", &[PathBuf::from("/")]), "/usr/bin");
    }

    /// Elsewhere than on Hyprland these are worth knowing, but nothing's broken.
    #[test]
    fn what_a_desktop_cant_do_is_a_note_not_a_problem() {
        let auto = TouchActivity::Auto;
        assert_eq!(touch_finding(&auto, true, None).level, Level::Good);
        let elsewhere = touch_finding(&auto, false, Some("GNOME"));
        assert_eq!(elsewhere.level, Level::Note);
        assert!(elsewhere.text.contains("GNOME"));
        assert_eq!(
            touch_finding(&TouchActivity::Off, false, None).level,
            Level::Good
        );
        assert_eq!(dark_finding(true, None).level, Level::Note);
        assert_eq!(dark_finding(true, Some(true)).level, Level::Good);
        assert_eq!(dark_finding(false, None).level, Level::Good);
        let mut config = Config::default();
        assert!(
            saver_finding(&config, None, false, None)
                .text
                .contains("off (from")
        );
        let mut choice = Choice::of(&config);
        choice.on = true;
        let finding = saver_finding(&config, Some(&choice), true, None);
        assert!(finding.text.contains("plasma, chosen on the bar"));
        config.screensaver = Some((config::SaverArt::Plasma, 100));
        let level = |config: &Config, hyprland| saver_finding(config, None, hyprland, None).level;
        assert_eq!(level(&config, true), Level::Good);
        assert_eq!(level(&config, false), Level::Note);
        config.screensaver_status = Some("true".to_owned());
        assert_eq!(level(&config, false), Level::Good);
    }

    #[test]
    fn the_provider_script_is_the_one_in_contrib() {
        assert!(PROVIDER_SCRIPT.starts_with("#!/bin/sh"));
        assert!(DROP_IN.contains(PROVIDER_NAME));
    }
}
