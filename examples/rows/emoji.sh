#!/bin/sh
# emoji.sh EMOJI: puts an emoji (or any text) into the app you're in, for the emoji rows in the
# languages folder.
#
# This is for Omarchy: its own command, which pastes the emoji through the clipboard. On another
# desktop, put a # before that line, and take the # off one of the others. Only
# Omarchy's has been tried.

omarchy-menu-emoji-insert "$1"

# Other Wayland desktops that let apps type (Hyprland, Sway, others built on wlroots):
# wtype "$1"

# X11, any desktop:
# xdotool type "$1"

# GNOME and KDE Plasma on Wayland don't let wtype type. This copies it, to paste with Ctrl+V:
# printf %s "$1" | wl-copy
