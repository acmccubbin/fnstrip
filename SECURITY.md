# Security

## Reporting a vulnerability

Please report security problems privately, not in a public issue: on GitHub, open the
**Security** tab of this repository and choose **Report a vulnerability**. Include what you
found, how to reproduce it, and what it lets someone do.

This is a one-person project maintained in spare time. I'll acknowledge reports as soon as I
can and keep you posted on a fix. Only the latest release is supported.

## What counts

fnstrip runs as an ordinary user process (no root, no setuid, no `unsafe` code). Worth
reporting:

- anything that lets **another user or process** make fnstrip run commands, read or write
  files, or crash: through T1Bridge's Touch ID state file, the desktop provider, D-Bus
  (media players), audio or camera input, or anything else it reads;
- a way to **use your buttons, rows or the About page while the screen is locked**, where `fnstrip --check`
  says it can tell (see below);
- anything on the project page (`docs/`) that runs code or leaks data in a visitor's browser.

Not a vulnerability: **the config file runs commands by design.** Button `command` and `status`
entries run with `sh -c` as you, so anyone who can edit your `~/.config/fnstrip/config.toml`
can run commands as you. Treat the file like a shell script, and read any config you didn't
write before using it.

**The lock screen:** while the computer is locked, the bar only takes Esc, brightness, keyboard light and
volume, and F1 to F12 while Fn is held. While it shows a Touch ID prompt, it takes no F-keys and no volume. Before it runs anything else, it asks again whether the screen is locked. It has to be able to tell: on
Hyprland it can; elsewhere only if your lock screen tells logind, or you set `locked_status` (lock the screen once, and look
for the padlock). If nothing has ever answered, the bar stays usable; once something has, no answer counts as
locked. Releases up to 0.6.0 don't lock the bar at all.

Problems in T1Bridge itself (the hardware service, Touch ID, the drivers) belong upstream:
[standardagents/t1bridge](https://github.com/standardagents/t1bridge).
