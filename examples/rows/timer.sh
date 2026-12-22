#!/bin/sh
# Timers for buttons, each with a NAME of its own:
#   timer.sh NAME MINUTES                    prints how far it is, as used=40 and left=18m, and
#                                            what a tap would do: icon=▶ or icon=⏸
#   timer.sh NAME MINUTES play [MESSAGE]     starts it, pauses it, or goes on; at the end, it
#                                            notifies you
#   timer.sh NAME MINUTES reset              clears it; if it's clear, back to MINUTES
#   timer.sh NAME MINUTES toggle [MESSAGE]   starts it, or clears it: play and reset in one button
#   timer.sh NAME MINUTES add N              N minutes more, or less with -N: of the time left
#                                            once it has started, or else of its length
#   timer.sh NAME count                      prints how many were started today, as count=3
#   timer.sh NAME done                       prints how many ran to their end, as done=3, and for
#                                            how long, as time=1h 15m; view=Today or view=Week
#   timer.sh NAME view                       changes `done` from today to this week, and back
#
# MINUTES is the length to begin with. One set with `add` is remembered, until you change MINUTES.
# A timer goes on when fnstrip restarts, but not when you log out. It needs systemd and notify-send.

# What happens at the end. An urgent notification shows even with do not disturb on, and stays until
# you've seen it. For a quieter one, take out --urgency=critical. For a sound too, take the # off:
notify() {
  notify-send --urgency=critical "$1"
  # pw-play /usr/share/sounds/freedesktop/stereo/complete.oga
}

name=$1
file=${XDG_RUNTIME_DIR:-/tmp}/fnstrip-timer-$name   # while it runs: its end, length and message
paused=$file.paused                                 # while it's paused: the same, but time left
state=${XDG_STATE_HOME:-$HOME/.local/state}/fnstrip
log=$state/timers
set_length=$state/timer-$name                       # MINUTES, and the length set instead
week=$state/timer-$name.week                        # there while `done` shows the week
if [ "$2" = count ]; then
  count=$(grep -c "^$(date +%F) $name\$" "$log" 2>/dev/null)
  echo "count=${count:-0}"
  exit 0
fi
if [ "$2" = done ]; then
  view=Today since=$(date +%F)
  # This week, from Monday.
  [ -e "$week" ] && view=Week since=$(date -d "-$(($(date +%u) - 1)) days" +%F)
  echo "view=$view"
  # "more" is time added to one that was over: not another one.
  cat "$log" 2>/dev/null | awk -v since="$since" -v name="$name" '
    $1 >= since && $2 == name && $3 == "done" { done++ }
    $1 >= since && $2 == name && ($3 == "done" || $3 == "more") { minutes += $4 }
    END {
      hours = int(minutes / 60)
      print "done=" done + 0
      print "time=" (hours ? hours "h " : "") minutes % 60 "m"
    }'
  exit 0
fi
if [ "$2" = view ]; then
  mkdir -p "$state"
  rm "$week" 2>/dev/null || : >"$week"
  exit 0
fi

# Quick taps take turns.
if [ -n "$3" ]; then
  mkdir -p "$state"
  exec 9>"$file.lock"
  flock 9 2>/dev/null
fi
minutes=$2
[ -r "$set_length" ] && read -r from to <"$set_length" && [ "$from" = "$2" ] && minutes=$to
now=$(date +%s)
end= rest= length= kind= message=
if [ -r "$file" ]; then
  { read -r end length kind; read -r message; } <"$file"
elif [ -r "$paused" ]; then
  { read -r rest length kind; read -r message; } <"$paused"
fi
if [ "$2" = over ]; then
  # Its end, as run() asked: write it down, and say so.
  [ -n "$end" ] && echo "$(date +%F) $name ${kind:-done} $((length / 60))" >>"$log"
  notify "$message"
  exit 0
fi
length=${length:-$(($2 * 60))}

clear() {
  systemctl --user stop "fnstrip-timer-$name.timer" 2>/dev/null
  rm -f "$file" "$paused"
}

# run END LENGTH MESSAGE: (re)starts it, to notify you at END: by the clock, so also when the
# computer slept meanwhile (then as soon as it wakes up).
run() {
  clear
  printf '%s\n' "$1 $2 $kind" "$3" >"$file"
  systemd-run --user --quiet --collect --unit="fnstrip-timer-$name" --on-calendar="@$1" \
    --timer-property=AccuracySec=1s sh "$(realpath "$0")" "$name" over 9>&-
}

start() {
  echo "$(date +%F) $name" >>"$log"
  kind=
  run $((now + minutes * 60)) $((minutes * 60)) "${1:-$minutes minutes are over}"
}

case $3 in
  play)
    if [ -n "$rest" ]; then
      run $((now + rest)) "$length" "$message"
    elif [ -n "$end" ] && [ "$end" -gt "$now" ]; then
      clear
      printf '%s\n' "$((end - now)) $length $kind" "$message" >"$paused"
    else
      start "$4"
    fi
    ;;
  toggle) if [ -n "$end$rest" ]; then clear; else start "$4"; fi ;;
  reset) if [ -n "$end$rest" ]; then clear; else rm -f "$set_length"; fi ;;
  add)
    seconds=$(($4 * 60))
    if [ -n "$rest" ]; then
      [ $((rest + seconds)) -gt 0 ] && [ $((rest + seconds)) -le 59940 ] &&
        printf '%s\n' "$((rest + seconds)) $((length + seconds)) $kind" "$message" >"$paused"
    elif [ -z "$end" ]; then
      # Never down to nothing, nor more than the button has room for.
      minutes=$((minutes + $4))
      [ $minutes -ge 1 ] && [ $minutes -le 999 ] && echo "$2 $minutes" >"$set_length"
    elif [ "$end" -le "$now" ]; then
      # It was over: this many minutes more, from now.
      kind=more
      [ $seconds -gt 0 ] && run $((now + seconds)) $seconds "$message"
    elif [ $((end + seconds)) -gt "$now" ] && [ $((end + seconds - now)) -le 59940 ]; then
      run $((end + seconds)) $((length + seconds)) "$message"
    fi
    exit 0
    ;;
  *)
    if [ -n "$end" ] && [ "$end" -gt "$now" ]; then echo icon=⏸; else echo icon=▶; fi
    if [ -z "$end$rest" ]; then
      echo used=0
      echo "left=${minutes}m"
    elif [ -n "$end" ] && [ "$end" -le "$now" ]; then
      echo used=100
      echo left=over
    else
      left=${rest:-$((end - now))}
      echo "used=$((100 - left * 100 / length))"
      if [ $left -lt 60 ]; then echo "left=${left}s"; else echo "left=$(((left + 59) / 60))m"; fi
    fi
    ;;
esac
