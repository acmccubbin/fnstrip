# Troubleshooting

Start with the setup check. It names most of what's below, and how to fix it:

```sh
~/.local/bin/fnstrip --check
```

`~/.local/bin/fnstrip --setup` also offers to fix what it can, asking before each change.

**fnstrip or T1Bridge?** [T1Bridge](https://github.com/standardagents/t1bridge) runs the hardware: the panel,
touches, Fn, and Esc and the F-keys. fnstrip only draws the bar and says what was tapped. To see which one a
problem belongs to, try T1Bridge's own bar for a moment:

```sh
~/.local/bin/fnstrip --stop
```

If the problem is still there, it's T1Bridge's. To come back to fnstrip:

```sh
~/.local/bin/fnstrip --start
```

(Up to 0.8.1, by hand: rename `~/.config/t1bridge/renderer` to `renderer.off`, or back, and
`systemctl --user restart t1-touchbar.service`.)

What follows was true of T1Bridge 0.1.12. Some fixes come from other people's reports, linked with each: where
fnstrip's author hasn't tried one, it says so.

- [The bar is dark](#the-bar-is-dark): [after sleep](#after-sleep), [after a kernel update](#after-a-kernel-update),
  [since startup](#since-startup), [without a desktop](#at-the-login-screen-or-without-a-desktop)
- [The bar is frozen after logging in again](#the-bar-is-frozen-after-logging-in-again)
- [Fn does nothing](#fn-does-nothing)
- [The F-keys stay after Page Down or forward delete](#the-f-keys-stay-after-page-down-or-forward-delete)
- [A button does nothing, but its command works in a terminal](#a-button-does-nothing-but-its-command-works-in-a-terminal)
- [Unknown section `[[button]]`](#unknown-section-button)
- [The fingerprint reader stops working](#the-fingerprint-reader-stops-working)
- [Holding Esc doesn't work](#holding-esc-doesnt-work)
- [The bar doesn't lock with the screen, or stays locked](#the-bar-doesnt-lock-with-the-screen-or-stays-locked)
- [The bar stays lit, or the screen turns off while you use the bar](#the-bar-stays-lit-or-the-screen-turns-off-while-you-use-the-bar)
- [The bar's screensaver doesn't start, or isn't the one in the config](#the-bars-screensaver-doesnt-start-or-isnt-the-one-in-the-config)
- [Brightness jumps back](#brightness-jumps-back)
- [It's something else](#its-something-else)

## The bar is dark

First ask T1Bridge how it's doing:

```sh
sudo t1bridge status
```

### After sleep

T1Bridge doesn't support sleep yet: the panel often stays dark, even when everything in `t1bridge status` is
ready. fnstrip can't wake it, as that takes root and a change to T1Bridge's driver. **Restarting the Mac** should
bring it back; if not, shut it down fully and start it again.

Fixes are being worked on in T1Bridge's [issue 18](https://github.com/standardagents/t1bridge/issues/18) and
[pull request 58](https://github.com/standardagents/t1bridge/pull/58). People there share sleep scripts that work
for them. They differ by model and by kind of sleep, run as root, and call the Mac's firmware, so read one
before you use it, and don't try its commands one by one while the Mac is awake: that has left a bar dark until a
full shutdown.

### After a kernel update

T1Bridge's kernel modules are built again for each new kernel, and that can fail. See if they were:

```sh
dkms status
uname -r
```

T1Bridge should be listed as `installed` for the kernel you're running. T1Bridge 0.1.12 doesn't build on Linux
7.4, or on kernels that have its USB changes early, such as Omarchy's 7.3.8:
[pull request 78](https://github.com/standardagents/t1bridge/pull/78) has the fix. Until a release includes it,
starting the previous kernel, if your system kept it, also works. **If the update said not to restart, don't**
until the build is fixed.

### Since startup

If `t1bridge status` says `usb-configuration: unexpected`, look for **usbmuxd**, which many systems install for
iPhone support. Its udev rule switches the T1 to a mode without the Touch Bar.
[Issue 64](https://github.com/standardagents/t1bridge/issues/64) has a changed copy of the rule that leaves iPhones
working (not tried by fnstrip's author).

If everything is `ready` and the bar is still dark, shut the Mac down fully and start it again.

### At the login screen, or without a desktop

T1Bridge lights the bar only for a graphical session, so it's dark in a text console
([issue 83](https://github.com/standardagents/t1bridge/issues/83)). On recent GNOME login screens it's dark until
you log in ([issue 63](https://github.com/standardagents/t1bridge/issues/63)).

## The bar is frozen after logging in again

**This is rare. Locking, sleeping and restarting don't cause it.** It takes logging out of the desktop and back in
while Linux still has your background services running, because:

- another device is connected to the Mac over SSH;
- you've set your services to keep running after you log out ("lingering"); or
- you logged in again within about 10 seconds: Linux waits that long before it stops them.

The bar is then lit, but nothing you tap works. T1Bridge's service stopped when you logged out, and it starts along
with your background services, which were already running.

To start it now, and with every login from here on:

```sh
systemctl --user add-wants graphical-session.target t1-touchbar.service
systemctl --user start t1-touchbar.service
```

While the bar is stopped like this, `fnstrip --setup` offers this too. To undo it:

```sh
rm ~/.config/systemd/user/graphical-session.target.wants/t1-touchbar.service
systemctl --user daemon-reload
```

(From T1Bridge's [pull request 53](https://github.com/standardagents/t1bridge/pull/53), tested there on
Omarchy; [80](https://github.com/standardagents/t1bridge/pull/80) is similar, on GNOME.)

## The F-keys stay after Page Down or forward delete

Tap Fn to go back to your row. Held by itself for a second, Fn makes the F-keys stay, and used with a key it shouldn't.
fnstrip asks your desktop whether a key was pressed; `fnstrip --check` says, under "Screen", if yours can't tell. Then put
`fn_hold = "back"` in `~/.config/fnstrip/config.toml`, above the first `[[button]]`, and restart fnstrip.

The other way round, if they don't stay: don't touch the trackpad or move the mouse while you hold Fn. That's input too.

## Fn does nothing

No F-keys, and no rows on a double-tap. Usually a **key remapper** (keyd, kanata, xremap, input-remapper) has
taken the built-in keyboard for itself, so T1Bridge can't see Fn
([issue 55](https://github.com/standardagents/t1bridge/issues/55), about keyd). To make sure, stop it for a moment:

```sh
sudo systemctl stop keyd
```

If Fn works now, either:

- **leave the built-in keyboard out of keyd.** `sudo keyd monitor` shows each keyboard's id as you type. Put it
  in `/etc/keyd/default.conf` with a `-` in front:

  ```ini
  [ids]
  *
  -PUT:THE_ID_HERE
  ```

  Your desktop's own settings can still swap keys on it, such as [Caps Lock and Esc](#holding-esc-doesnt-work);
- or wait for T1Bridge's fix, [pull request 70](https://github.com/standardagents/t1bridge/pull/70).

Then `sudo systemctl start keyd`. (Not tried by fnstrip's author.)

## A button does nothing, but its command works in a terminal

The bar can start before your desktop has set `PATH`, the list of folders that commands are looked up in. It then
doesn't find yours, often those in `~/.local/bin`, and the log says `not found`:

```sh
journalctl --user -u t1-touchbar.service -b -o cat | grep 'not found'
```

`fnstrip --setup` finds these, and offers to add the folder. Or write the command's full path in your
config, such as `~/.local/bin/my-script`.

By hand: `systemctl --user edit t1-touchbar.service`, add these lines (`%h` is your home directory), and restart
the service:

```ini
[Service]
Environment="PATH=%h/.local/bin:/usr/local/bin:/usr/bin:/bin"
```

## Unknown section `[[button]]`

The file is newer than your fnstrip. Up to 0.9.0, each button in a config file started with `[[extras]]`. Since then it's
`[[button]]`, because that's what it is: one button, and in a row file it isn't even in the extras row. An older fnstrip doesn't know
the newer name, and leaves out those buttons. Either:

- [update fnstrip](https://github.com/acmccubbin/fnstrip/releases), or
- write `[[extras]]` in place of `[[button]]` in that file.

**Your own files have `[[extras]]`?** They keep working, and there's no plan to change that. Use `[[button]]` for new ones. To change
over, `fnstrip --new-config` writes a copy of your config folder with the newer name, and says how to swap the two.

## The fingerprint reader stops working

If it worked for a while and then not at all, it may be a limit that T1Bridge's users have run into: after about 68
fingerprint sessions, the T1 chip accepts no more. A lock screen that keeps asking for a finger uses them up while
you're away. See T1Bridge's [issue 14](https://github.com/standardagents/t1bridge/issues/14). This shows whether it's that:

```sh
journalctl -b -u t1bridge-keybag | grep 'keybag failed'
```

Lines with `load biometric keybag failed`, again and again, mean it is. Your password still works. A restart cleared it on
the Mac fnstrip is made on; others shut down fully. fnstrip has no part in Touch ID, except that a tap on its
prompt cancels a session while the screen is unlocked. While it's locked, a tap only hides the prompt, and your finger still works.

## Holding Esc doesn't work

T1Bridge can only tap Esc, not hold it down ([issue 71](https://github.com/standardagents/t1bridge/issues/71)), so
apps that ask you to hold Esc don't see it held. No renderer can change that.

A real key can be held, so you could make Caps Lock an Esc key, in your desktop's keyboard settings:

- **Hyprland:** `kb_options = caps:escape` in the `input` section of its config. If you have other options
  there, separate them with commas.
- **GNOME:** in the Tweaks app, under Keyboard, Additional Layout Options, Caps Lock behavior.
- **KDE Plasma:** in System Settings, under Keyboard, the advanced options for key bindings.

(Not tried by fnstrip's author. A key remapper such as keyd can do it too, but see [above](#fn-does-nothing).)

## The bar doesn't lock with the screen, or stays locked

While the screen is locked, the bar shows a padlock. `fnstrip --check` says, under "Screen", how it knows:

- **Hyprland:** it's asked directly, whichever lock screen you use. Older versions can't say (0.57 can).
- **logind:** some desktops tell it when they lock. Many lock screens don't, and then the bar never locks. Set
  `locked_status` in `~/.config/fnstrip/config.toml`, above the first `[[button]]`, to a command that exits 0 while
  the screen is locked, such as `locked_status = "pidof -q swaylock"`, and restart fnstrip.
- **locked_status:** your command. If the bar stays locked, try it in a terminal: `echo $?` right after it should
  show 1 while the screen isn't locked.

If what fnstrip asks stops answering, the bar counts as locked until it does again, and the log says so:
`journalctl --user -u t1-touchbar.service -b | grep lock:`. `locked_status = "off"` turns all this off.

Which desktops do this by themselves, and how to test yours: [COMPATIBILITY.md](COMPATIBILITY.md#1-the-bar-locks-with-the-screen).

## The bar stays lit, or the screen turns off while you use the bar

Both depend on your desktop. [COMPATIBILITY.md](COMPATIBILITY.md) says what to expect on which, and what to set if yours
is different. A bar that's dark while the screen is on may be this too: try `dark_with_screen = "off"`.

## The bar's screensaver doesn't start, or isn't the one in the config

It's off until you turn it on: double-tap Fn and hold, tap **About**, **Screensaver**, then **Off**, which turns to **On**. From then on it runs while your
desktop's screensaver does. A screen that only turns off isn't one: the bar goes dark with it instead. `fnstrip --check` says, under "Screen", whether
the bar can tell on your desktop; [COMPATIBILITY.md](COMPATIBILITY.md#4-the-bar-has-a-screensaver-too) has what to set if it can't.

What you choose on the bar counts until the screensaver settings in the config change. To go by the config now,
`rm ~/.local/state/fnstrip/screensaver` and restart fnstrip.

## Brightness jumps back

GNOME's automatic screen brightness undoes changes it didn't make
([issue 61](https://github.com/standardagents/t1bridge/issues/61)). Turn it off in Settings, or with:

```sh
gsettings set org.gnome.settings-daemon.plugins.power ambient-enabled false
```

## It's something else

The project page has a [shorter list](https://www.mccubbin.info/fnstrip/#docs) of other things to try, and
[If fnstrip stops](README.md#if-fnstrip-stops) says what happens when it does. Still stuck?
[Open an issue](https://github.com/acmccubbin/fnstrip/issues/new/choose): the form asks for what's needed.
