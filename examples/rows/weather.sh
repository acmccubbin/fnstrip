#!/bin/sh
# weather.sh: the weather for 05-weather.toml and the weather folder.
#
#   weather.sh              prints it, as name=value lines
#   weather.sh place        asks for your town, in a window (what the last button does)
#   weather.sh place Oslo   sets it; also "Paris, Texas", or a postal code with "75001, France"
#   weather.sh place auto   forgets it
#   weather.sh open         opens the whole forecast
#
# It comes from Open-Meteo (open-meteo.com), free for personal use and without an account. That
# gets your town, and your internet address. It needs curl and jq.

# Your town. Leave it empty to choose it with the button, or as above.
town=''

# Until you choose one:
default='{"name": "Vancouver", "latitude": 49.25, "longitude": -123.12, "country": "CA"}'

# metric (°C, km/h, 15:00), imperial (°F, mph, 3 PM), or auto: imperial in the United States.
units=auto

# The two that depend on your desktop. These are for Omarchy: its own question, choice and weather
# panel. For another, put a # before those lines and take the # off the others (not tried).

# Asks for a line of text, and prints it.
ask() {
  omarchy-menu-input "Your town"
  # zenity --entry --title=Weather --text="Your town"            # GNOME, Cinnamon, MATE, Xfce
  # kdialog --title Weather --inputbox "Your town"               # KDE Plasma
}

# Prints which one of the lines it's given you choose.
choose() {
  omarchy-menu-select "Which one?" "$@"
  # zenity --list --title=Weather --column="Which one?" "$@"
  # kdialog --title Weather --combobox "Which one?" "$@"
}

# The whole forecast, for a place given as LATITUDE,LONGITUDE.
forecast() {
  omarchy-shell shell toggle omarchy.weather
  # xdg-open "https://wttr.in/$1"
}

# ---------------------------------------------------------------------------------------------

cache=${XDG_RUNTIME_DIR:-/tmp}/fnstrip-weather
# Where the chosen place is kept. On Omarchy that's its own setting, so its bar agrees.
state=${XDG_STATE_HOME:-$HOME/.local/state}
if command -v omarchy-weather-location >/dev/null; then
  chosen=$HOME/.local/state/omarchy/settings/weather.json
else
  chosen=$state/fnstrip/weather.json
fi

# find TOWN: the places with that name, the largest first, a line of JSON for each. What's after a
# comma has to be in its region or country.
find_town() {
  curl -sfG -m 10 https://geocoding-api.open-meteo.com/v1/search \
    --data-urlencode "name=${1%%,*}" -d count=20 -d language=en |
    jq -c --arg town "$1" '
      ($town | split(",")[1:] | map(ascii_downcase | gsub("^ +| +$"; "")) | map(select(. != ""))) as $hints
      | .results[]?
      | select([.admin1, .admin2, .country, .country_code] | map(. // "" | ascii_downcase) as $in
          | $hints | all(. as $hint | $in | any(startswith($hint))))
      | {name, latitude, longitude, country: .country_code,
         where: ([.name, .admin1, .country] | map(select(. != null)) | join(", "))}'
}

# The place to use, as JSON: the town above, the chosen one, or on Omarchy a guess from your
# internet address, as its own weather does. Without any, the default.
place() {
  if [ -n "$town" ]; then
    find_town "$town" | head -n 1
  elif [ -s "$chosen" ]; then
    if jq -e '.latitude and .longitude' "$chosen" >/dev/null 2>&1; then
      cat "$chosen"
    else
      find_town "$(jq -r '.name // empty' "$chosen")" | head -n 1
    fi
  else
    { command -v omarchy-weather-location >/dev/null && curl -sf -m 5 https://geo.omarchy.org/; } ||
      echo "$default"
  fi
}

save() {
  if command -v omarchy-weather-location >/dev/null; then
    omarchy-weather-location --set "$(echo "$1" | jq -r .name)" \
      "$(echo "$1" | jq -r '"\(.latitude),\(.longitude)"')" --country "$(echo "$1" | jq -r .country)"
  else
    mkdir -p "${chosen%/*}" && echo "$1" >"$chosen"
  fi
}

fetch() {
  here=$(place)
  [ -n "$here" ] || return 1 # no internet, or no such town
  if [ "$units" = auto ]; then
    units=$(echo "$here" | jq -r 'if (.country // "") == "US" then "imperial" else "metric" end')
  fi
  [ "$units" = imperial ] && other='&temperature_unit=fahrenheit&wind_speed_unit=mph' || other=
  # Two decimals is about a kilometre, and plenty.
  query=$(echo "$here" | jq -r '[.latitude, .longitude] | map(tonumber * 100 | round / 100)
    | "latitude=\(.[0])&longitude=\(.[1])"')
  curl -sf -m 20 "https://api.open-meteo.com/v1/forecast?$query&current=temperature_2m,apparent_temperature,wind_speed_10m,wind_gusts_10m,weather_code,is_day&hourly=temperature_2m,precipitation_probability,weather_code,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,sunrise,sunset&forecast_days=7&forecast_hours=24&timezone=auto$other" |
    jq -r --argjson here "$here" --arg units "$units" '
      # The World Meteorological Organization'"'"'s codes, as Open-Meteo gives them.
      def icon($day):
        if . <= 1 then (if $day == 1 then "☀️" else "🌙" end)
        elif . == 2 then (if $day == 1 then "⛅" else "☁️" end)
        elif . == 3 then "☁️"
        elif . <= 48 then "🌫️"
        elif . <= 55 then "🌦️"
        elif . == 56 or . == 57 or . == 66 or . == 67 then "🌨️"
        elif . <= 65 or (. >= 80 and . <= 82) then "🌧️"
        elif . <= 86 then "❄️"
        else "⛈️" end;
      def time: strptime("%Y-%m-%dT%H:%M") | mktime
        | strftime(if $units == "imperial" then "%-I:%M %p" else "%H:%M" end);
      # A chance of rain or snow worth mentioning.
      def rain: if . != null and . >= 20 then "\(.)%" else "" end;
      def degrees: if . == null then "--" else "\(round | if . == 0 then 0 else . end)°" end;
      if $units == "imperial" then "mph" else "km/h" end as $speed
      | "place=\($here.name)", "at=\($here.latitude),\($here.longitude)",
        (.current | "icon=\(.is_day as $day | .weather_code | icon($day))",
          "temperature=\(.temperature_2m | degrees)", "feels=\(.apparent_temperature | degrees)",
          "wind=\(.wind_speed_10m | round) \($speed)", "gusts=\(.wind_gusts_10m | round) \($speed)"),
        "sunrise=\(.daily.sunrise[0] | time)", "sunset=\(.daily.sunset[0] | time)",
        (.daily as $d | range($d.time | length) | . as $i | "day\($i + 1)" as $n
          | "\($n).name=\(if $i == 0 then "Today" else $d.time[$i] | strptime("%Y-%m-%d") | mktime | strftime("%a") end)",
            "\($n).icon=\($d.weather_code[$i] | icon(1))",
            "\($n).high=\($d.temperature_2m_max[$i] | degrees)", "\($n).low=\($d.temperature_2m_min[$i] | degrees)",
            "\($n).rain=\($d.precipitation_probability_max[$i] | rain)"),
        (.hourly as $h | range(1; $h.time | length) | . as $i | "hour\($i)" as $n
          | "\($n).time=\($h.time[$i] | time | sub(":00 "; " "))",
            "\($n).icon=\($h.is_day[$i] as $day | $h.weather_code[$i] | icon($day))",
            "\($n).temperature=\($h.temperature_2m[$i] | degrees)",
            "\($n).rain=\($h.precipitation_probability[$i] | rain)")' >"$cache.new" &&
    [ -s "$cache.new" ] && mv "$cache.new" "$cache"
}

case ${1:-} in
fetch) fetch ;;
open) forecast "$(sed -n 's/^at=//p' "$cache" 2>/dev/null)" ;;
place)
  if [ "${2:-}" = auto ]; then
    if command -v omarchy-weather-location >/dev/null; then omarchy-weather-location --clear; else rm -f "$chosen"; fi
    fetch
    exit
  fi
  if [ -n "${2:-}" ]; then
    name=$2 found=$(find_town "$2" | head -n 1)
  else
    name=$(ask) && [ -n "$name" ] || exit 0
    found=$(find_town "$name" | head -n 8)
    if [ "$(echo "$found" | wc -l)" -gt 1 ]; then
      # Several with that name: a button for each, by region and country.
      set --
      while read -r line; do set -- "$@" "$(echo "$line" | jq -r .where)"; done <<END
$found
END
      which=$(choose "$@") && [ -n "$which" ] || exit 0
      found=$(echo "$found" | jq -c --arg which "$which" 'select(.where == $which)' | head -n 1)
    fi
  fi
  if [ -z "$found" ]; then
    notify-send "Weather" "No town called $name was found, or there's no internet."
    exit 1
  fi
  save "$found" && fetch && echo "The weather is now for $(echo "$found" | jq -r '.where // .name')"
  ;;
*)
  # Asked for at most once in 15 minutes, in the background; the last answer is printed at once.
  # A change of this file, or of the place, asks again.
  if [ -z "$(find "$cache" -mmin -15 -newer "$0" 2>/dev/null)" ] || [ "$chosen" -nt "$cache" ]; then
    setsid flock -n "$cache.lock" sh "$0" fetch >/dev/null 2>&1 </dev/null &
  fi
  # The first time, there is no answer yet.
  cat "$cache" 2>/dev/null || { echo "place=One moment"; exit; }
  # Older than three hours (no internet?): it shows in grey.
  [ -n "$(find "$cache" -mmin -180 2>/dev/null)" ]
  ;;
esac
