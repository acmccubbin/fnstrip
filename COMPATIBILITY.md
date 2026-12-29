# What works on which desktop

Most of fnstrip only needs [T1Bridge](https://github.com/standardagents/t1bridge) and Linux: the bar, your buttons
and rows, the meters, the brightness and keyboard light sliders, themes. Five things also depend on your desktop,
because each has its own way to lock, to turn the screen off, to notice that you're there, to run a screensaver and to say that a key was pressed:

1. [The bar locks with the screen](#1-the-bar-locks-with-the-screen)
2. [The bar goes dark with the screen](#2-the-bar-goes-dark-with-the-screen)
3. [Touching the bar counts as using the computer](#3-touching-the-bar-counts-as-using-the-computer)
4. [The bar has a screensaver too](#4-the-bar-has-a-screensaver-too), if you turn it on
5. [The F-keys stay after Fn by itself](#5-the-f-keys-stay-after-fn-by-itself), and not after Fn with a key

**None of them is needed for the rest.** Where fnstrip can't tell, it leaves that part out and the bar works as it did
before 0.7. Each has a setting to turn it off, or to tell fnstrip how your desktop does it. To see what it found on yours:

```sh
~/.local/bin/fnstrip --check
```

and look under "Screen".

## Where it's been tried

*Tried* means someone used it on a real Mac. *Should work* means it uses something that isn't special to the setup it was
tried on, but nobody has said so yet. [Tell us](#tell-us-how-it-goes) and this table gets better.

| | Locks with the screen | Dark with the screen | Touches count | Screensaver |
|---|---|---|---|---|
| **Omarchy 4.6** (Hyprland 0.57), 15" 2016 | Tried | Tried, with the author's own desktop provider; the kernel said the same | Tried | Tried, with Omarchy's own |
| **Hyprland 0.57 or later**, elsewhere | Should work | Should work | Should work | If Hyprland calls it a screensaver, or with a setting |
| **Older Hyprland** | Needs a setting | Should work | Should work, if it has `forceidle` | As above |
| **Sway and others like it** | Needs a setting | Should work | Not by itself | Needs a setting |
| **GNOME, KDE Plasma, Cinnamon, Xfce and others** | If it tells logind, or with a setting | Should work | Not by itself | Needs a setting |

fnstrip has also been [reported working](https://github.com/acmccubbin/fnstrip/issues/1) on a 13" (A1706) with Linux
Mint, but with a version from before these.

## 1. The bar locks with the screen

**What you should see.** Lock the screen, and within about a second the bar shows a padlock, the time and the battery. Esc,
brightness, the keyboard light and volume still work. Your buttons, rows, the media buttons and the About page
don't: tapping where they were shakes the padlock. A Touch ID prompt takes the end by the sensor, where the volume is,
and while it shows, Fn doesn't bring F1 to F12. On Omarchy there is one whenever the locked screen is on.
A tap on the prompt hides it until the next lock, or until the screen has been off; your finger on the sensor still unlocks.
Without a prompt, F1 to F12 show while Fn is held, and go when you let go.
Unlock, and the padlock springs open and your row comes back.

**How it knows.** It asks Hyprland, or if there's none, logind (its `LockedHint`). Many lock screens don't tell logind
anything.

**No padlock?** Then your buttons work for anyone while the screen is locked, as they did before 0.7. Give fnstrip a command that exits 0
while the screen is locked and 1 while it isn't, in `~/.config/fnstrip/config.toml`, above the first `[[button]]`:

```toml
locked_status = "pidof -q swaylock"
```

with your lock screen's name for `swaylock` (not tried yet). This only works if that program runs just while the screen is locked.

To see whether logind knows, run this, lock the screen before the 10 seconds are over, and unlock it later. `b true` means it does:

```sh
sleep 10; busctl get-property org.freedesktop.login1 /org/freedesktop/login1/session/auto org.freedesktop.login1.Session LockedHint
```

**Stuck on the padlock?** `locked_status = "off"`, then restart the bar:
`systemctl --user restart t1-touchbar.service`. The bar then never locks. Please [report it](#tell-us-how-it-goes):
that shouldn't happen.

## 2. The bar goes dark with the screen

**What you should see.** When the desktop turns the screen off, the bar goes dark within a second or two, and lights up with the screen again.
On a dark bar nothing can be pressed. If you were moving the keyboard light's slider just then, that light goes off too,
and comes back with the screen.

**How it knows.** From your [desktop provider](README.md#requirements), if it reports the screen (the one that comes with fnstrip doesn't),
or else from the kernel, which is the same on every desktop. With several screens, one that's on is enough. A screen that's
only black, as with most screensavers, is still on, and so is the bar.

**The bar stays lit?** See what the kernel says: run this and let the screen turn off before the 60 seconds are over. A connected screen should say `Off`:

```sh
sleep 60; grep . /sys/class/drm/card*-*/status /sys/class/drm/card*-*/dpms
```

**The bar is dark while the screen is on?** `dark_with_screen = "off"` in the config, above the first `[[button]]`, keeps
it lit; restart the bar as above. If that helps, please [report it](#tell-us-how-it-goes) with the output of that command. If it doesn't, see
[The bar is dark](TROUBLESHOOTING.md#the-bar-is-dark).

## 3. Touching the bar counts as using the computer

**What you should see.** While you use the bar, the screensaver, the lock and the screen turning off all wait, as they do while you
type. A touch on the dark bar lights the screen, and presses nothing. Something lying still on the bar stops counting after
30 seconds.

**How it works.** fnstrip asks Hyprland to start its idle timers afresh. Nothing is typed. Other desktops have no common way
to ask, so there it does nothing: the screen can turn off while you only touch the bar.

**On another desktop,** set a command that tells yours. It runs once a second during a touch. These should do it, but
aren't tried yet:

```toml
touch_activity = "xset s reset"    # X11
# KDE Plasma:
# touch_activity = "busctl --user call org.freedesktop.ScreenSaver /ScreenSaver org.freedesktop.ScreenSaver SimulateUserActivity"
```

We don't know of one for GNOME on Wayland or for Sway. If you do, please say.

**Don't want it?** `touch_activity = "off"`.

## 4. The bar has a screensaver too

**Try it on any desktop:** double-tap Fn and hold, tap **About**, then **Screensaver**, and tap one. It plays until you touch the bar or press Fn. Nothing here
is needed for that.

**Starting by itself** is what depends on your desktop, and it's off until you tap **Off** on that page (it then says **On**), or set `screensaver` in
`~/.config/fnstrip/config.toml`, above the first `[[button]]`. If the page says "can't tell when to start", see below.

The **Omarchy** button needs Omarchy's text (`~/.config/omarchy/branding/screensaver.txt`) and its effects program, `ttfx`. Without them the
button isn't there, and `screensaver = "omarchy"` shows plasma.

**What you should see.** Once it's on, and your desktop's screensaver starts, the bar's covers the whole bar, within about a second. It ends with
the desktop's. When the screen turns off, the bar goes dark; if the screensaver is still running when it's back on, so is the bar's. The lock and a
Touch ID prompt come before it. A touch or Fn brings the bar back at once, and presses nothing.
It also ends Omarchy's screensaver, by asking that one program to quit, as Omarchy does. Other screensavers only hear that the
computer is in use, which may not end them; a `touch_activity` command can.

**How it knows.** It asks Hyprland whether something called a screensaver is showing. Omarchy's is
(`hyprctl layers` lists `org.omarchy.screensaver`).

**The bar's never starts?** Give fnstrip a command that exits 0 while your screensaver runs, and 1 while it doesn't (not tried yet):

```toml
screensaver_status = "xscreensaver-command -time | grep -q 'screen blanked'"
```

Many desktops, GNOME among them, only turn the screen off and have no screensaver. There the bar goes dark instead.

**Not the one your config names?** What was last chosen on the bar counts, until you change the screensaver settings in the config.
`fnstrip --check` says which it is. To forget the bar's: `rm ~/.local/state/fnstrip/screensaver`, and restart the bar.

## 5. The F-keys stay after Fn by itself

**What you should see.** Hold Fn for a second, let go, and Esc and F1 to F12 stay until you tap Fn (not on a locked bar). Hold Fn and press a key,
such as &darr; for Page Down, as long and as often as you like: let go, and you're back on the row you were on.

**How it knows.** T1Bridge tells fnstrip about Fn and touches, not about the keyboard. So while Fn is down, and only then,
fnstrip asks the desktop to say when there's input, as idle timers do (Wayland's `ext-idle-notify-v1`). It hears that there
was some, not which key, or whether it was a key: moving the pointer counts too.

**Where.** Hyprland 0.57 offers it. Other desktops with that protocol should work, but nobody has tried. Without it, everything
is the same but one thing: the F-keys also stay after Fn held for a key.

**To test it.** Double-tap Fn for your extras, then hold Fn and press &darr; for more than a second. You should be back on your extras.

**If it isn't right,** `fn_hold = "back"` in `config.toml` turns the staying off.

## 6. The bar dims when nobody's there

**What you should see.** After 60 seconds without a key, the trackpad or a touch, the bar dims to 40% within a second. Any of them brings it back at
once. A Touch ID prompt isn't dimmed.

**Don't want it?** `dim_after = "off"` in `config.toml`, above the first `[[button]]`. A time such as `"5m"` waits longer, and `dim_brightness` is
what it dims to, in percent.

**How it knows.** From the same Wayland protocol as above (`ext-idle-notify-v1`), asked for as long as fnstrip runs. It hears that there was
input, never what.

**Where.** Hyprland 0.57 offers it. Without it the bar never dims by itself, and `fnstrip --check` says so. `bar_brightness = 70` needs nothing from your
desktop.

## Tell us how it goes

Working or not, [a short report](https://github.com/acmccubbin/fnstrip/issues/new/choose) helps the next person with your desktop. Useful to have:

- all of `~/.local/bin/fnstrip --check`: it names your Mac, distribution, desktop and versions;
- your lock screen, if it isn't your desktop's own (swaylock, hyprlock, i3lock…);
- which of these work: is there a padlock when you lock? Does the bar go dark with the screen? Does the
  screen stay on while you slide on the bar? Does the bar's screensaver, turned on, start with your desktop's?
- any `locked_status`, `touch_activity` or `screensaver_status` that works for you. It can become the default for your desktop;
- if something's wrong, the log:
  `journalctl --user -u t1-touchbar.service -b -o cat | tail -n 50`. Look it over for anything private first.
