#!/bin/sh
# home.sh: talks to Home Assistant, for 10-home.toml. It needs curl and jq.
#
#   home.sh check              tries the address and the token, and says what's wrong
#   home.sh list               the names of everything you have; "list light" for the lights only
#
#   home.sh show NAME          its values, as name=value lines: see below
#   home.sh is NAME            succeeds while it's on, to light a button; "is NAME locked" for a state
#   home.sh toggle NAME        on or off: a light, switch, fan, or a group of them
#   home.sh on NAME            also starts a scene or a script
#   home.sh off NAME           "off all" is every light
#   home.sh dim NAME 30        a light at 30 percent; +10 or -10 for brighter or darker
#   home.sh warmer NAME 0.5    the heating, half a degree up; -0.5 for down
#   home.sh open               opens Home Assistant in your browser
#   home.sh call DOMAIN/ACTION 'JSON'     anything else Home Assistant can do
#
# show prints state (On, Off, Locked, 21.5...), unit, brightness (0 to 100), and for heating now and
# set. NAME is as Home Assistant has it, such as light.living_room.
#
# The address and the token are in this file, which only you should be able to read:

settings=${XDG_CONFIG_HOME:-$HOME/.config}/fnstrip/home.conf

#   address=http://homeassistant.local:8123
#   token=THE-LONG-TOKEN
#
# ---------------------------------------------------------------------------------------------

address='' token=''
if [ -r "$settings" ]; then
  while IFS='=' read -r key value || [ -n "$key" ]; do
    case $key in address) address=${value%/} ;; token) token=$value ;; esac
  done <"$settings"
fi

# ask PATH [JSON]: the token goes to curl through a pipe, so it isn't in the list of processes.
ask() {
  printf 'header = "Authorization: Bearer %s"\n' "$token" |
    curl -sf -m "${wait:-2}" -K - -H 'Content-Type: application/json' ${2:+-d "$2"} "$address/api/$1"
}

# call DOMAIN/ACTION JSON: does something, and says so if it can't.
call() {
  # Home Assistant answers when the light has, which can take a moment.
  wait=10 ask "services/$1" "$2" >/dev/null && return
  notify-send "Home Assistant" "That didn't work. To see why: sh ~/.config/fnstrip/rows/home.sh check"
  return 1
}

# with NAME [KEY VALUE]: the JSON for those.
with() { jq -nc --arg n "$1" --arg k "${2:-}" --arg v "${3:-0}" '{entity_id: $n} + if $k == "" then {} else {($k): ($v | tonumber)} end'; }

do=${1:-} name=${2:-}
if [ "$do" != check ] && { [ -z "$address" ] || [ -z "$token" ]; }; then
  [ "$do" = show ] && echo "state=Not set up" && exit
  [ "$do" = is ] || notify-send "Home Assistant" "Not set up yet: 10-home.toml says how"
  exit 1
fi

case $do in
check)
  if [ -z "$address" ] || [ -z "$token" ]; then
    echo "Put the address= and token= lines in $settings"
    exit 1
  fi
  code=$(printf 'header = "Authorization: Bearer %s"\n' "$token" |
    curl -s -m 5 -K - -o /dev/null -w '%{http_code}' "$address/api/")
  case $code in
  200) echo "It works: $address answers, and takes the token." ;;
  401) echo "$address answers, but doesn't take the token. Make a new one, and copy all of it." && exit 1 ;;
  000) echo "Nothing answers at $address. Does that address open in your browser?" && exit 1 ;;
  *) echo "$address answers with error $code. Is it Home Assistant's address?" && exit 1 ;;
  esac
  case $(stat -c %a "$settings") in *00) ;; *) echo "Others on this computer can read the token: chmod 600 $settings" ;; esac
  ;;
list)
  ask states | jq -r --arg d "$name" '.[] | select($d == "" or (.entity_id | startswith($d + ".")))
    | "\(.entity_id)\t\(.state)\t\(.attributes.friendly_name // "")"' | sort | column -t -s "$(printf '\t')"
  ;;
show)
  ask "states/$name" | jq -er '.attributes as $a |
    "state=\(.state | gsub("_"; " ") | (.[:1] | ascii_upcase) + .[1:])",
    "unit=\($a.unit_of_measurement // "")",
    "brightness=\(if .state == "on" then (($a.brightness // 255) / 2.55 | round) else 0 end)",
    (if $a.current_temperature then "now=\($a.current_temperature)" else empty end),
    (if $a.temperature then "set=\($a.temperature)" else empty end)'
  ;;
is) ask "states/$name" | jq -e --arg s "${3:-on}" '.state == $s' >/dev/null ;;
open) systemd-run --user --quiet --collect xdg-open "$address" ;;
toggle) call homeassistant/toggle "$(with "$name")" ;;
on) call homeassistant/turn_on "$(with "$name")" ;;
off)
  if [ "$name" = all ]; then call light/turn_off "$(with all)"; else call homeassistant/turn_off "$(with "$name")"; fi
  ;;
dim)
  case ${3:-} in
  [+-]*) call light/turn_on "$(with "$name" brightness_step_pct "${3#+}")" ;;
  *) call light/turn_on "$(with "$name" brightness_pct "${3:-50}")" ;;
  esac
  ;;
warmer)
  set=$(ask "states/$name" | jq -er --arg by "${3:-0.5}" '.attributes.temperature + ($by | tonumber)') &&
    call climate/set_temperature "$(with "$name" temperature "$set")"
  ;;
call) call "$name" "${3:-{\}}" ;;
*) sed -n '2,/^$/s/^# \{0,1\}//p' "$0" && exit 1 ;;
esac
