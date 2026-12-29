//! `fnstrip --stop` and `--start`: `T1Bridge`'s own bar for a while, and back.
//!
//! `T1Bridge` starts whatever `~/.config/t1bridge/renderer` is, once, and draws its own bar if
//! that's missing. So stopping is putting the link aside, as `renderer.off` beside it, and
//! restarting `T1Bridge`'s service. Nothing else changes, and it lasts until `--start`.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use crate::instance;

const SERVICE: &str = "t1-touchbar.service";
const LINK: &str = "renderer";
const ASIDE: &str = "renderer.off";

/// What's at one of the two places.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Found {
    Nothing,
    Fnstrip,
    Other,
}

fn look(path: &Path) -> Found {
    if fs::symlink_metadata(path).is_err() {
        return Found::Nothing;
    }
    // Where it leads, or if that's gone, where it says.
    let target = fs::canonicalize(path).or_else(|_| fs::read_link(path));
    let named = target.is_ok_and(|target| {
        target
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.starts_with("fnstrip"))
    });
    if named { Found::Fnstrip } else { Found::Other }
}

/// Whether `--stop` put fnstrip aside in `directory` (`~/.config/t1bridge`).
pub(crate) fn is_stopped(directory: &Path) -> bool {
    look(&directory.join(LINK)) == Found::Nothing && look(&directory.join(ASIDE)) == Found::Fnstrip
}

/// Whether `--stop` was the last thing done, on this machine.
#[must_use]
pub fn stopped() -> bool {
    directory().is_some_and(|directory| is_stopped(&directory))
}

fn directory() -> Option<PathBuf> {
    let config = env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".config")))?;
    Some(config.join("t1bridge"))
}

fn move_link(directory: &Path, from: &str, to: &str) -> Result<(), String> {
    fs::rename(directory.join(from), directory.join(to))
        .map_err(|error| format!("{}: {error}", directory.join(from).display()))
}

/// Puts the link aside. False: it was already.
fn put_aside(directory: &Path) -> Result<bool, String> {
    let link = directory.join(LINK);
    let aside = directory.join(ASIDE);
    match (look(&link), look(&aside)) {
        (Found::Fnstrip, Found::Nothing) => move_link(directory, LINK, ASIDE).map(|()| true),
        (Found::Nothing, Found::Fnstrip) => Ok(false),
        (Found::Fnstrip, _) => Err(format!(
            "{} is in the way: move or delete it first",
            aside.display()
        )),
        (Found::Other, _) => Err(format!(
            "{} is another renderer, not fnstrip: left as it is",
            link.display()
        )),
        (Found::Nothing, _) => Err("fnstrip isn't set up, so there's nothing to stop".to_owned()),
    }
}

/// Puts the link back. False: it was there already.
fn put_back(directory: &Path) -> Result<bool, String> {
    let link = directory.join(LINK);
    match (look(&link), look(&directory.join(ASIDE))) {
        (Found::Fnstrip, _) => Ok(false),
        (Found::Nothing, Found::Fnstrip) => move_link(directory, ASIDE, LINK).map(|()| true),
        (Found::Other, _) => Err(format!(
            "{} is another renderer, not fnstrip: left as it is",
            link.display()
        )),
        (Found::Nothing, _) => Err("fnstrip isn't set up: run fnstrip --setup".to_owned()),
    }
}

fn systemctl(arguments: &[&str]) -> bool {
    Command::new("systemctl")
        .arg("--user")
        .args(arguments)
        .stdin(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Waits up to `tenths` of a second for a renderer to be there, or not.
fn wait_for(running: bool, tenths: u32) -> bool {
    for _ in 0..tenths {
        if instance::holder().is_some() == running {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

/// `fnstrip --stop`: what to tell the user, or what went wrong.
///
/// # Errors
///
/// If fnstrip isn't the renderer, or the service can't be restarted (the link is then put back).
pub fn stop() -> Result<String, String> {
    let directory = directory().ok_or("no HOME: can't find ~/.config/t1bridge")?;
    let moved = put_aside(&directory)?;
    if !moved && instance::holder().is_none() {
        return Ok("fnstrip is stopped already. To start it: fnstrip --start".to_owned());
    }
    // Not `restart`, which would start a service that's stopped.
    if !systemctl(&["try-restart", SERVICE]) {
        if moved {
            move_link(&directory, ASIDE, LINK)?;
        }
        return Err(format!(
            "couldn't restart {SERVICE}, so nothing has changed"
        ));
    }
    if !wait_for(false, 30) {
        return Err(format!(
            "fnstrip is still running; it's gone after: systemctl --user restart {SERVICE}"
        ));
    }
    Ok(
        "fnstrip is stopped, and T1Bridge draws its own bar. That lasts, after a reboot too, \
        until: fnstrip --start\n\
        T1Bridge's bar doesn't lock with your screen. A notification that the renderer isn't \
        running is about this, and all right."
            .to_owned(),
    )
}

/// `fnstrip --start`: what to tell the user, or what went wrong.
///
/// # Errors
///
/// If fnstrip isn't set up, or doesn't start.
pub fn start() -> Result<String, String> {
    let directory = directory().ok_or("no HOME: can't find ~/.config/t1bridge")?;
    let moved = put_back(&directory)?;
    if !moved && let Some(holder) = instance::holder() {
        return Ok(format!("fnstrip {} is running already", holder.version));
    }
    if !systemctl(&["restart", SERVICE]) {
        return Err(format!(
            "it's T1Bridge's renderer again, but {SERVICE} couldn't be restarted: \
             fnstrip --check may say why"
        ));
    }
    wait_for(true, 50);
    instance::holder().map_or_else(
        || Err("it hasn't started: fnstrip --check may say why".to_owned()),
        |holder| Ok(format!("fnstrip {} is running", holder.version)),
    )
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn the_link_is_put_aside_and_back_and_nothing_else_is_touched() {
        let directory = env::temp_dir().join(format!("fnstrip-stop-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let (link, aside) = (directory.join(LINK), directory.join(ASIDE));
        let target = |path: &Path| fs::read_link(path).ok();
        let ours = PathBuf::from("/nowhere/bin/fnstrip");
        let other = PathBuf::from("/nowhere/bin/touchbar-doom");

        // Not set up.
        assert!(put_aside(&directory).is_err() && put_back(&directory).is_err());
        assert!(!is_stopped(&directory));
        // Off, off again, on, on again.
        symlink(&ours, &link).unwrap();
        assert_eq!(put_aside(&directory), Ok(true));
        assert_eq!((target(&link), target(&aside)), (None, Some(ours.clone())));
        assert!(is_stopped(&directory));
        assert_eq!(put_aside(&directory), Ok(false));
        assert_eq!(put_back(&directory), Ok(true));
        assert_eq!((target(&link), target(&aside)), (Some(ours.clone()), None));
        assert!(!is_stopped(&directory));
        assert_eq!(put_back(&directory), Ok(false));
        // Something kept under that name isn't overwritten.
        fs::write(&aside, "mine").unwrap();
        assert!(put_aside(&directory).is_err());
        assert_eq!(fs::read_to_string(&aside).unwrap(), "mine");
        assert_eq!(target(&link), Some(ours.clone()));
        fs::remove_file(&aside).unwrap();
        // Nor is another renderer moved, or replaced.
        fs::remove_file(&link).unwrap();
        symlink(&other, &link).unwrap();
        assert!(put_aside(&directory).is_err());
        symlink(&ours, &aside).unwrap();
        assert!(put_back(&directory).is_err());
        assert_eq!((target(&link), target(&aside)), (Some(other), Some(ours)));
        assert!(!is_stopped(&directory));
        fs::remove_dir_all(&directory).unwrap();
    }
}
