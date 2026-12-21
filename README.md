# fnstrip

A customizable Touch Bar renderer for T1 MacBook Pros running Linux with
[T1Bridge](https://github.com/standardagents/t1bridge). It replaces T1Bridge's built-in
renderer through T1Bridge's documented renderer selection, as an ordinary user process.

**Project page: [mccubbin.info/fnstrip](https://www.mccubbin.info/fnstrip/)**: try the bar in
your browser (it runs fnstrip's own drawing code), and build your config with a live preview.

Not affiliated with or endorsed by Apple or the T1Bridge project. "Touch Bar" is a trademark
of Apple Inc.

**Target models:** MacBook Pros with a T1 chip and a Touch Bar, the 2016 and 2017
models: MacBookPro13,2, MacBookPro13,3, MacBookPro14,2 and MacBookPro14,3.

**Status: beta.** Developed on a 15" 2016 MacBookPro13,3 running T1Bridge v0.1.12, and
[reported working](https://github.com/acmccubbin/fnstrip/issues/1) on a 13" one (A1706) with
Linux Mint. [Reports](https://github.com/acmccubbin/fnstrip/issues/new/choose) from other models
are welcome.

On a T2 Intel Mac or an Apple Silicon MacBook Pro with a Touch Bar? Those work differently:
see [tiny-dfr](https://github.com/AsahiLinux/tiny-dfr) from the Asahi Linux project.

## What it does

- **Controls row:** Esc, sliders for display brightness, keyboard backlight and volume that
  show the current level and follow your finger, and media buttons. Tap the speaker icon to
  mute, or the keyboard icon to turn the backlight off (and back on to its level). Volume and
  media need a desktop provider (below).
- **F-keys:** Esc and F1-F12 while Fn is held (or swap the rows with `default_row`).
- **Extras row:** double-tap Fn; it stays until the next Fn press. Esc, your own toggle
  buttons, and live CPU, memory, disk and network graphs, CPU temperature, fan speeds
  and a battery gauge (with a bolt while on power, and the time to empty or full). A lit mic button shows a spectrum,
  a lit camera button its picture, and a lit VPN button its traffic.
- **About page:** hold Esc for 3 seconds, on any row (it fills up from the bottom as you hold). It shows the version, and
  whether your config has a mistake or has changed since fnstrip started, and has the tools:
  **Restart** (reads the config again, and runs a newly installed fnstrip; with the startup
  animation, if it's on) and the test screen (animations with frame-rate stats). Tap the logo or the text for the project's page in your browser. When
  you save a changed config, it opens by itself to say so, with Restart ready to apply it.
  `fnstrip --restart` restarts it from a terminal.

## Requirements

- A working T1Bridge install, at the version pinned in `Cargo.toml`.
- Rust 1.89 or newer, to build from source (or a release binary, below).
- For the brightness and keyboard sliders: nothing extra. systemd's logind sets them, with no
  `sudo`, groups or udev rules (`brightnessctl` is used only if that fails).
- PipeWire tools (`pw-record`, `wpctl`) for the mic button and spectrum.
- A T1Bridge desktop provider for volume, mute and media. T1Bridge doesn't ship one;
  `contrib/desktop-provider` has a small generic one (needs `wpctl` and `busctl`).
- Optional: `ffmpeg`, for the camera (see `contrib/t1-webcam`).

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

Run by hand, fnstrip doesn't draw anything: it checks your setup and lists what works and what's
missing, with paths (your home directory as `~`, so you can share the output without your
user name). Then it offers, asking before each, to:

- install itself as `~/.local/bin/fnstrip` and link `~/.config/t1bridge/renderer` to it;
- write the default config, every setting explained, to `~/.config/fnstrip/config.toml`;
- set up the desktop provider (below), if you don't have one;
- restart `t1-touchbar.service` to apply all that.

It never replaces a file of yours (except the installed `fnstrip`, when you say so), and never
uses `sudo`: packages and kernel modules it can't find are printed as commands for you to run,
for Arch, Debian/Ubuntu and Fedora. Run `fnstrip` again any time to check; `fnstrip --check`
gives the same report without questions, and exits 1 if something's wrong.

If fnstrip can't start or exits, T1Bridge's launcher falls back to its built-in renderer.

### By hand

The same steps, if you'd rather:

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

## Configure

Copy `config/default.toml` to `~/.config/fnstrip/config.toml` (or
`fnstrip --print-default-config > ~/.config/fnstrip/config.toml`); its comments describe every
setting. Restart `t1-touchbar.service` to apply. A mistake costs only its own line: it's
logged with its line number to `journalctl --user -u t1-touchbar.service` and skipped, and the
rest applies. Settings are only ever added, so your config keeps working on newer versions.

The VPN button works with any VPN (fnstrip reads no output from it): `command` toggles it,
`status` lights the button while it exits 0, and `interface` names the tunnel for the traffic
graph. `config/default.toml` has WireGuard, NetworkManager and Tailscale examples, and common
swaps for setups other than PipeWire and mako (PulseAudio, dunst, SwayNC).

The meters find their sensors rather than assuming paths: CPU, memory, disk and network from
the kernel, temperature from `coretemp`, fans from `applesmc`, the battery from the standard
power-supply interface. A meter whose driver isn't loaded stays empty and says so in the log.

To see a config before using it, `fnstrip --preview [config.toml]` draws its three rows into
`fnstrip-preview.png` (`-o` names another file), with fnstrip's own drawing code and no Touch
Bar needed. `fnstrip --check config.toml` lists its mistakes by line.

Temperatures show in °C; `temperature_unit = "f"` shows °F.

Themes: `theme = "pastel"`, `"mono"` or `"rainbow"` (or the default) colours the whole bar,
meters and spectra included, and a `[colors]` section changes any single colour on top, as
`"#rrggbb"`. The [project page](https://www.mccubbin.info/fnstrip/#themes) shows them all.

Button commands run with `sh -c` as you, so treat this file like a shell script: whoever can
edit it can run commands as you. Read any config you didn't write (including one you
downloaded or edited from the project page) before you use it.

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
  brightness, through logind), `pw-record` (the mic
  spectrum while the mic button is lit; the speakers' spectrum while media plays and the
  controls row shows), `ffmpeg` (the camera, while its button is lit),
  `brightnessctl` (only if logind can't set the brightness),
  `systemctl` and `date`, each without a shell. Sound and pictures are analysed in memory
  and never saved. Touch ID stays entirely T1Bridge's: fnstrip only reads its state file to
  draw the prompt.

- **Full frames:** normal bar updates are always sent as whole frames, at most 40 a second.
  On the tested machine, partial updates of every shape tried made the panel stop answering
  for about a second on a few percent of frames (`appletbdrm ... Failed to read response
  (-110)`), which froze touch input too. Whole frames never did. The test screen still sends
  partial updates, so it can show this.
- **Debugging:** while `$XDG_RUNTIME_DIR/fnstrip-record` exists, fnstrip logs events and saves
  every frame to `~/.cache/fnstrip-record` (several MB a second). `tools/record_video.py`
  makes a video from that, with touches drawn on.
- **Upstream changes:** the renderer here is a modified copy of T1Bridge's, so its later fixes
  need merging by hand.

## How it was made

Written with substantial help from an AI coding assistant (Claude), under human direction and
testing.

## Contributing

Reports from other T1 models are the most useful help: see [CONTRIBUTING.md](CONTRIBUTING.md).
Security problems: [SECURITY.md](SECURITY.md).

## License

MIT; see `LICENSE`. Third-party code, icons and fonts are listed in `THIRD_PARTY_NOTICES.md`.
