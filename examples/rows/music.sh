#!/bin/sh
# Controls for whatever is playing, for buttons, with playerctl:
#   music.sh                 prints title= artist= player= part= (how far, 0 to 100) left= (time)
#                            and icon= (⏸ while it plays, or else ▶)
#   music.sh play            plays or pauses
#   music.sh next, previous  another song
#   music.sh seek 10-        10 seconds back; 30+ is 30 seconds on
#   music.sh shuffle         turns shuffle on or off, in players that have it
#   music.sh shuffling       succeeds while it's on (for a button's `status`)
#   music.sh switch          takes the next player that's open, until that one closes
#
# It acts on the player you switched to, or else the one that's playing, or else the one you last
# used here, or else the first.
# For only some players, set PLAYERS, such as PLAYERS=spotify,mpv.

command -v playerctl >/dev/null || { echo "title=Needs playerctl"; echo "artist="; exit 0; }
chosen=${XDG_RUNTIME_DIR:-/tmp}/fnstrip-player
used=$chosen.used
tab=$(printf '\t')

# A line per player: its full name, status, position and length (millionths of a second), short
# name, artist and title. The dashes are for what's missing: `read` skips an empty field.
list=$(playerctl ${PLAYERS:+--player="$PLAYERS"} --all-players metadata --format \
  "{{playerInstance}}$tab{{status}}$tab-{{position}}$tab-{{mpris:length}}$tab{{playerName}}$tab-{{artist}}$tab-{{title}}" 2>/dev/null)
want=
last=
[ -r "$chosen" ] && read -r want <"$chosen"
[ -r "$used" ] && read -r last <"$used"
line=$(printf '%s\n' "$list" | awk -F '\t' -v want="$want" -v last="$last" '
  $1 == want { mine = $0 } $1 == last { before = $0 } $2 == "Playing" && !playing { playing = $0 } NR == 1 { first = $0 }
  END { print mine ? mine : playing ? playing : before ? before : first }')
IFS=$tab read -r player status position length name artist title <<END
$line
END

case $1 in
  "")
    if [ -z "$player" ]; then
      printf '%s\n' title="Nothing playing" artist= player=none part=0 left= icon=▶
      exit 0
    fi
    [ "$status" = Playing ] && icon=⏸ || icon=▶
    position=${position#-} length=${length#-} title=${title#-} artist=${artist#-}
    position=$((${position:-0} / 1000000)) length=$((${length:-0} / 1000000))
    printf '%s\n' "title=${title:-$name}" "artist=$artist" "player=$name" "icon=$icon"
    # A live stream has no length.
    if [ $length -gt 0 ] && [ $position -le $length ]; then
      left=$((length - position))
      printf 'part=%d\nleft=-%d:%02d\n' $((position * 100 / length)) $((left / 60)) $((left % 60))
    else
      printf 'part=0\nleft=live\n'
    fi
    ;;
  shuffling) [ -n "$player" ] && [ "$(playerctl --player="$player" shuffle 2>/dev/null)" = On ] ;;
  switch)
    printf '%s\n' "$list" | awk -F '\t' -v now="$player" '
      NR == 1 { first = $1 } after { print $1; found = 1; exit } $1 == now { after = 1 }
      END { if (!found) print first }' >"$chosen"
    ;;
  *)
    [ -n "$player" ] || exit 0
    echo "$player" >"$used"
    case $1 in
      play) playerctl --player="$player" play-pause ;;
      next | previous) playerctl --player="$player" "$1" ;;
      seek) playerctl --player="$player" position "$2" ;;
      shuffle) playerctl --player="$player" shuffle toggle ;;
      *) echo "usage: $0 [play|next|previous|seek N+|seek N-|shuffle|shuffling|switch]" >&2; exit 2 ;;
    esac
    ;;
esac
