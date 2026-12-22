#!/bin/sh
# What you've used Claude Code for lately, for agents/01-claude.toml: today, the last 7 days, and up to
# ten models, most used first. As JSON:
#
#   {"today": {"tokens": "1.2M", "replies": 340}, "week": {...},
#    "models": [{"name": "Opus 5.6", "share": 71, "tokens": "3.7M", "replies": 4252}, ...]}
#
# It counts the tokens Claude wrote (output), from the transcripts Claude Code keeps on this
# computer: 30 days of them, unless you changed that. It reads them only here, sends nothing,
# and keeps only these totals. Reading them can take seconds, so it prints the last totals at
# once, and counts again in the background when they're over 5 minutes old. Needs jq.

cache=${XDG_RUNTIME_DIR:-/tmp}/fnstrip-claude-history.json
transcripts=${CLAUDE_CONFIG_DIR:-$HOME/.claude}/projects

count() {
  today=$(date -d 'today 00:00' +%s)
  week=$(($(date +%s) - 7 * 86400))
  find "$transcripts" -name '*.jsonl' -exec grep -h '"type":"assistant"' {} + |
    jq -Rr 'fromjson? | select(.message.usage and .message.id) |
      [.message.id, .message.model, .message.usage.output_tokens // 0,
       (.timestamp | sub("\\..*Z$"; "Z") | fromdateiso8601)] | @tsv' |
    awk -F '\t' -v today="$today" -v week="$week" '
      function short(n) {
        if (n >= 1e6) return sprintf("%.1fM", n / 1e6)
        if (n >= 1e3) return sprintf("%.0fk", n / 1e3)
        return n + 0
      }
      # "claude-opus-5-6-20261101" as "Opus 5.6".
      function pretty(id,    words, count, i, name, word, last) {
        sub(/^claude-/, "", id); sub(/-20[0-9][0-9][0-9][0-9][0-9][0-9]$/, "", id)
        gsub(/[^A-Za-z0-9.-]/, "", id)
        count = split(id, words, "-")
        for (i = 1; i <= count; i++) {
          word = words[i]
          if (i > 1) name = name ((word ~ /^[0-9]/ && last ~ /^[0-9]/) ? "." : " ")
          name = name toupper(substr(word, 1, 1)) substr(word, 2)
          last = word
        }
        return name
      }
      function total(name, tokens, replies) {
        return sprintf("\"%s\":{\"tokens\":\"%s\",\"replies\":%d}", name, short(tokens), replies)
      }
      # A reply is logged in several parts, each with the count so far: keep the highest.
      $2 !~ /^</ { if (!($1 in out) || $3 > out[$1]) out[$1] = $3; model[$1] = $2; at[$1] = $4 }
      END {
        for (id in out) {
          n = out[id]; all += n; by[model[id]] += n; replies[model[id]]++
          if (at[id] >= today) { day += n; dayreplies++ }
          if (at[id] >= week) { days += n; daysreplies++ }
        }
        printf "{%s,%s,\"models\":[", total("today", day, dayreplies), total("week", days, daysreplies)
        for (rank = 0; rank < 10; rank++) {
          best = ""
          for (m in by) if (best == "" || by[m] > by[best]) best = m
          if (best == "") break
          printf "%s{\"name\":\"%s\",\"share\":%.0f,\"tokens\":\"%s\",\"replies\":%d}", (rank ? "," : ""),
            pretty(best), (all ? by[best] * 100 / all : 0), short(by[best]), replies[best]
          delete by[best]
        }
        print "]}"
      }' >"$cache.new" && mv "$cache.new" "$cache"
}

if [ "$1" = count ]; then
  count
  exit
fi
command -v jq >/dev/null || { echo "claude-history.sh needs jq" >&2; exit 1; }
if [ -z "$(find "$cache" -mmin -5 2>/dev/null)" ]; then
  # One at a time, out of fnstrip's way.
  setsid flock -n "$cache.lock" sh "$0" count >/dev/null 2>&1 </dev/null &
fi
if [ -e "$cache" ]; then cat "$cache"; else echo '{}'; fi
