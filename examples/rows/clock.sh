#!/bin/sh
# clock.sh: the time in other places, for 06-clocks.toml.
#
#   clock.sh Asia/Tokyo   the time there: time=09:30, day=Tue, icon=☀️, offset=+16h
#   clock.sh              the time here, and hours=+3 h if the clocks are moved
#   clock.sh move 1       moves all of them an hour on, or back with -1
#   clock.sh now          back to now; they also go back by themselves, two minutes after the last tap
#   clock.sh moved        succeeds while they're moved
#   clock.sh format       changes all of them from 15:00 to 3:00 PM, and back

moved=${XDG_RUNTIME_DIR:-/tmp}/fnstrip-clock-moved
state=${XDG_STATE_HOME:-$HOME/.local/state}/fnstrip
twelve=$state/clock-12h   # there while they show 3:00 PM

hours=0
[ -n "$(find "$moved" -mmin -2 2>/dev/null)" ] && read -r hours <"$moved"

case ${1:-} in
move)
  hours=$((hours + $2))
  # A week each way is plenty.
  [ $hours -ge -168 ] && [ $hours -le 168 ] && echo $hours >"$moved"
  exit 0
  ;;
now) rm -f "$moved"; exit 0 ;;
moved) [ "$hours" != 0 ]; exit ;;
format)
  mkdir -p "$state"
  rm "$twelve" 2>/dev/null || : >"$twelve"
  exit 0
  ;;
esac

at=$(($(date +%s) + hours * 3600))
[ -e "$twelve" ] && format='%-I:%M %p' || format=%H:%M
here=$(date -d "@$at" +%z)
if [ -n "${1:-}" ]; then
  # An unknown name would quietly give the time in London.
  [ -e "/usr/share/zoneinfo/$1" ] || { echo "there is no time zone called $1" >&2; exit 1; }
  export TZ="$1"
fi
date -d "@$at" "+time=$format%nday=%a%nhour=%H%nzone=%z" | awk -v here="$here" -v moved="$hours" '
  # Minutes ahead of UTC, from +0530.
  function minutes(zone) { return (substr(zone, 1, 1) "1") * (substr(zone, 2, 2) * 60 + substr(zone, 4, 2)) }
  /^hour=/ { hour = substr($0, 6) + 0; print "icon=" (hour >= 7 && hour < 19 ? "☀️" : "🌙"); next }
  /^zone=/ {
    gap = minutes(substr($0, 6)) - minutes(here)
    sign = gap < 0 ? "-" : "+"; if (gap < 0) gap = -gap
    print "offset=" sign int(gap / 60) (gap % 60 ? sprintf(":%02d", gap % 60) : "") "h"
    print "hours=" (moved == 0 ? "now" : (moved > 0 ? "+" : "-") (moved < 0 ? -moved : moved) " h")
    next
  }
  { print }'
