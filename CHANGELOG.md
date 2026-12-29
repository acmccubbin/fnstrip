# Changelog

What changed in each release of fnstrip. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/): while fnstrip is 0.x, a new minor version (0.2.0)
brings new features, and a patch version (0.1.1) has fixes and small additions.

**Your config:** existing `config.toml` files keep working across releases. Settings are only
ever added; if one is ever renamed, the old name keeps working for a while, and the release
notes here say so. New features come with new settings, which do nothing until you use them, or else the notes say how
to turn them off. The tests
load the configs of past releases, to keep it that way.

## [0.9.1] - 2026-12-29

Clearer names in the config, and help when a file and your fnstrip aren't the same age. Nothing changes on your bar, and your config keeps working as it is.

### Added

- **Names for the bar's own rows,** in `opens` and `fnstrip --row`: `controls` (brightness and volume), `function` (Esc and F1 to F12) and `extras` (your
  buttons in `config.toml`), which also works in `double_tap`. `main`, the older name of the extras row, keeps working. A row file of yours with one of these names comes first.
- **`[[button]]`** starts a button, in place of `[[extras]]`, as that's what it is: one button, and in a row file it isn't even in the extras row.
  **You don't need to change anything:** `[[extras]]` is the older name, and keeps working. The default config, the examples and the docs have `[[button]]` now. fnstrip 0.9.0 and
  older don't know it, and leave out such a button.
- `fnstrip --new-config` writes `[[button]]` for `[[extras]]` in its copy, and `fnstrip --check` says if your files have the older name.
- The instructions download the example rows that go with your version of fnstrip, not the newest ones.
- A setting, section or icon that fnstrip doesn't know may be from a newer version: the message on the bar and in `--check` now says so, and `--check` says where to get it.
- The comments in the default config, and the guide to the example rows, say where buttons go and what makes the gap between them.

### Changed

- A tap on the fnstrip logo on the About page opens the [project page](https://www.mccubbin.info/fnstrip/), not GitHub.

## [0.9.0] - 2026-12-29

The bar dims when nobody's there, buttons do more than one thing, and commands find the desktop after a restart.

**The bar now dims by itself:** after 60 seconds without input it goes to 40% of its brightness, until you use the keyboard, the trackpad or the
bar. `dim_after = "off"` keeps it as it was. It needs Hyprland, or another desktop that says when there's no input.

### Added

- **How bright the bar is:** `bar_brightness`, in percent, `dim_after`, the time until it dims, and `dim_brightness`, what it dims to.
- **Hold or double-tap a button** for another command: `hold_command` and `double_tap_command`, on any button of yours. Buttons without them
  work as before.
- **`fnstrip --row NAME`** shows a row from a script or a keybinding, until you tap Fn. `fnstrip --row` leaves it again. On a locked bar it does
  nothing.

### Fixed

- Buttons that open a window or ask the desktop work after a restart of the computer. The bar can start before the desktop, and its
  commands then couldn't find it: on Omarchy, `omarchy-launch-or-focus-tui btop` did nothing.
- Fn held for a key, such as Page Down, goes back to your row again. When the bar started before the desktop, as it can after a restart of
  the computer, it couldn't ask the desktop about input, and the F-keys stayed. `fnstrip --check` didn't notice.
- The comment about `locked_status` in the default config says what a locked bar does while it shows a Touch ID prompt: no F1 to F12, and no volume.
- `fnstrip --help` lines up again.

## [0.8.2] - 2026-12-28

Buttons instead of sliders if you prefer them, and an easy way to see T1Bridge's own bar. Without the new settings, the bar
looks and works as it did.

### Added

- **Buttons instead of sliders:** `display_brightness`, `keyboard_brightness` and `volume` can each be `"buttons"`: the − and +
  of T1Bridge's own bar, in the slider's place. Hold one to repeat. The volume also gets a mute button, green while it's muted.
- **`fnstrip --new-config`** shows you the settings that came after you made your config. It copies your config folder to
  `~/.config/fnstrip-new`, and adds those that yours doesn't have, explained and commented out. Your own folder isn't changed, and it
  says how to change over. `fnstrip --check` names them too.
- **`fnstrip --stop`** shows T1Bridge's own bar, to compare or to find out where a problem comes from, and **`fnstrip --start`**
  brings fnstrip back.

### Fixed

- **The ✕ of the Touch ID prompt works on a locked bar.** It cancelled the prompt, but a lock screen such as Omarchy's asks again at once,
  so it seemed to do nothing. Now it hides the prompt until the next lock, or until the screen has been off, and the volume and (with Fn held)
  F1 to F12 are there again. Your finger on the sensor still unlocks. On a bar that isn't locked, it cancels, as before.

## [0.8.1] - 2026-12-28

Fn remembers where you were, and the F-keys can stay. This one changes how Fn works without a change to your config:
`fn_hold = "back"` turns the staying off.

### Added

- **F-keys that stay:** hold Fn by itself for a second and let go, and Esc and F1 to F12 stay, to press with one hand.
  Tap Fn to go back to where you were. If you'd rather they never stay, put `fn_hold = "back"` in `config.toml`, above
  the first `[[extras]]`.
- **fnstrip can tell when Fn was used with a key,** such as for Page Down, so the F-keys don't stay after that. It asks your
  desktop whether there was any input while Fn was down: only that, never which key. Tried on Hyprland. On a desktop
  that can't say, they stay after a long Page Down too; `fnstrip --check` says which yours is.

### Changed

- **Fn goes back to where you were.** Hold it for an F-key on your extras or any other row, and you're back on that row
  when you let go. It used to leave you on the controls. A tap of Fn leaves a row, as before; a slow press, or Fn with a key, no longer does.
- **On and off in your own words:** wherever a setting takes "on" or "off", so do true/false, yes/no and 1/0, in upper or lower
  case, with or without quotes. For `locked_status` and `touch_activity`, on means "auto"; for `fn_hold`, on is "stay" and off is
  "back". `locked_status = "true"` used to run a program called `true`, which left the bar locked for good.

### Fixed

- The docs said that F1 to F12 always work on a locked bar with Fn held. They don't while it shows a Touch ID prompt, which
  Omarchy's lock screen does whenever the screen is on.

## [0.8.0] - 2026-12-28

One menu for everything, always in the same place: double-tap Fn and hold. Existing setups keep working
with nothing to change.

### Added

- **The menu is always there,** with a button for each of your rows, and **About** at the right end. If you have
  no rows yet, it says how to add some, and a tap on that opens the instructions. `fnstrip --preview` draws it too.
- **Choose what a quick double-tap shows:** `double_tap = "music"` in `config.toml` names the row. The default is
  `"main"`, your extras row, as before. The menu has all the others.
- `opens = "menu"` on a button always works.

### Changed

- **Quick double-taps no longer go from row to row.** They only did if you had rows but no `00-menu.toml`.
  Hold the double-tap instead, for the menu.
- The About page takes a tap as soon as it opens. It used to ignore the first second and a half.

### Removed

- **Holding Esc for 3 seconds no longer opens the About page.** It's in the menu now, and Esc is only ever Esc. Some
  later MacBook Pros (the 16" from 2019 and the 13" from 2020) have a real Esc key beside a shorter bar. fnstrip
  doesn't run on those: they have a T2 or Apple chip, not a T1. But we'd like it to run on the T2 ones one day, so
  nothing should depend on Esc being on the bar.
- `00-menu.toml` is gone from the examples, as the menu no longer needs it. If you have one, nothing changes for you,
  and you can delete it.

### Fixed

- A row with a blank `title` had a blank button in the menu; it now has its file's name. `{` and `}` in a name are shown
  as brackets, instead of being taken for a value.
- Control characters in a file's name no longer reach the terminal from `--check`.
- A config or row file over 1 MB, which can't be a real one, is skipped instead of being read whole.

## [0.7.0] - 2026-12-28

### Security

- **The bar locks with your screen.** Until now, your buttons, rows, media buttons and the About page worked
  for anyone while the screen was locked, such as in the moment after opening the lid. Now the bar shows a
  padlock with the time and battery, and only Esc, brightness, keyboard light and volume work (and F1 to F12,
  with Fn held). Unlock, and the row that was showing comes back.
  - It works by itself on Hyprland (0.57 or so and later; tried on Omarchy), and on desktops that tell logind
    when they lock (not tried). On others, set `locked_status` to a command that says when the screen is
    locked. To see whether yours works, lock the screen and look for the padlock.
  - A Touch ID prompt on the locked bar only takes the end by the sensor, where the volume slider is.
  - `locked_status = "off"` keeps the bar as it was, and `locked_clock` sets the clock's format.
  - `fnstrip --check` says how the bar knows.

### Added

- **Screensavers for the bar.** Hold Esc for 3 seconds and tap **Screensaver**: plasma, ribbons, a starfield or fire, over the
  whole bar, in five sets of colours. Tap one to play it; a touch or Fn brings the bar back.
  - Turned on there, it starts and ends with your desktop's screensaver. By itself on Hyprland, such as with Omarchy's; elsewhere, set
    `screensaver_status` to a command that says when yours runs. Off unless you turn it on.
  - With Omarchy's own text and effects too, where they're installed.
  - A touch or Fn also ends Omarchy's screensaver.
  - In the config: `screensaver` (with a speed, such as `"plasma:2"`), `screensaver_colors` and `screensaver_effects`. fnstrip
    doesn't write to your config: a choice made on the bar is kept in `~/.local/state/fnstrip/screensaver`, and counts
    until you change those settings. `fnstrip --check` says which it is.
  - `opens = "screensaver"` makes a button of yours open that page.
- `fnstrip --measure` plays your screensaver, or any you name, and shows what it costs in CPU and how smoothly it runs,
  next to the bar as it is.
- `fnstrip --check` finds more of what makes the bar seem broken:
  - Your buttons use commands that the running bar can't find, as it started without your `PATH`.
    `fnstrip --setup` offers to add the missing folder.
  - A key remapper such as keyd is running, which can keep Fn from working.
  - The bar stopped when you logged out of the desktop, and didn't start when you logged back in (rare).
    `fnstrip --setup` offers to make it start with every login.
- [TROUBLESHOOTING.md](TROUBLESHOOTING.md): what to do about a dark or frozen bar, Fn or a button that does
  nothing, and holding Esc, and how to tell whether a problem is fnstrip's or T1Bridge's.

### Changed

- Once it's set up, plain `fnstrip` in a terminal says whether the bar is running and lists the main commands,
  instead of checking everything. The check with its offers to fix things is now `fnstrip --setup`. A new
  download still offers to install itself when you run it.
- fnstrip wakes the processor far less while nothing moves on the bar, to go easier on the battery: it sleeps
  until a touch, Fn or something new to show, instead of looking 200 times a second.
- **Touching the bar now counts as using the computer**, as a key does: the screensaver, the lock and the screen
  turning off wait while you do, and a touch on the dark bar brings the screen back. By itself on Hyprland (tried
  on Omarchy); on other desktops, set the new `touch_activity` to a command that tells yours. `"off"` turns it off.
- **The bar goes dark with the screen on every desktop.** Until now that needed a desktop provider that reports the
  screen, which fnstrip's own doesn't. Now the kernel is asked if the provider doesn't say. `dark_with_screen = "off"`
  keeps the bar lit. (Tried on one Mac so far.)
- New guide, [COMPATIBILITY.md](COMPATIBILITY.md): what depends on your desktop, where it's been tried, what to
  expect, and what to set or report if yours is different. `fnstrip --check` says what it found, under "Screen".
- The bar could stay on the controls row after a Touch ID prompt that was gone at once, until the next prompt.
- The keyboard light could stay on with the screen off, if you were moving its slider just then.
- The bar could stay dark, or show an old picture for seconds, when the panel's driver lost frames (the kernel
  log then says `appletbdrm ... Failed to send message`), most noticeably after the screen had been off. fnstrip
  now notices, and sends the picture again until it gets through.
- Fan speeds and the battery are read once a second instead of four times, as each reading is costly.

### Removed

- The test screen on the About page, with its frame-rate figures (`fnstrip --measure` has those now) and its full-width sound and camera pictures. The Screensaver
  page has its place, and its plasma, ribbons, starfield and fire, slower or redrawn. The mic, camera and play/pause buttons keep
  their live pictures.

## [0.6.0] - 2026-12-21

As many rows of your own buttons as you like, each a small text file to copy, change and share. Nothing
changes on your bar until you add one, and your config keeps working as it is.

### Added

**Rows**

- Your own rows of buttons: each file in `~/.config/fnstrip/rows/` is one more, up to 10. fnstrip notices
  files added, changed or removed, and offers a Restart to apply them.
- A menu to choose a row from, once you copy in `00-menu.toml` from the examples: double-tap Fn and hold. It
  stays until you tap a row or press Fn. A quick double-tap always shows your extras row, as before. (Without
  a menu, each quick double-tap shows the next row instead.)
- Any button can open a row: `opens = "NAME"`.
- Rows inside rows: a folder with a row's name holds up to 10 more, which its buttons open, such as
  `opens = "agents/claude"`. Fn, or the back button beside Esc, goes back up.
- 10 example rows and a menu to copy, with 10 more in their folders: meetings, music and radio, AI agents,
  focus timers, weather, clocks, screenshots, languages and emojis, apps, and home. None is installed for
  you. They're made on Omarchy; each says what it needs, and the guide in `examples/rows` says how far each
  has been tried.

**Buttons**

- Custom buttons (`icon = "custom"`): your own values as text and bars, from a file or a command, with no
  code. Bars can turn amber and red, and old values grey. They can light up (`status`), read a slow command
  less often (`every`), or be plain text with a command.
- Pictures on custom buttons (`image`): an emoji, or a PNG file.
- Accented Latin, Greek and Cyrillic letters on custom buttons, and the symbols ▶ ⏸ ⏹ ⏮ ⏭ ↺.
- `side = "left"` or `"right"` moves any extras button to the other end of the row.
- `at_login`: a command that a button runs once after each login, such as one that turns the mic on.

**Camera** (`contrib/t1-webcam`, a separate download: your copy stays as it is until you update it, as its
README says)

- The camera turns on and off with the apps that use it. During a call, a tap on the button blocks it until
  the next tap.
- Turning it off and on no longer makes Chrome lose it until the page is reloaded. While it's off, the call
  sees a "Camera is off" card.

**Keeping it running, and checking it**

- fnstrip restarts itself after a crash, up to 3 times in half an hour. Until now, one crash left you with
  T1Bridge's own bar until you restarted the service.
- fnstrip's desktop provider restarts the service if fnstrip is gone altogether, also up to 3 times in half
  an hour. `fnstrip --check` says if the one you have is older, and how to update it.
- `fnstrip --check` lists your rows, what each custom button reads, and any mistakes, and `--preview` draws
  them. Neither runs the `source_command` of a config file you name, only of your own.
- `--version`, `--check`, the log and the About page show `+modified` and a fingerprint of the source for a
  build that isn't a release's own source.

### Changed

- When fnstrip is set but not running, the setup check explains why T1Bridge doesn't start it again, and
  offers to restart the service.
- The project page's bar has the example rows to try. Its config builder is now for colours only: for
  buttons, start from the examples. Configs made with the old one keep working.

### Fixed

- The About page no longer closes as you let go of Esc: it ignores the finger that opened it, and any touch
  in its first second and a half.
- The camera button no longer shows a frozen picture when the camera stalls.

## [0.5.0] - 2026-12-21

### Added

- `fnstrip --check` starts with your system: the Mac's model, distribution, kernel, systemd,
  desktop and T1Bridge version, so one paste says what a report is about. It says when
  T1Bridge's version isn't the one this fnstrip is made for.
- The setup check says when GNOME's automatic screen brightness is on, which may undo the
  brightness slider, and lists any other display backlights.

### Fixed

- The setup check called the desktop provider fine if its file and tools were there. It now
  runs it, and says if it fails or can't control the volume (on PulseAudio, say).

## [0.4.2] - 2026-12-21

### Changed

- The setup check, the log and the About page show your home directory as `~`, so you can
  share `fnstrip --check`'s output without your user name in it.

## [0.4.1] - 2026-12-21

### Fixed

- The brightness and keyboard backlight sliders on Debian, Ubuntu and Linux Mint, whose
  `brightnessctl` can't go through logind, so setting the keyboard backlight failed with
  "Permission denied". fnstrip now asks logind itself, which needs no `sudo`, groups or udev
  rules, and works with T1Bridge's service as it ships. `brightnessctl` is no longer needed;
  it's only tried if logind fails
  ([#1](https://github.com/acmccubbin/fnstrip/issues/1), thanks to @chrisjohn155).
- The setup check called the sliders fine as long as `brightnessctl` was installed. It now
  tries setting each light (to the level it's already at) and says why if it can't.
- The setup check offered to set up the desktop provider even with a folder, or a file that
  isn't executable, in its place, which left volume and media not working. It now says what's
  wrong and the command that fixes it (also #1).

## [0.4.0] - 2026-12-06

### Added

- The About page: hold Esc for 3 seconds, on any row; the key fills up from the bottom, in
  the theme's colours, as you hold it (a quick tap is still Esc). It shows the version, and
  whether your config has a mistake (the first one, by line), has changed since fnstrip
  started, or the setup is missing something. Its tools: Restart and the test screen. Tap
  the logo or the text to open the project's page in your browser.
- The bar notices its config file changing: when it differs from what's running, or has a
  mistake, the About page opens by itself to say so, with Restart lit to apply it.
- Restart: fnstrip starts afresh in place (T1Bridge isn't restarted), reading the config
  again and running a newly installed fnstrip, with the startup animation (if it's on) to
  show it did. On the About page, or `fnstrip --restart` from a terminal.
- A small font, so the bar can write its own text.
- The project page's demo has the About page too (hold Esc), drawn by the same code, and
  its builder no longer offers `debug_gestures`.

### Changed

- The test screen moved from the debug gestures (triple-tap-and-hold Fn) to the About page,
  and switching themes with quad-tap Fn is gone: themes come from the config (or the
  project page's builder). `debug_gestures` is no longer needed; it's still accepted, and
  does nothing.

## [0.3.0] - 2026-12-06

### Added

- Run by hand in a terminal, `fnstrip` checks your setup instead of drawing: T1Bridge's
  service, the renderer link, which fnstrip is running (and whether it's older than the
  installed one), your config's mistakes by line, the desktop provider, the tools it starts
  and the sensors its meters read, each with its full path. It then offers, asking each
  time, to install itself and link it, write the default config, set up the desktop
  provider and restart the service. Missing packages are named for Arch, Debian/Ubuntu and
  Fedora; nothing runs as root.
- `fnstrip --check [config]`: the same report without questions, exit status 1 on a problem.
- `fnstrip --preview [config] [-o file]`: a config's three rows drawn to a PNG, without the
  Touch Bar.
- `fnstrip --print-default-config`, for setups without the source.
- `fnstrip --render`, to render from a terminal anyway (debugging).
- At start, fnstrip logs what's missing to the journal, one line each, with the fix.
- One renderer at a time: a lock in `$XDG_RUNTIME_DIR` makes a second fnstrip wait for the
  first to exit.
- Release binaries: each tagged release gets one static x86_64 binary and its checksum.

### Changed

- Building needs Rust 1.89 or newer (was 1.88), for the lock.

## [0.2.0] - 2026-11-11

### Added

- `fnstrip --version` (and `--help`); the version is also logged when it starts.
- The README and the GitHub repo link to the project page.
- Project page builder: what each toggle runs (ready-made commands or your own), the network
  interface for the VPN and network meters, colour pickers for `[colors]`, and one-click
  starting layouts (Default, Simple, All meters).
- Project page: Install, Try the bar and GitHub buttons up top, the release shown, a "What it
  does" summary before the recordings, the recordings as small looping videos (about 1.8 MB
  instead of 4.5 MB of GIFs, loaded only when scrolled to), a preview card and icon for shared
  links, a three-step builder intro, a check for an existing desktop provider in the install
  steps, and a reference that folds on phones.
- Builder: a note that every change goes live on the bar at the top, "Try it on the bar"
  buttons that jump back up with your row showing, and a warning before leaving the page
  with a config you haven't copied or downloaded.
- Project page: floating arrows, top right, to jump to the top or bottom of the page (up only
  at the bottom, none at the top), and the address follows the section you're reading (no `#`
  at the top), so a bookmark or copied link opens where you are.

### Changed

- Test screen (debug gestures): seven scenes, the four animations, mic, speakers and the
  camera across the whole bar. The button scenes, the single-plate camera and the automatic
  sweep ("A") are gone (the module docs say what they did, for tinkerers). With no signal
  the mic, speaker and camera scenes say so in the middle of the bar ("MICROPHONE INPUT
  MUTED, OR NO SIGNAL FOUND", "NOTHING IS PLAYING ON THE OUTPUT", "NO CAMERA INPUT"). Its
  pixel font has the whole alphabet now.
- Project page: the bar is now drawn by fnstrip's own drawing code, compiled to WebAssembly
  (`web/`, built by `tools/build_web.sh`): its rows, sliders, keys, themes, meters, camera and
  spectrum faces and startup animation match the real bar pixel for pixel, instead of a
  hand-written copy, and triple-tap-and-hold opens the real test screen (all its scenes and
  stats, timed by the browser). Browsers that can't run it get recordings and pictures instead.
- Warnings keep their colour in every theme: a low or critical battery stays amber or red, and
  the temperature graph's near-critical part stays red.

### Fixed

- Project page: meter values keep their black outline over busy graphs.
- Project page: on phones, the install commands no longer make the page wider than the screen.

## [0.1.0] - 2026-11-11

The first public release: a customizable Touch Bar renderer for T1 MacBook Pros (2016-2017)
running Linux with [T1Bridge](https://github.com/standardagents/t1bridge) v0.1.12. Beta:
tested on one machine, a 15" 2016 MacBookPro13,3.

### The bar

- **Controls row:** Esc, sliders for display brightness, keyboard backlight and volume that
  follow your finger, and media keys. Tap the speaker icon to mute, the keyboard icon to turn
  the backlight off and back on.
- **F-keys** while Fn is held, or as the default row with `default_row = "function"`.
- **Extras row** (double-tap Fn; it stays until the next Fn press): up to 10 of your own
  buttons.
  - **Toggles** (`camera`, `mic`, `vpn`) run any shell command and light up while a status
    command says they're on. A lit camera shows its picture, a lit mic a spectrum, a lit VPN
    its traffic.
  - **Meters** (`cpu`, `mem`, `disk`, `net`, `battery`, `temp`, `fan`): live graphs and values.
    They sample in the background, so the row opens on full graphs.
- **Play/pause** lights up while a media player plays, with a spectrum of what you hear.
- **Startup animation:** beams, a flash and the fnstrip logo. A touch or Fn skips it;
  `startup_animation = "off"` turns it off.
- **Themes:** `theme = "default"`, `"mono"`, `"pastel"` or `"rainbow"`, across the whole bar,
  meters included. A `[colors]` section changes any single colour.
- **Temperature** in °C or °F: `temperature_unit = "f"`.
- **Debug gestures** (`debug_gestures = "on"`, off by default): triple-tap Fn and hold for a
  test screen with frame-rate stats; quad-tap Fn for the next theme until restart.

### Safety and footprint

- Runs as you, as an ordinary process, through T1Bridge's documented renderer link: no root,
  no `unsafe` code. Touch ID stays entirely T1Bridge's.
- If fnstrip fails to start or exits, T1Bridge's own bar comes back.
- A mistake in the config costs only its own line: it's logged with its line number and
  skipped (a bad value keeps that setting's default, a broken button is left out), and the
  rest applies. So a config written for a newer fnstrip still mostly works on this one.
- On/off settings take `"on"`/`"off"` or `true`/`false`.
- About 2% of one CPU core with the screen on and nothing playing (measured on the tested
  machine).

### Works with any VPN

The VPN button reads no output from your VPN: `command` toggles it, `status` says whether it's
up (exit code 0 = lit), and `interface` names its network interface for the traffic graph.
`config/default.toml` has WireGuard, NetworkManager and Tailscale examples, plus common swaps
for other setups (PulseAudio, dunst, SwayNC).

### Meters on other models

Each meter finds its sensor instead of assuming a path: temperature from `coretemp` (or the
package thermal zone), fans from `applesmc`, the battery from the standard power-supply
interface. A missing sensor leaves its meter empty, is logged once, and is looked for again
every 30 seconds. The `net` meter never counts the T1's own link to the Mac.

### Also in the repository

- `contrib/desktop-provider`: a small T1Bridge desktop provider for volume, mute and media.
- `contrib/t1-webcam`: the webcam service behind the camera button's picture.
- `docs/`: the project page, with an interactive bar and a config builder.

### Known limits

- Tested on one model so far. Reports from the MacBookPro13,2, 14,2 and 14,3 are welcome.
- Extras buttons use the built-in icons; icons from files may come later.
- fnstrip carries a modified copy of T1Bridge's renderer, so T1Bridge fixes to it need merging
  by hand.

[Unreleased]: https://github.com/acmccubbin/fnstrip/compare/v0.9.1...HEAD
[0.9.1]: https://github.com/acmccubbin/fnstrip/compare/v0.9.0...v0.9.1
[0.9.0]: https://github.com/acmccubbin/fnstrip/compare/v0.8.2...v0.9.0
[0.8.2]: https://github.com/acmccubbin/fnstrip/compare/v0.8.1...v0.8.2
[0.8.1]: https://github.com/acmccubbin/fnstrip/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/acmccubbin/fnstrip/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/acmccubbin/fnstrip/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/acmccubbin/fnstrip/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/acmccubbin/fnstrip/compare/v0.4.2...v0.5.0
[0.4.2]: https://github.com/acmccubbin/fnstrip/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/acmccubbin/fnstrip/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/acmccubbin/fnstrip/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/acmccubbin/fnstrip/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/acmccubbin/fnstrip/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/acmccubbin/fnstrip/releases/tag/v0.1.0
