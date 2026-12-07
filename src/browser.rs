//! Opens a web page (the About page's link to the project) in a new tab of the default
//! browser, without holding up the bar.
//!
//! The default browser's desktop entry gives the command, which a running browser takes as
//! "open a tab" (and Omarchy's launcher in its place also brings the browser forward). No
//! entry: `xdg-open`. The browser starts through `systemd-run --user`, so it's neither a
//! child of fnstrip nor part of t1bridge's service: restarting either leaves it open.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;

/// Opens `url` in the background; problems go to the log.
pub(crate) fn open(url: &'static str) {
    let spawned = thread::Builder::new()
        .name("fnstrip-browser".into())
        .spawn(move || {
            let command = command_for(url);
            eprintln!("fnstrip: opening {url}: {}", command.join(" "));
            if !run_detached(&command) {
                eprintln!("fnstrip: couldn't open {url}");
            }
        });
    if let Err(error) = spawned {
        eprintln!("fnstrip: couldn't open {url}: {error}");
    }
}

/// The command line that opens `url` in the default browser.
fn command_for(url: &str) -> Vec<String> {
    output("xdg-settings", &["get", "default-web-browser"])
        .and_then(|entry| desktop_exec(&entry))
        .map_or_else(|| xdg_open(url), |exec| vec![exec, url.to_owned()])
}

fn xdg_open(url: &str) -> Vec<String> {
    vec!["xdg-open".to_owned(), url.to_owned()]
}

/// The command (first word of `Exec=`) of desktop entry `id`, from the XDG data dirs.
fn desktop_exec(id: &str) -> Option<String> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    let dirs = home.into_iter().chain(system.split(':').map(PathBuf::from));
    for dir in dirs {
        let Ok(text) = std::fs::read_to_string(dir.join("applications").join(id.trim())) else {
            continue;
        };
        return exec_command(&text);
    }
    None
}

/// The first word of the `[Desktop Entry]` section's `Exec=`, past any `env VAR=…`.
fn exec_command(entry: &str) -> Option<String> {
    let mut in_main = false;
    for line in entry.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
        } else if in_main && let Some(exec) = line.strip_prefix("Exec=") {
            return exec
                .split_whitespace()
                .find(|word| *word != "env" && !word.contains('='))
                .map(|word| word.trim_matches('"').to_owned());
        }
    }
    None
}

/// Runs `command` outside fnstrip (see the module notes), else directly.
fn run_detached(command: &[String]) -> bool {
    let detached = Command::new("systemd-run")
        .args(["--user", "--quiet", "--collect", "--"])
        .args(command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if detached.is_ok_and(|status| status.success()) {
        return true;
    }
    let Some((program, arguments)) = command.split_first() else {
        return false;
    };
    Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn output(program: &str, arguments: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success() && !text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_command_from_a_desktop_entry() {
        let entry = "[Desktop Entry]\nName=Chrome\nExec=/usr/bin/google-chrome-stable %U\n\
                     [Desktop Action new-window]\nExec=other --new-window\n";
        assert_eq!(
            exec_command(entry).as_deref(),
            Some("/usr/bin/google-chrome-stable")
        );
        let wrapped = "[Desktop Entry]\nExec=env MOZ_ENABLE_WAYLAND=1 firefox %u\n";
        assert_eq!(exec_command(wrapped).as_deref(), Some("firefox"));
        assert_eq!(exec_command("[Desktop Entry]\nName=x\n"), None);
    }
}
