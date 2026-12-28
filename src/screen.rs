//! Whether the screen is off, as the kernel sees it. That's the same on every desktop, so the
//! bar can go dark with the screen without a desktop provider that says so.

use std::fs;
use std::path::Path;

/// The kernel's names for the kinds of connector a screen can be on. The Touch Bar has one too
/// (USB), and it's never the screen.
const KINDS: [&str; 7] = ["eDP", "LVDS", "DSI", "DP", "HDMI", "DVI", "VGA"];

/// None: there's no screen, or the kernel doesn't say.
pub(crate) fn off() -> Option<bool> {
    off_in(Path::new("/sys/class/drm"))
}

/// With several screens (or graphics chips, each with its own idea of the built-in one), one
/// that's on is enough.
fn off_in(directory: &Path) -> Option<bool> {
    let mut off = None;
    for entry in fs::read_dir(directory).ok()?.flatten() {
        let name = entry.file_name();
        // Such as card1-eDP-1, or card1-HDMI-A-1.
        let Some((_, connector)) = name.to_str().and_then(|name| name.split_once('-')) else {
            continue;
        };
        let kind = connector.split('-').next().unwrap_or_default();
        let read = |file: &str| fs::read_to_string(entry.path().join(file)).unwrap_or_default();
        if !KINDS.contains(&kind) || read("status").trim() != "connected" {
            continue;
        }
        match read("dpms").trim() {
            "On" => return Some(false),
            "Off" | "Standby" | "Suspend" => off = Some(true),
            _ => {}
        }
    }
    off
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_is_off_when_every_connected_one_is() {
        let directory = std::env::temp_dir().join(format!("fnstrip-drm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let set = |name: &str, status: &str, dpms: &str| {
            let connector = directory.join(name);
            fs::create_dir_all(&connector).unwrap();
            fs::write(connector.join("status"), format!("{status}\n")).unwrap();
            fs::write(connector.join("dpms"), format!("{dpms}\n")).unwrap();
        };
        assert_eq!(off_in(&directory), None);
        fs::create_dir_all(directory.join("card1")).unwrap();
        // The Touch Bar's own, and an empty port.
        set("card3-USB-3", "connected", "On");
        set("card1-DP-1", "disconnected", "Off");
        assert_eq!(off_in(&directory), None);
        set("card1-eDP-1", "connected", "On");
        assert_eq!(off_in(&directory), Some(false));
        set("card1-eDP-1", "connected", "Off");
        assert_eq!(off_in(&directory), Some(true));
        // The lid is shut, with a monitor on.
        set("card1-HDMI-A-1", "connected", "On");
        assert_eq!(off_in(&directory), Some(false));
        set("card1-HDMI-A-1", "connected", "Off");
        assert_eq!(off_in(&directory), Some(true));
        set("card1-eDP-1", "connected", "odd");
        set("card1-HDMI-A-1", "disconnected", "Off");
        assert_eq!(off_in(&directory), None);
        fs::remove_dir_all(&directory).unwrap();
    }
}
