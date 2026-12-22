#!/bin/sh
# shot.sh: takes pictures of the screen, for 07-screenshots.toml.
#
#   shot.sh area      a part you drag out; Esc takes none
#   shot.sh window    the window in use (Hyprland or Sway, with jq)
#   shot.sh screen    all of it
#   shot.sh to        prints where they go: to=Folder, to=Clipboard or to=Both
#   shot.sh next      changes that to the next of the three
#   shot.sh open pictures, or open videos: opens the folder they're in
#
# It needs grim, slurp and wl-clipboard, for Hyprland, Sway, niri and others like them.

# Your own folder for PICTURES or VIDEOS, whatever it's called in your language (Bilder, Images),
# or else the one with the English name.
own() {
  dir=$(xdg-user-dir "$1" 2>/dev/null)
  # Without one, it says your home folder.
  if [ -n "$dir" ] && [ "${dir%/}" != "${HOME%/}" ]; then echo "$dir"; else echo "$HOME/$2"; fi
}

# Where the pictures go. For another folder, put it here, such as pictures=$HOME/Pictures/Screenshots
pictures=$(own PICTURES Pictures)

# Where your recorder puts its videos: this only opens it. Omarchy's uses your Videos folder too,
# unless you've set OMARCHY_SCREENRECORD_DIR. For another recorder's, put it here.
videos=${OMARCHY_SCREENRECORD_DIR:-$(own VIDEOS Videos)}

# Where they go before you've chosen: Folder, Clipboard or Both.
to=Folder

# A short word when it's done. For none: say() { :; }
say() { notify-send --transient --expire-time=2000 "$1"; }

state=${XDG_STATE_HOME:-$HOME/.local/state}/fnstrip
chosen=$state/screenshots
[ -r "$chosen" ] && read -r to <"$chosen"

take() {
  file=$pictures/$(date +%F-%H%M%S).png
  case $to in
  Clipboard) grim "$@" - | wl-copy --type image/png && say "Copied" ;;
  Both) mkdir -p "$pictures" && grim "$@" "$file" && wl-copy --type image/png <"$file" && say "Saved and copied" ;;
  *) mkdir -p "$pictures" && grim "$@" "$file" && say "Saved" ;;
  esac
}

case ${1:-} in
area) area=$(slurp) && take -g "$area" ;;
window)
  if [ -n "${SWAYSOCK:-}" ]; then
    area=$(swaymsg -t get_tree | jq -r '.. | select(.focused? == true) | .rect | "\(.x),\(.y) \(.width)x\(.height)"')
  else
    area=$(hyprctl activewindow -j | jq -r 'select(.at) | "\(.at[0]),\(.at[1]) \(.size[0])x\(.size[1])"')
  fi
  if [ -n "$area" ]; then take -g "$area"; else say "No window is in use"; fi
  ;;
screen) take ;;
to) echo "to=$to" ;;
next)
  mkdir -p "$state"
  case $to in Folder) echo Clipboard ;; Clipboard) echo Both ;; *) echo Folder ;; esac >"$chosen"
  ;;
open)
  [ "${2:-}" = videos ] && dir=$videos || dir=$pictures
  mkdir -p "$dir" && systemd-run --user --quiet --collect xdg-open "$dir"
  ;;
esac
