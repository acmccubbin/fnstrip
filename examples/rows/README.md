# Rows to add

Each file here is a row of buttons. They're meant to be played with: back up your config, copy them in,
change things and look, then copy the buttons you like into files of your own.

fnstrip doesn't install any of them: copy the ones you
want, and change them as you like. They're config, not code, so there's nothing to compile.

| Row | What it shows | Needs | Tried |
| --- | --- | --- | --- |
| [`01-meetings`](01-meetings.toml) | Mic, your camera with its picture, do not disturb, keep awake, a timer | [`timer.sh`](timer.sh), `wpctl`, [`contrib/t1-webcam`](../../contrib/t1-webcam/README.md) | Yes |
| [`02-music`](02-music.toml) | Controls for whatever is playing, how far it is, and a choice of player | [`music.sh`](music.sh), `playerctl` | Yes |
| ↳ [`music/01-radio`](music/01-radio.toml) | Six radio stations, and the song that's on | [`radio.sh`](radio.sh), `mpv`; `mpv-mpris` for the main play button | Yes |
| [`03-agents`](03-agents.toml) | How much of your Claude Code, Codex and Antigravity limits is used | Omarchy, or those tools | Not Codex |
| ↳ [`agents/01-claude`](agents/01-claude.toml) | Claude Code in detail, with your most used models | [`claude-history.sh`](claude-history.sh), `jq` | Yes |
| ↳ [`agents/02-codex`](agents/02-codex.toml) | Codex's limits and use, and buttons to start it | Omarchy | No |
| ↳ [`agents/03-antigravity`](agents/03-antigravity.toml) | The same for Antigravity | Omarchy | Values |
| [`04-focus`](04-focus.toml) | A 25-minute timer, breaks, and how many you've finished today and this week | [`timer.sh`](timer.sh), `notify-send` | Yes |
| ↳ [`focus/01-timers`](focus/01-timers.toml) | Three timers you can pause, reset, and give more or less time | [`timer.sh`](timer.sh), `notify-send` | Yes |
| [`05-weather`](05-weather.toml) | Now and seven days, with icons; type your town on the bar. °C or °F, by country or as you set it | [`weather.sh`](weather.sh), `curl`, `jq`, Noto Color Emoji | Yes |
| ↳ [`weather/01-hours`](weather/01-hours.toml) | The coming hours, wind and sun | The same | Yes |
| [`06-clocks`](06-clocks.toml) | The time in seven cities, now or some hours from now | [`clock.sh`](clock.sh) | Yes |
| [`07-screenshots`](07-screenshots.toml) | Areas, windows, everything: to a folder or to paste; text, colours, recording | [`shot.sh`](shot.sh), `grim`, `slurp`, `wl-clipboard`, `tesseract`, `hyprpicker` | Yes |
| [`08-languages`](08-languages.toml) | A button for each language you type in, found by itself; opens the emojis | [`languages.sh`](languages.sh), Hyprland, `jq` | Yes |
| ↳ [`languages/01-faces`](languages/01-faces.toml), [`02-hands`](languages/02-hands.toml), [`03-hearts`](languages/03-hearts.toml), [`04-things`](languages/04-things.toml) | Emojis: a tap puts one into the app you're in | [`emoji.sh`](emoji.sh), Noto Color Emoji; Omarchy, `wtype`, `xdotool` or `wl-copy` | Omarchy only |
| [`09-apps`](09-apps.toml) | A button for each app or page you use most, and how to add any | Omarchy, or your own commands | Partly |
| [`10-home`](10-home.toml) | Lights, plugs, scenes, heating and sensors | [`home.sh`](home.sh), a [Home Assistant](https://www.home-assistant.io) and a token from it, `curl`, `jq` | Only with a stand-in |

Those with an arrow are **subrows**: a button in the row above opens them.

**On another desktop than Omarchy?** Where a button depends on the desktop, the live lines are the
ones we use, on Omarchy, and those for GNOME, KDE Plasma, Cinnamon and others are below them as
comments: put yours in their place. Those come from each desktop's own tools, but we can't try
them all, so please say if one doesn't work.

They're starting points, and "Tried" says how far each has been tested. If one doesn't work for
you, or you know a better command, please open an issue.

## Add one

To look around, copy them all, and delete what you don't need afterwards:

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
[why, and what to do](../../TROUBLESHOOTING.md#unknown-section-button). (Built fnstrip from source? The examples are in its folder.)

1. **Restart.** fnstrip notices the new files, and its About page opens on the bar. Tap **Restart** there.
2. **Look around.** Double-tap Fn and hold for the menu, and tap a row.
3. **Tweak it live.** Open a file in `~/.config/fnstrip/rows/` in any editor: it says what its lines do.
   Change something, save, tap Restart, look. Repeat.
4. **Make it your own.** Copy the `[[button]]` blocks you like into a file of yours, such as
   `01-mine.toml`, and delete the files you don't need. The menu follows.

If something looks empty, `fnstrip --check` says which button, and why: often it's a program you don't
have. These rows run commands as you, and some look things up on the internet while they show, such as
the weather. To put everything back: `rm -r ~/.config/fnstrip && mv ~/fnstrip-backup ~/.config/fnstrip`.

Or only some, with the scripts and folders they need, from the folder you got them in:

```sh
cp -rn fnstrip-$V/examples/rows/{02-music.toml,music,music.sh,radio.sh} ~/.config/fnstrip/rows/
```

**The menu:** double-tap Fn **and hold** for a moment. It has a button for each row, and **About** at
the right end, and stays until you tap one or press Fn.

A button with `opens = "menu"` shows it too.

**A quick double-tap** shows your extras row, the buttons in `config.toml`. For another row there, put
its name in `config.toml`, above the buttons: `double_tap = "music"`. The extras row then takes its place in
the menu. One press of Fn leaves any row.

**Have a `00-menu.toml`?** Up to 0.7.0, that file made the menu. You don't need it any more, and can delete it.

**Remove one** by deleting its file (or renaming it so it doesn't end in `.toml`), **change
one** by editing it: fnstrip notices those too.

**Names:** anything that ends in `.toml`, except `main.toml` (`main` is an older name for the
extras row, the one in `config.toml`) and names that start with a dot. Rows show in name order, so the numbers set the
order: rename `04-focus.toml` to `01-focus.toml` to put it first. Keep the 0 in front: `10-` sorts
before `2-`. A menu calls a row by its `title = "Focus"`, or else by its file's name.

**Subrows:** a folder with a row's name holds rows of its own:

```
rows/03-agents.toml          a button with opens = "agents/claude"
rows/agents/01-claude.toml   the row it shows
```

- One press of Fn goes back up to the row above, and another leaves. The back button beside Esc,
  with **‹** and **fn** on it, does the same. Esc itself is always just Esc: a tap on it goes to
  the app you're using, and never changes the row.
- They aren't in the menu: only buttons open them.
- The folder's name has no number, so you can renumber the row without touching the folder.
- A subrow also works as a row, and the other way round: move the file, and change what opens it.
- There are no subrows of subrows. A folder called `main` goes with the extras row, in `config.toml`.

**Where buttons go:** each button is at one of the two ends of the row, and the gap is what's left
between them. Camera, mic and vpn go to the left, after Esc; meters and custom buttons go to the right
end. `side = "left"` or `side = "right"` in a button moves it to the other end. In `03-agents.toml`,
three buttons have `side = "left"`, and two are at the right without it. At each end they're in
the order of the file.

**Limits:** 10 buttons in a row, 10 rows, and 10 subrows in each folder. Every button has
the same size. More than 10 rows? Group some.

`opens` uses the name without `.toml` and without a number in front: `opens = "music"` shows
`02-music.toml`, and still does when you rename it `05-music.toml`.

A script a row needs can sit in the same folder: fnstrip only takes the `.toml` files as rows.

`fnstrip --check` lists the rows it found, what each button reads and any mistakes, and
`fnstrip --preview` draws them all to a picture, without the Touch Bar.

## What keeps running

- **What a button starts directly** belongs to fnstrip's service, and ends when that service stops or
  restarts. A Restart from the About page (or `fnstrip --restart`) only replaces fnstrip itself.
- **What it starts with `systemd-run --user`** has a service of its own, so it goes on through any
  restart of fnstrip, until you stop it or log out. The radio, the timers and some of the
  keep-awake lines work this way. Use it for apps: `systemd-run --user --collect firefox`.
- **Nothing cleans those up when you delete the row.** `systemctl --user list-units 'fnstrip-*'`
  lists what's running, and `systemctl --user stop fnstrip-radio`, say, stops it. A radio that you
  paused is still open; tap its station to stop it.

## Make your own

A row is a file of up to 10 `[[button]]` buttons, the same as in `config.toml`:

```toml
title = "Mine"

[[button]]
# A command, and a label.
icon = "custom"
label = "Lock"
command = "loginctl lock-session"

[[button]]
# Values from any program that prints name=value lines, or JSON.
icon = "custom"
source_command = "my-script"
every = "1m"
label = "Builds"
text1 = "{passed} passed"
text2 = "{failed} failed"

[[button]]
# Shows the row in radio.toml.
icon = "custom"
label = "Radio"
opens = "radio"
```

A few things worth knowing:

- `status` runs every second while the row shows, so keep it quick. For values that change
  slowly, set `every`.
- Start apps with `systemd-run --user --collect NAME`, or they close when fnstrip restarts.
- Keep passwords and tokens out of these files, as [`10-home.toml`](10-home.toml) does.

Every setting is explained in [`config/default.toml`](../../config/default.toml), which
`fnstrip --print-default-config` prints too.

**Read a row you got from someone else before you use it:** its commands run as you.
Made one that others could use? You don't need a pull request to use or share it: it's one
file. If you'd like it listed here, open an issue.
