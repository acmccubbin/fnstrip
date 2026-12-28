//! Tells the desktop that someone's at the computer while they touch the bar. Its touches
//! aren't input to the desktop, which would otherwise start the screensaver, lock or turn the
//! screen off under a finger that's moving a slider.
//!
//! Hyprland has a request that starts its idle timers afresh, as any input does; it types
//! nothing. Omarchy's screensaver doesn't end by that, only by a key, the mouse or a signal, so
//! it's also told to end. Other desktops need a command (`touch_activity`).

use std::process::{Command, Stdio};
use std::sync::mpsc::{self, SyncSender};
use std::thread;

use crate::config::TouchActivity;
use crate::lock::{ask_command, hyprland};

/// As Hyprland takes it with a Lua config, and with the older kind.
const HYPRLAND: [&str; 2] = ["dispatch hl.dsp.force_idle(0)", "dispatch forceidle 0"];

/// Omarchy's screensaver, as Hyprland's list of layers names it, and its program.
const OMARCHY_SAVER: (&str, &str) = ("org.omarchy.screensaver", "omarchy-screensaver");

/// Handle to the thread that tells: Hyprland can take a while to answer, as when it turns the
/// screen on. Dropped, it ends.
pub(crate) struct Activity {
    sender: SyncSender<()>,
}

impl Activity {
    /// None if the config turned it off, or there's no thread to be had.
    pub(crate) fn start(how: &TouchActivity) -> Option<Self> {
        match how.clone() {
            TouchActivity::Off => None,
            TouchActivity::Auto => Self::with(use_hyprland),
            TouchActivity::Command(command) => {
                Self::with(move || ask_command(&command, None).map(|_| ()))
            }
        }
    }

    pub(crate) fn with(
        mut tell: impl FnMut() -> Result<(), String> + Send + 'static,
    ) -> Option<Self> {
        // One waiting is enough: they all say the same.
        let (sender, receiver) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("fnstrip-activity".into())
            .spawn(move || {
                let mut failed = false;
                while receiver.recv().is_ok() {
                    let told = tell();
                    if let Err(error) = &told
                        && !failed
                    {
                        eprintln!(
                            "fnstrip: touch_activity: can't tell the desktop that the bar is in use: {error}"
                        );
                    }
                    failed = told.is_err();
                }
            })
            .map_err(|error| eprintln!("fnstrip: touch_activity: {error}"))
            .ok()?;
        Some(Self { sender })
    }

    /// The bar is being touched. Doesn't wait.
    pub(crate) fn tell(&self) {
        let _ = self.sender.try_send(());
    }
}

fn use_hyprland() -> Result<(), String> {
    let told = tell_hyprland();
    end_omarchys_screensaver();
    told
}

/// As Omarchy itself ends it. No other program is ever told to: elsewhere, what shows a
/// screensaver may be the whole desktop shell.
fn end_omarchys_screensaver() {
    let pids = hyprland("j/layers", |answer| {
        Some(layer_pids(&answer, OMARCHY_SAVER.0))
    });
    for pid in pids.unwrap_or_default() {
        let program = std::fs::read_link(format!("/proc/{pid}/exe"));
        if program.is_ok_and(|program| program.file_name() == Some(OMARCHY_SAVER.1.as_ref())) {
            let ended = Command::new("kill")
                .arg(pid.to_string())
                .stdin(Stdio::null())
                .status();
            if let Err(error) = ended {
                eprintln!("fnstrip: touch_activity: can't end the screensaver: {error}");
            }
        }
    }
}

/// The programs that show a layer with this name; one can have a layer on each screen.
fn layer_pids(layers: &str, name: &str) -> Vec<u32> {
    let mut pids: Vec<u32> = layers
        .split('{')
        .filter(|layer| {
            let mut quoted = layer.split('"').skip_while(|text| *text != "namespace");
            quoted.nth(2) == Some(name)
        })
        .filter_map(|layer| {
            let pid = layer.split_once("\"pid\":")?.1.trim_start();
            let end = pid.find(|c: char| !c.is_ascii_digit()).unwrap_or(pid.len());
            pid[..end].parse().ok()
        })
        .filter(|pid| *pid > 1)
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// Without Hyprland there's nobody to tell, which is no error.
fn tell_hyprland() -> Result<(), String> {
    let mut refusal = None;
    for request in HYPRLAND {
        match hyprland(request, Some) {
            Some(answer) if answer.trim() == "ok" => return Ok(()),
            Some(answer) => refusal = answer.lines().next().map(str::to_owned),
            None => return Ok(()),
        }
    }
    Err(format!("Hyprland says {:?}", refusal.unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn telling_never_waits_and_a_failure_doesnt_end_it() {
        let (said, heard) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let activity = Activity::with(move || {
            said.send(()).unwrap();
            let _ = wait.recv();
            Err("test".to_owned())
        })
        .unwrap();
        for _ in 0..50 {
            activity.tell();
        }
        let second = Duration::from_secs(1);
        assert!(heard.recv_timeout(second).is_ok());
        activity.tell();
        go.send(()).unwrap();
        assert!(heard.recv_timeout(second).is_ok(), "the one that waited");
        go.send(()).unwrap();
        assert!(heard.recv_timeout(Duration::from_millis(100)).is_err());
        activity.tell();
        assert!(heard.recv_timeout(second).is_ok());
    }

    #[test]
    fn finds_only_omarchys_screensaver() {
        let layers = r#"{"eDP-1": {"levels": {"0": [
            {"address": "0x1", "x": 0, "namespace": "omarchy-background", "pid": 17}], "3": [
            {"address": "0x2", "x": 0, "namespace": "org.omarchy.screensaver", "pid": 23}]}},
            "DP-1": {"levels": {"3": [
            {"pid": 23, "namespace": "org.omarchy.screensaver"},
            {"namespace": "my-screensaver", "pid": 31},
            {"namespace": "org.omarchy.screensaver", "pid": -1}]}}}"#;
        assert_eq!(layer_pids(layers, OMARCHY_SAVER.0), [23]);
        assert!(layer_pids("", OMARCHY_SAVER.0).is_empty());
    }

    #[test]
    fn off_tells_nobody() {
        assert!(Activity::start(&TouchActivity::Off).is_none());
    }
}
