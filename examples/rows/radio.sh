#!/bin/sh
# Internet radio for buttons, with mpv:
#   radio.sh NAME ADDRESS   plays a station, or stops it if it's the one that's on. ADDRESS is any
#                           stream or playlist that mpv plays
#   radio.sh play           stops the radio, or plays the last station again
#   radio.sh                prints what's on, as title=, artist= and icon= (▶ or ⏹: what `play`
#                           would do), with the station's name in place of what it doesn't send
#
# While a station plays, its name is in $XDG_RUNTIME_DIR/fnstrip-radio, for a button's `status`.
# It plays as the user service fnstrip-radio, so it goes on when fnstrip restarts. If a station
# won't play: journalctl --user -u fnstrip-radio, and $XDG_RUNTIME_DIR/fnstrip-radio.log.
# For other mpv options, set MPV, such as MPV="mpv --volume=60".

on=${XDG_RUNTIME_DIR:-/tmp}/fnstrip-radio
log=$on.log                                                     # what mpv says, with the titles
last=${XDG_STATE_HOME:-$HOME/.local/state}/fnstrip/radio        # the last station

# start NAME ADDRESS
start() {
  mkdir -p "${last%/*}"
  printf '%s\n' "$1" "$2" >"$last"
  echo "$1" >"$on"
  # The loop brings it back if the station hangs up; one that never plays ends, and leaves `on`.
  systemd-run --user --quiet --collect --unit=fnstrip-radio --description="Radio: $1" \
    --property=StandardOutput="truncate:$log" --property=ExecStopPost="/bin/rm -f '$on'" \
    ${MPV:-mpv} --no-video --msg-level=all=error,cplayer=info,display-tags=info \
    --loop-playlist=inf -- "$2" || rm -f "$on"
}

if [ -z "$1" ]; then
  if [ -r "$on" ]; then
    read -r station <"$on"
    song=$(sed -n 's/^ *icy-title: *//p' "$log" 2>/dev/null | tail -n 1)
    echo icon=⏹
    case $song in
      *" - "*) echo "title=${song#* - }"; echo "artist=${song%% - *}" ;;
      *) echo "title=${song:-$station}"; echo "artist=${song:+$station}" ;;
    esac
  else
    [ -r "$last" ] && read -r station <"$last"
    echo icon=▶
    echo "title=${station:-Radio}"
    echo "artist=${station:+is off}"
  fi
  exit 0
fi

playing=
[ -r "$on" ] && read -r playing <"$on"
systemctl --user stop fnstrip-radio 2>/dev/null
rm -f "$on" "$log"
if [ "$1" != play ]; then
  [ "$1" = "$playing" ] || start "$1" "$2"
elif [ -z "$playing" ] && [ -r "$last" ]; then
  { read -r name; read -r address; } <"$last"
  start "$name" "$address"
fi
