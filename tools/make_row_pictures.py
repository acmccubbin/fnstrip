#!/usr/bin/env python3
"""Draws docs/media/rows/*.png, the project page's pictures of examples/rows, with fnstrip's own
drawing code (`fnstrip --preview`), and docs/site/rows.js, which says where their buttons are. The buttons show the made-up values below: none of the
examples' commands run, so nothing about this computer gets into a picture.

Run from the project root: python3 tools/make_row_pictures.py [path/to/fnstrip]
(needs Pillow, and the font Noto Color Emoji). Run it again when an example's buttons change.
"""
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time
import tomllib

from PIL import Image

ROWS = pathlib.Path("examples/rows")
OUT = pathlib.Path("docs/media/rows")
SCRIPT = pathlib.Path("docs/site/rows.js")
WIDTH, HEIGHT, PITCH = 2170, 60, 68
NOW = time.time()


def left(hours):
    return int(NOW + hours * 3600 + 30)


def weather():
    days = [("Today", "🌤️", 0, 9, 4), ("Tue", "🌧️", 80, 8, 5), ("Wed", "🌧️", 65, 7, 3), ("Thu", "☁️", 20, 7, 2),
            ("Fri", "☀️", 0, 6, 0), ("Sat", "❄️", 40, 2, -2), ("Sun", "🌤️", 10, 5, 0)]
    values = {"icon": "🌤️", "temperature": "8°", "feels": "6°", "place": "Vancouver", "wind": "14 km/h",
              "gusts": "26", "sunrise": "08:05", "sunset": "16:17"}
    for n, (name, icon, rain, high, low) in enumerate(days, 1):
        values[f"day{n}"] = {"name": name, "icon": icon, "rain": f"{rain}%", "high": f"{high}°", "low": f"{low}°"}
    icons = ["🌤️", "🌤️", "☁️", "🌧️", "🌧️", "🌧️", "☁️", "🌙"]
    for n, icon in enumerate(icons):
        values[f"hour{2 * n + 1}"] = {"icon": icon, "time": f"{(10 + 2 * n) % 24:02}:00", "temperature": f"{8 - n // 2}°",
                                      "rain": f"{[0, 5, 20, 60, 80, 55, 25, 5][n]}%"}
    return values


def agent(five_hours, week):
    return {"limits": [{"percent": five_hours, "resetsAt": left(2.2)}, {"percent": week, "resetsAt": left(75)}],
            "todayPrompts": 14, "todaySessions": 3, "totalPrompts": 412, "totalSessions": 57}


CLOCKS = {"New_York": ("🌙", "05:30"), "London": ("☀️", "10:30"), "Berlin": ("☀️", "11:30"), "Dubai": ("☀️", "14:30"),
          "Kolkata": ("☀️", "16:00"), "Tokyo": ("🌙", "19:30"), "Sydney": ("🌙", "21:30")}

# The first of these whose words are in a button's source gives its values.
SAMPLES = [
    ("timer.sh meeting", {"icon": "⏸", "used": 40, "left": "18:00", "view": "Today"}),
    ("timer.sh focus done", {"view": "Today", "done": 3, "time": "1h 15m"}),
    ("timer.sh focus", {"icon": "⏸", "used": 64, "left": "9:00"}),
    ("timer.sh break", {"icon": "▶", "used": 0, "left": "5:00"}),
    ("timer.sh long-break", {"icon": "▶", "used": 0, "left": "15:00"}),
    ("timer.sh tea", {"icon": "⏸", "used": 55, "left": "1:48"}),
    ("timer.sh laundry", {"icon": "⏸", "used": 30, "left": "31:30"}),
    ("timer.sh", {"icon": "▶", "used": 0, "left": "15:00"}),
    ("music.sh", {"icon": "⏸", "part": 38, "left": "2:41", "player": "Spotify", "title": "So What", "artist": "Miles Davis"}),
    ("radio.sh", {"icon": "⏸", "title": "Groove Salad", "artist": "SomaFM"}),
    ("weather.sh", weather()),
    ("shot.sh", {"to": "Folder"}),
    ("languages.sh", {"name1": "English", "name2": "Français", "name3": "Ελληνικά"}),
    ("light.living_room", {"state": "On", "brightness": 70}),
    ("switch.coffee", {"state": "Off"}),
    ("climate.", {"now": 20.5, "set": 21}),
    ("sensor.", {"state": 7.4, "unit": "°C"}),
    ("lock.front", {"state": "Locked"}),
    ("claude-history.sh", {"today": {"tokens": "3.2M", "replies": 148}, "week": {"tokens": "21M", "replies": 960},
                           "models": [{"name": "Opus 5.6", "share": 62, "tokens": "13M"},
                                      {"name": "Sonnet 5.6", "share": 27, "tokens": "5.7M"},
                                      {"name": "Haiku 5.5", "share": 8, "tokens": "1.7M"},
                                      {"name": "Fable 5.2", "share": 3, "tokens": "600K"}]}),
    ("claude-status.json", {"rate_limits": {"five_hour": {"used_percentage": 42, "resets_at": left(2.2)},
                                            "seven_day": {"used_percentage": 18, "resets_at": left(75)}},
                            "context_window": {"used_percentage": 35}, "model": {"display_name": "Opus 5.6"}}),
    ("claude.json", agent(0.42, 0.18)),
    ("codex.json", agent(0.15, 0.31)),
    ("agy.json", agent(0.08, 0.2)),
    *((f"/{city}", {"icon": icon, "time": clock, "day": "Mon"}) for city, (icon, clock) in CLOCKS.items()),
    ("clock.sh", {"time": "02:30", "hours": "now"}),
]


def values_for(source):
    for words, values in SAMPLES:
        if words in source:
            return values
    sys.exit(f"make_row_pictures: no sample values for: {source}")


def sample(source, folder):
    values = values_for(source)
    file = folder / f"{SAMPLES.index(next(s for s in SAMPLES if s[1] is values))}.json"
    file.write_text(json.dumps(values))
    return f"source = \"{file}\"\n"


def label(button, values):
    """What a button is called in the page's line of text: its text, with the made-up values."""
    def value(match):
        found = values
        for part in match[1].split("|")[0].split("."):
            found = found[int(part)] if isinstance(found, list) else found.get(part, "")
        return str(found)
    if button["icon"] != "custom":
        return {"mic": "Mic", "camera": "Camera"}[button["icon"]]
    for key in ("label", "text1", "image"):
        text = re.sub(r"[▶⏸›]", "", re.sub(r"\{([^}]+)\}", value, button.get(key, "")))
        text = " ".join(text.replace("-\n", "").split())
        if text:
            return text
    return "Play or pause"


def buttons(file):
    """The row's buttons for the page's bar: where each is, its name, and what a tap does."""
    subrow = file.parent != ROWS
    return places_of(tomllib.loads(file.read_text())["extras"], subrow)


def menu_buttons():
    """The menu's, which fnstrip makes: one for each row."""
    return places_of([{"icon": "custom", "side": "left", "label": tomllib.loads(file.read_text())["title"],
                       "opens": plain(file)} for file in sorted(ROWS.glob("*.toml"))], False)


def places_of(extras, subrow):
    lefts = [extra.get("side", "right" if extra["icon"] == "custom" else "left") == "left" for extra in extras]
    left, right = 278 if subrow else 194, WIDTH - lefts.count(False) * 190 + 8
    places = []
    for extra, on_left in zip(extras, lefts):
        source = extra.get("source_command", extra.get("source", ""))
        place = {"x": left if on_left else right, "name": label(extra, values_for(source) if source else {})}
        place |= {key: extra[key] for key in ("opens", "command") if key in extra}
        places.append(place)
        if on_left:
            left += 190
        else:
            right += 190
    return places


def plain(file):
    return "/".join(re.sub(r"^\d+-", "", part) for part in file.relative_to(ROWS).with_suffix("").parts)


def draw(fnstrip, theme, files, wanted, temporary):
    """The pictures of `wanted`, the last ones on a bar with only `files`, by name."""
    folder = pathlib.Path(temporary)
    for file in files:
        text = ""
        for line in file.read_text().splitlines(keepends=True):
            if re.match(r"(source|source_command)\s*=", line):
                text += sample(line, folder)
            elif not re.match(r"(status|at_login|every|stale)\s*=", line):
                text += line
        copy = folder / "fnstrip/rows" / file.relative_to(ROWS)
        copy.parent.mkdir(parents=True, exist_ok=True)
        copy.write_text(text)
    (folder / "fnstrip/config.toml").write_text(f'theme = "{theme}"\n[[extras]]\nicon = "cpu"\n')
    picture = folder / "all.png"
    result = subprocess.run([fnstrip, "--preview", "-o", picture], capture_output=True, text=True,
                            env={**os.environ, "XDG_CONFIG_HOME": temporary})
    # It says that buttons for the folders left out open nothing, which is right here.
    problems = [line for line in result.stderr.splitlines() if "no such row" not in line]
    if result.returncode or problems:
        sys.exit("\n".join(["make_row_pictures: the preview says:", *problems]))
    drawn = Image.open(picture).convert("RGB")
    # The preview has the three rows everyone has first, and the menu.
    assert drawn.height == PITCH * (4 + len(files)) - (PITCH - HEIGHT), (drawn.height, files)
    first = 4 + len(files) - len(wanted)
    crop = lambda place: drawn.crop((0, place * PITCH, WIDTH, place * PITCH + HEIGHT))
    menu = {"menu": crop(3)} if wanted is files else {}
    return menu | {plain(file): crop(place) for place, file in enumerate(wanted, first)}


def save(picture, name):
    picture.quantize(256, dither=Image.Dither.NONE).save(OUT / f"{name}.png", optimize=True)


def main():
    fnstrip = sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser("~/.local/bin/fnstrip")
    OUT.mkdir(parents=True, exist_ok=True)
    rows = sorted(ROWS.glob("*.toml"))
    # One folder at a time: with several, the preview puts them in the order of the rows they go with.
    folders = sorted({file.parent for file in ROWS.glob("*/*.toml")})
    for theme in ("default", "pastel", "mono", "rainbow"):
        pictures = {}
        for wanted in [rows, *(sorted(folder.glob("*.toml")) for folder in folders)]:
            with tempfile.TemporaryDirectory() as temporary:
                pictures |= draw(fnstrip, theme, rows if wanted is rows else rows + wanted, wanted, temporary)
        # For the page's bar: all of them, one under the other.
        sheet = Image.new("RGB", (WIDTH, HEIGHT * len(pictures)))
        for place, (name, picture) in enumerate(pictures.items()):
            sheet.paste(picture, (0, HEIGHT * place))
            if theme == "default":
                save(picture, name.replace("/", "-"))
        save(sheet, f"bar-{theme}")
    files = {plain(file): file for file in ROWS.rglob("*.toml")}
    data = {name: {"title": "Menu" if name == "menu" else tomllib.loads(files[name].read_text())["title"],
                   "y": HEIGHT * place, "buttons": menu_buttons() if name == "menu" else buttons(files[name])}
            for place, name in enumerate(pictures)}
    for name, row in data.items():
        for button in row["buttons"]:
            assert button.get("opens", name) in data, (name, button)
    SCRIPT.write_text("// Generated by tools/make_row_pictures.py from examples/rows; do not edit.\n"
                      f"window.FNSTRIP_ROWS = {json.dumps(data, ensure_ascii=False, separators=(',', ':'))};\n")
    print(f"{len(pictures)} rows in 4 themes")


main()
