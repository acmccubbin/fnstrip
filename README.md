# fnstrip

A customizable Touch Bar renderer for T1 MacBook Pros running Linux with
[T1Bridge](https://github.com/standardagents/t1bridge). It replaces T1Bridge's built-in
renderer through T1Bridge's documented renderer selection, as an ordinary user process.

You get Esc, the F-keys, sliders, media keys and live meters, and as many rows of your own buttons as you
like: music, weather, timers, screenshots, lights. Each row is a small text file. Copy some in,
[play with them](#make-it-yours), and keep what you like.

**Project page: [mccubbin.info/fnstrip](https://www.mccubbin.info/fnstrip/)**: try the bar in
your browser (it runs fnstrip's own drawing code), with the rows you can add, and choose your colours.

Not affiliated with or endorsed by Apple or the T1Bridge project. "Touch Bar" is a trademark
of Apple Inc.

**Target models:** MacBook Pros with a T1 chip and a Touch Bar, the 2016 and 2017
models: MacBookPro13,2, MacBookPro13,3, MacBookPro14,2 and MacBookPro14,3.

**Status: beta.** Developed on a 15" 2016 MacBookPro13,3 running T1Bridge v0.1.12, and
[reported working](https://github.com/acmccubbin/fnstrip/issues/1) on a 13" one (A1706) with
Linux Mint. [Reports](https://github.com/acmccubbin/fnstrip/issues/new/choose) from other models
are welcome. No particular desktop is needed; [COMPATIBILITY.md](COMPATIBILITY.md) says what depends on yours, and
where it's been tried.

On a T2 Intel Mac or an Apple Silicon MacBook Pro with a Touch Bar? Those work differently:
see [tiny-dfr](https://github.com/AsahiLinux/tiny-dfr) from the Asahi Linux project.

## What it does

- **Controls row:** Esc, sliders for display brightness, keyboard backlight and volume that
  show the current level and follow your finger, and media buttons. Tap the speaker icon to
  mute, or the keyboard icon to turn the backlight off (and back on to its level). Volume and
  media need a desktop provider (below). Prefer − and + buttons? Each slider can be those instead, with
  `display_brightness`, `keyboard_brightness` or `volume = "buttons"`.
- **F-keys:** Esc and F1-F12 while Fn is held (or swap the rows with `default_row`). Hold it by itself for a
  second, and they stay until you tap Fn.
- **Extras row:** double-tap Fn; it stays until you tap Fn. Esc, your own toggle
  buttons, and live CPU, memory, disk and network graphs, CPU temperature, fan speeds
  and a battery gauge (with a bolt while on power, and the time to empty or full). A lit mic button shows a spectrum,
  a lit camera button its picture, and a lit VPN button its traffic. Custom buttons show your
  own values as text and bars, from a file or a command (such as Claude Code's usage limits).
- **Your own rows:** a file in a folder is another row, with a menu to switch between them. See
  [Make it yours](#make-it-yours).
- **About page:** double-tap Fn and hold, then tap **About** at the right end. It shows the version, and
  whether your config has a mistake or has changed since fnstrip started, and has the tools:
  **Restart** (reads the config again, and runs a newly installed fnstrip; with the startup
  animation, if it's on) and **Screensaver** (below). Tap the logo or the text for the project's page in your browser. When
  you save a changed config, it opens by itself to say so, with Restart ready to apply it.
  `fnstrip --restart` restarts it from a terminal.
- **Follows your screen:** the bar locks when the screen does, goes dark when it does, and touching it counts as using
  the computer. By itself on Hyprland (such as Omarchy); in part, or with a setting, on
  [other desktops](COMPATIBILITY.md).
- **Screensavers:** plasma, ribbons, a starfield or fire across the whole bar, or the text and effects of Omarchy's own.
  Off until you turn it on. See [A screensaver for the bar](#a-screensaver-for-the-bar).

## Requirements

- A working [T1Bridge](https://github.com/standardagents/t1bridge/releases) install, version 0.1.12. It's at the top of T1Bridge's release list, as a
  "Pre-release": the one GitHub calls "Latest", 0.1.2, is older, and fnstrip hasn't been tried with it.
- Rust 1.89 or newer, to build from source (or a release binary, below).
- For the brightness and keyboard sliders: nothing extra. systemd's logind sets them, with no
  `sudo`, groups or udev rules (`brightnessctl` is used only if that fails).
- PipeWire tools (`pw-record`, `wpctl`) for the mic button and spectrum.
- A T1Bridge desktop provider for volume, mute and media. T1Bridge doesn't ship one;
  `contrib/desktop-provider` has a small generic one (needs `wpctl` and `busctl`).
- Optional: `ffmpeg`, for the camera (see [`contrib/t1-webcam`](contrib/t1-webcam/README.md)).

## Install

Get fnstrip one of two ways:

- **A release binary:** from 0.3.0 on, each [release](https://github.com/acmccubbin/fnstrip/releases) has one static binary
  that runs on any x86_64 Linux, and its checksum. Download it, `chmod +x` it.
- **From source:** `cargo build --release`; the binary is `target/release/fnstrip`.

What changed in each release: [CHANGELOG.md](CHANGELOG.md).

Then run it in a terminal:

```sh
./fnstrip            # or ./target/release/fnstrip
```

The first time you run it by hand, fnstrip doesn't draw anything: it checks your setup and lists what works and what's
missing, with paths (your home directory as `~`, so you can share the output without your
user name). Then it offers, asking before each, to:

- install itself as `~/.local/bin/fnstrip` and link `~/.config/t1bridge/renderer` to it;
- write the default config, every setting explained, to `~/.config/fnstrip/config.toml`;
- set up the desktop provider (below), if you don't have one;
- restart `t1-touchbar.service` to apply all that.

It never replaces a file of yours (except the installed `fnstrip`, when you say so), and never
uses `sudo`: packages and kernel modules it can't find are printed as commands for you to run,
for Arch, Debian/Ubuntu and Fedora.

Once it's set up, plain `fnstrip` only says whether the bar is running, and lists the main commands.
`fnstrip --setup` goes through the setup again; `fnstrip --check` gives the same report without
questions, and exits 1 if something's wrong.

Next: [make it yours](#make-it-yours). To do these steps yourself, see [Install by hand](#install-by-hand).

If fnstrip can't start or exits, T1Bridge's launcher falls back to its built-in renderer; see
[If fnstrip stops](#if-fnstrip-stops).

## Make it yours

**Your bar is a folder of small text files.** `~/.config/fnstrip/config.toml` has the settings and your
first row of buttons, and each file in `~/.config/fnstrip/rows/` is one more row. There's nothing to compile
and no app to learn, so the way to get to know it is to play:

1. **Back it up.** Copy the folder. That's your whole setup.
2. **Drop new files in:** the [examples](examples/rows), or a row from someone else.
3. **Tweak them live.** Change a line, save, tap **Restart** on the bar, look. Repeat.
4. **Keep the good bits.** Copy the buttons you like into files of your own, and delete the rest.

You can't break much: a mistake costs only its own line, `fnstrip --check` says which one, and your backup is
right there.

### Start with all the examples

There are 10 rows, from meetings and music to weather, timers, screenshots and lights, with more in their
folders, and a menu to switch between them. The [project page](https://www.mccubbin.info/fnstrip/) lets you
try them in your browser first. To get them all:

```sh
# Keep a copy of your config
cp -a ~/.config/fnstrip ~/fnstrip-backup

# Get the examples for your version, without replacing any file of yours
V=$(~/.local/bin/fnstrip --version | awk 'NR==1{print $2}')
curl -fL https://github.com/acmccubbin/fnstrip/archive/refs/tags/v$V.tar.gz | tar xz
mkdir -p ~/.config/fnstrip/rows
cp -rn fnstrip-$V/examples/rows/. ~/.config/fnstrip/rows/
```

Took a single file from GitHub instead, or got one from someone? If the bar says `unknown section [[button]]`, your fnstrip is older than the file:
[why, and what to do](TROUBLESHOOTING.md#unknown-section-button). (Built fnstrip from source? The examples are in its folder.)

- **Restart.** fnstrip notices the new files, and its About page opens on the bar. Tap **Restart** there.
- **Look around.** Double-tap Fn and hold for the menu, and tap a row.
- **Change something.** Open a file in `~/.config/fnstrip/rows/` in any editor: it says what its lines do.
  Save, and tap Restart again.
- **Make it your own.** Copy the `[[button]]` blocks you like into a file of yours, such as `01-mine.toml`,
  and delete the files you don't need. The menu follows.

If something looks empty, `fnstrip --check` says which button, and why: often it's a program you don't
have. These rows run commands as you, and some look things up on the internet while they show, such as
the weather.

To put everything back as it was:

```sh
rm -r ~/.config/fnstrip && mv ~/fnstrip-backup ~/.config/fnstrip
```

### How rows work

- **fnstrip notices** files you add, change or delete: the About page opens to say so, and
  **Restart** there applies it.
- **Double-tap Fn and hold** for the menu, with a button for each row and **About** at the right end. It stays
  until you tap one, or press Fn. With no rows yet, it says how to add some.
- **Double-tap Fn quickly** for your extras row, the buttons in `config.toml`. Prefer another row there? Put its
  name in `config.toml`, such as `double_tap = "music"`. The extras row then takes its place in the menu.
- **Tap Fn once** to go back: from a row inside another to the one above, and from any other to the controls.
  Esc never does that: it's a real key, and goes to the app you're using, whichever row shows. Apps ignore Fn, so it's safe to press.
- **Hold Fn** and press an F-key, or a key such as &darr; for Page Down, on any row: let go, and you're back on that row.
- **Hold Fn by itself** for a second and let go: the F-keys stay, to press with one hand, until you tap Fn. Rather not? Put
  `fn_hold = "back"` in `config.toml`. (To tell the two apart, fnstrip asks your desktop whether there was any input,
  never which key; moving the pointer counts too. Tried on Hyprland; see [COMPATIBILITY.md](COMPATIBILITY.md#5-the-f-keys-stay-after-fn-by-itself).)
- **A button can do more than one thing:** beside `command`, which a tap runs, give it a `hold_command` (hold it for half a second) or a
  `double_tap_command` (two quick taps). With a `double_tap_command`, one tap waits 0.3 seconds to see if another comes. This is for your own
  buttons, not the volume, brightness and media ones.
- **Any button can open a row:** `opens = "music"` shows `rows/02-music.toml`.
- **A row can have rows of its own,** in a folder with its name: `opens = "music/radio"` shows
  `rows/music/01-radio.toml`. The back button beside Esc goes back up too.
- **Anything can be a button:** a script that prints `name=value` lines or JSON is all a custom
  button needs. [`examples/rows/README.md`](examples/rows/README.md) shows how to make one.
- `fnstrip --check` lists the rows, what their buttons read and any mistakes;
  `fnstrip --preview` draws them.

## Configure

The settings, in more detail. If you have no config yet, copy `config/default.toml` to `~/.config/fnstrip/config.toml` (or
`fnstrip --print-default-config > ~/.config/fnstrip/config.toml`); its comments describe every
setting. Restart `t1-touchbar.service` to apply. A mistake costs only its own line: it's
logged with its line number to `journalctl --user -u t1-touchbar.service` and skipped, and the
rest applies. Settings are only ever added, so your config keeps working on newer versions.

The VPN button works with any VPN (fnstrip reads no output from it): `command` toggles it,
`status` lights the button while it exits 0, and `interface` names the tunnel for the traffic
graph. `config/default.toml` has WireGuard, NetworkManager and Tailscale examples, and common
swaps for setups other than PipeWire and mako (PulseAudio, dunst, SwayNC).

Custom buttons (`icon = "custom"`) need no code either: `source` (a file) or `source_command`
gives the values, as JSON or `name=value` lines, and `label`, `bar1`, `text1`, `bar2` and
`text2` lay them out, with `{name}` for a value. `image` adds an emoji or a PNG picture. Bars can turn amber and red (`warn`, `alert`),
and old values grey (`stale`). `config/default.toml` explains them, with free disk space and
Claude Code's usage as examples; `fnstrip --check` shows what each one reads.

Meters and custom buttons are buttons too: give one a `command` to run when tapped (a system
monitor, say). `side = "left"` or `"right"` moves any button to the other end of the row.
`at_login` is a command to run once after each login, such as one that turns the mic on.

The meters find their sensors rather than assuming paths: CPU, memory, disk and network from
the kernel, temperature from `coretemp`, fans from `applesmc`, the battery from the standard
power-supply interface. A meter whose driver isn't loaded stays empty and says so in the log.

To see a config before using it, `fnstrip --preview [config.toml]` draws its rows into
`fnstrip-preview.png` (`-o` names another file), with fnstrip's own drawing code and no Touch
Bar needed. `fnstrip --check config.toml` lists its mistakes by line.

Temperatures show in °C; `temperature_unit = "f"` shows °F.

While the screen is locked, so is the bar: a padlock, the time and the battery, with only Esc and the sliders
working. A Touch ID prompt, which Omarchy shows whenever the locked screen is on, takes the volume's place until you tap its ✕.
Without a prompt, F1 to F12 show while Fn is held, but don't stay. This needs no setting on Hyprland. Elsewhere, lock the screen once and look: if
there's no padlock, set `locked_status` to a command that exits 0 while it's locked, such as
`"pidof -q swaylock"`. `locked_clock` sets the clock's format.

The bar goes dark with the screen, and touching it counts as using the computer, so the screen doesn't turn off under
your finger (by itself on Hyprland only). `dark_with_screen` and `touch_activity` change that. [COMPATIBILITY.md](COMPATIBILITY.md) has what to expect on which desktop, and
what to do if yours is different.

After 60 seconds without a key, the trackpad or a touch, the bar dims to 40% until you use one of them again (on Hyprland; other desktops need the
same protocol, see [COMPATIBILITY.md](COMPATIBILITY.md#6-the-bar-dims-when-nobodys-there)). In `config.toml`, above the first `[[button]]`: `dim_after = "5m"` or
`"off"`, `dim_brightness = 20`, and `bar_brightness = 70` for how bright it is in use. The Touch Bar has no brightness that fnstrip can set, so it draws
darker colours: on an OLED, that's less light and less wear.

### A screensaver for the bar

Double-tap Fn and hold, tap **About**, then **Screensaver**. Tap one to play it over the whole bar, and touch the bar (or press Fn) to come
back. This works on every desktop. **Colours** steps through the sets of colours, for the next one you play, and **Off** / **On** is whether it starts by itself, along
with your desktop's screensaver. It's off to begin with.

- Starting by itself works on Hyprland with a screensaver such as Omarchy's. Elsewhere, set `screensaver_status` to a
  command that says when yours runs. The page says so if fnstrip can't tell.
- The **Omarchy** button is there if Omarchy's text and its effects program (`ttfx`) are.
- What you choose on the bar is kept in `~/.local/state/fnstrip/screensaver`; fnstrip never writes to your config. It
  counts until you change the screensaver settings in the config, and then those do. `fnstrip --check` says which it is.
- The config can do a little more: `screensaver = "plasma:2"` is twice as fast, `screensaver_colors` takes colours of your
  own, and `screensaver_effects` picks Omarchy's effects.
- A button of yours can open the page: `opens = "screensaver"`.

**What does it cost?** `fnstrip --measure` plays your screensaver on the bar for 10 seconds, and shows how much CPU it takes next to the bar as it
is, how many pictures a second get through, and the longest it stood still. To compare some while you tune, name them as in the
config, and say for how many seconds each:

```sh
fnstrip --measure 20 plasma "plasma:4 ocean" "rain:3"
fnstrip --measure all
```

It changes no settings, and only the bar shows it, not your screen. Leave the bar alone meanwhile. With nothing else going on the numbers vary by a few percent
from run to run, so measure longer if two are close. The first line, the bar as it is, is also a way to see what a row of yours costs: show it, then measure.

Themes: `theme = "pastel"`, `"mono"` or `"rainbow"` (or the default) colours the whole bar,
meters and spectra included, and a `[colors]` section changes any single colour on top, as
`"#rrggbb"`. The [project page](https://www.mccubbin.info/fnstrip/#themes) shows them all.

Button commands run with `sh -c` as you, so treat this file like a shell script: whoever can
edit it can run commands as you. (`--check` and `--preview` don't run the `source_command` of a
config file you name, only of your own.) Read any config you didn't write (the
example rows included) before you use it.

**New settings since you made your config?** A setting you don't have is at its default, so nothing breaks, but you may
not know it's there. This copies your config folder to `~/.config/fnstrip-new`, and adds the settings yours doesn't have,
explained and commented out. In the copy, `[[extras]]` becomes `[[button]]`, its newer name
([both work](TROUBLESHOOTING.md#unknown-section-button)):

```sh
fnstrip --new-config
```

It never changes your own folder. It says how to compare the two and how to change over, and lists the example rows you don't have.

## Show a row from a script or a key

```sh
fnstrip --row radio
fnstrip --row
```

The first shows the row called `radio` (from `rows/radio.toml`) until you tap Fn, as if a button had opened it. A subrow is
`agents/claude`. The bar's own rows have names too: `extras` (your buttons in `config.toml`; `main` is the same), `controls` (brightness and volume),
`function` (Esc and F1 to F12) and `menu`. They work in a button's `opens` as well. Without a name, `--row` leaves the row that shows. It prints nothing if it
worked; otherwise it says why, and exits 1. On a locked bar it does nothing. In Omarchy, for example, this shows it with a key, in
`~/.config/hypr/bindings.lua` (not tried yet): `o.bind("SUPER + F9", "Radio row", "fnstrip --row radio")`

## If something's off

Run `fnstrip --check`, then see [TROUBLESHOOTING.md](TROUBLESHOOTING.md): a dark or frozen bar, Fn or a
button that does nothing, and what's T1Bridge's rather than fnstrip's.

## T1Bridge's own bar, for a while

```sh
fnstrip --stop
fnstrip --start
```

`--stop` shows T1Bridge's own bar until `--start`, after a reboot too. It only puts the link aside, as
`~/.config/t1bridge/renderer.off`; your config and rows stay as they are. T1Bridge's bar doesn't lock with your screen.

## If fnstrip stops

T1Bridge starts a renderer once. If it exits, T1Bridge draws its own bar until
`t1-touchbar.service` restarts: it doesn't try the renderer again. So fnstrip does what it can
itself:

- After a crash it restarts in place, up to 3 times in half an hour, and T1Bridge doesn't notice.
- If it's gone anyway (killed, or crashing again and again), its desktop provider restarts the
  service after 10 seconds, also up to 3 times in half an hour, and a notification says so.
  This needs the provider from `contrib/desktop-provider`, at the version in this release:
  `fnstrip --check` says if yours is older. With another provider, you restart it yourself.
- `fnstrip` in a terminal says when it's set up but not running, and `fnstrip --setup` offers the restart.

By hand: `systemctl --user restart t1-touchbar.service`. Why it stopped is in
`journalctl --user -u t1-touchbar.service -b`.

## Install by hand

The steps that `fnstrip` offers to do for you, if you'd rather do them yourself:

```sh
install -Dm755 target/release/fnstrip ~/.local/bin/fnstrip
mkdir -p ~/.config/t1bridge
ln -sfn ~/.local/bin/fnstrip ~/.config/t1bridge/renderer
systemctl --user restart t1-touchbar.service
```

For the volume slider, mute and media buttons, install the desktop provider (skip this if
your desktop already has one set):

```sh
install -Dm755 contrib/desktop-provider/fnstrip-desktop-provider ~/.local/bin/fnstrip-desktop-provider
mkdir -p ~/.config/systemd/user/t1-touchbar.service.d
printf '[Service]\nEnvironment=T1BRIDGE_DESKTOP_PROVIDER=%%h/.local/bin/fnstrip-desktop-provider\n' \
  > ~/.config/systemd/user/t1-touchbar.service.d/fnstrip-provider.conf
systemctl --user daemon-reload
systemctl --user restart t1-touchbar.service
```

Media buttons control the first MPRIS player on the session bus, and only work while one is
running.

To go back to the built-in renderer:

```sh
rm ~/.config/t1bridge/renderer
systemctl --user restart t1-touchbar.service
```

## Good to know

- **One Touch Bar driver at a time:** fnstrip is a T1Bridge renderer; T1Bridge owns the
  hardware. Don't run another Touch Bar driver or renderer alongside T1Bridge.
- **One renderer at a time:** while it runs, fnstrip holds a lock on
  `$XDG_RUNTIME_DIR/fnstrip.lock`. A second one waits for the first to exit rather than draw
  over it, and `fnstrip --check` uses the lock to say which version is running, and whether
  it's older than the installed binary (installed, but not restarted yet).
- **At start:** fnstrip logs what's missing (tools, sensors, the desktop provider) to the
  journal, one line each, with the fix.
- **What it runs and reads:** fnstrip is an ordinary user process (no root, no setuid). Besides
  your config's commands, it starts only `busctl` (is media playing? and setting the
  brightness, through logind; is the screen locked?), `pw-record` (the mic
  spectrum while the mic button is lit; the speakers' spectrum while media plays and the
  controls row shows), `ffmpeg` (the camera, while its button is lit),
  `brightnessctl` (only if logind can't set the brightness),
  `systemctl` and `date`, each without a shell. Sound and pictures are analysed in memory
  and never saved. Touch ID stays entirely T1Bridge's: fnstrip only reads its state file to
  draw the prompt.

- **Full frames:** normal bar updates are always sent as whole frames, at most 40 a second.
  On the tested machine, partial updates of every shape tried made the panel stop answering
  for about a second on a few percent of frames (`appletbdrm ... Failed to read response
  (-110)`), which froze touch input too. Whole frames never did.
- **Debugging:** while `$XDG_RUNTIME_DIR/fnstrip-record` exists, fnstrip logs events and saves
  every frame to `~/.cache/fnstrip-record` (several MB a second). `tools/record_video.py`
  makes a video from that, with touches drawn on.
- **Upstream changes:** the renderer here is a modified copy of T1Bridge's, so its later fixes
  need merging by hand.

## Credits and related projects

- **[T1Bridge](https://github.com/standardagents/t1bridge)** (MIT): the renderer here began as a copy of its built-in one, and
  T1Bridge still does all the work with the hardware and Touch ID.
- **[barkeep](https://github.com/mgd34msu/barkeep)** (GPL-2.0): a Touch Bar for the 13" 2016 MacBook Pro on Linux, with its own
  drivers. It had keys that run commands, live readouts and a preview before fnstrip did, and we knew of it when we started. None of its code is
  used here.
- **[tiny-dfr](https://github.com/AsahiLinux/tiny-dfr)**: the Touch Bar on T2 and Apple Silicon Macs.

What came from where, and what we learned on the way: [the story of fnstrip](https://www.mccubbin.info/fnstrip/story.html).

## How it was made

Written with substantial help from an AI coding assistant (Claude), under human direction and
testing.

## Contributing

fnstrip is a personal project, made with care for my own Mac and shared freely in case it's useful on yours. Questions and
ideas are welcome. Replies can take a while, and I may pass on a feature I can't test or wouldn't use, to keep this
small enough to look after. If you'd like to take it further, please do: forks are encouraged.

Reports from other T1 models are the most useful help: see [CONTRIBUTING.md](CONTRIBUTING.md).
Security problems: [SECURITY.md](SECURITY.md).

## License

MIT; see `LICENSE`. Third-party code, icons and fonts are listed in `THIRD_PARTY_NOTICES.md`.
