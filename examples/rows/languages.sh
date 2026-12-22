#!/bin/sh
# languages.sh: the languages you type in, for 08-languages.toml.
#
#   languages.sh        their names: name1=English (US), name2=French, ... and current=French
#   languages.sh go 2   switches to the second one, or if there's none, opens the settings
#   languages.sh go next   switches to the next one, and after the last to the first
#   languages.sh is 2   succeeds while the second one is on
#
# This is for Omarchy, and Hyprland in general. It reads the list from Hyprland (its keyboard
# layouts), and then from Fcitx 5 if you use it (such as Japanese), so there's nothing to fill in
# here. It switches as Omarchy's own Super+I does. It needs jq.

# What "Add a language" opens: Omarchy's choice of keyboard layouts. With Hyprland alone, put your
# own way here; the setting is kb_layout, such as "us,fr,gr".
settings() { omarchy-setup-keyboard; }

names=/usr/share/X11/xkb/rules/evdev.lst

# The keyboard to go by, as Omarchy picks it: not a button or a program that acts as a keyboard.
# Prints its layouts, variants and the current one's number, from 0.
keyboard() {
  hyprctl -j devices | jq -r '
    [.keyboards[] | select(.name | test("^(hl-virtual-keyboard|power-button|sleep-button|lid-switch|video-bus)") | not)]
    | max_by([(.layout | split(",") | length), .active_layout_index])
    | .layout, .variant, .active_layout_index'
}

# Fcitx's list, without its keyboard layouts: those are Hyprland's here.
others() {
  busctl --user --json=short call org.fcitx.Fcitx5 /controller org.fcitx.Fcitx.Controller1 \
    FullInputMethodGroupInfo s "" 2>/dev/null |
    jq -r '.data[4][] | select(.[0] | startswith("keyboard-") | not) | "\(.[0])\t\(.[1])"'
}

{ read -r layouts; read -r variants; read -r current; } <<END
$(keyboard)
END
count=$(($(printf %s "$layouts" | tr -cd , | wc -c) + 1))

# The current one's place in the whole list, from 1.
place() {
  method=$(fcitx5-remote -n 2>/dev/null)
  case $method in
  "" | keyboard-*) echo $((current + 1)) ;;
  *) others | cut -f1 | grep -nxF -- "$method" | cut -d: -f1 | awk -v count="$count" '{ print count + $1 }' ;;
  esac
}

if [ "${1:-}" = go ] && [ "${2:-}" = next ]; then
  now=$(place)
  set -- go $((${now:-0} % (count + $(others | wc -l)) + 1))
fi

case ${1:-} in
go)
  if [ "$2" -le "$count" ]; then
    # Fcitx's first entry is plain typing, in Hyprland's layout.
    command -v fcitx5-remote >/dev/null && fcitx5-remote -c
    hyprctl -j devices | jq -r --arg layouts "$layouts" '.keyboards[] | select(.layout == $layouts) | .name' |
      while read -r name; do
        hyprctl switchxkblayout -- "$name" $(($2 - 1)) >/dev/null
      done
  else
    method=$(others | sed -n "$(($2 - count))p" | cut -f1)
    if [ -n "$method" ]; then fcitx5-remote -s "$method"; else settings; fi
  fi
  ;;
is) [ "$(place)" = "$2" ] ;;
*)
  {
    # A layout's name, or its variant's: "French (Canada)" for ca, "Russian (phonetic)" for ru
    # with phonetic.
    awk -v layouts="$layouts" -v variants="$variants" '
      /^!/ { part = $2; next }
      part == "layout" { code = $1; sub(/^ *[^ ]+ +/, ""); name[code] = $0 }
      part == "variant" { code = $2 $1; sub(/^ *[^ ]+ +[^ ]+ +/, ""); name[code] = $0 }
      END {
        count = split(layouts, layout, ","); split(variants, variant, ",")
        for (i = 1; i <= count; i++) {
          code = variant[i] == "" ? layout[i] : layout[i] ":" variant[i]
          print (code in name) ? name[code] : code
        }
      }' "$names"
    others | cut -f2
  } | awk -v place="$(place)" '
    { print "name" NR "=" $0 }
    NR == place { print "current=" $0 }
    END { for (i = NR + 1; i < 10; i++) print "name" i "=Add a language" }'
  ;;
esac
