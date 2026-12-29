#!/usr/bin/env python3
"""Puts CHANGELOG.md on the project pages: each `<!-- changes VERSION -->` … `<!-- /changes -->` in
docs/*.html gets that version's changes to unfold, and `<!-- changes older -->` those of every version
without a place of its own: the ones after the newest SHOWN versions together in one more to unfold. Changes not released yet count as the version in Cargo.toml.

Run from the project root after editing CHANGELOG.md: python3 tools/changelog_to_page.py
With --check it writes nothing, and exits 1 if the page is out of date.
"""
import html
import pathlib
import re
import sys
import tomllib

PAGES = sorted(pathlib.Path("docs").glob("*.html"))
FILES = "https://github.com/acmccubbin/fnstrip/blob/main/"
SHOWN = 3
PLACE = re.compile(r"(<!-- changes (\S+) -->\n).*?([ ]*<!-- /changes -->)", re.S)


def inline(text):
    """`code`, **bold** and [links](to), the rest as plain text."""
    out = []
    for code, bold, label, target, plain in re.findall(
            r"`([^`]+)`|\*\*(.+?)\*\*|\[([^\]]+)\]\(([^)]+)\)|(.[^`*\[]*)", text, re.S):
        if code:
            out.append(f"<code>{html.escape(code)}</code>")
        elif bold:
            out.append(f"<b>{inline(bold)}</b>")
        elif target:
            address = target if re.match(r"https?:", target) else FILES + target
            out.append(f'<a href="{html.escape(address)}">{inline(label)}</a>')
        else:
            out.append(html.escape(plain, quote=False))
    return "".join(out)


def blocks(lines):
    """Headings, paragraphs and lists (by their indent), with wrapped lines joined."""
    found = []
    for line in lines:
        item = re.match(r"( *)- (.*)", line)
        heading = re.match(r"### (.*)", line)
        if heading:
            found.append(["heading", 0, heading[1]])
        elif item:
            found.append(["item", len(item[1]) // 2 + 1, item[2]])
        elif not line.strip():
            found.append(["gap", 0, ""])
        elif found and found[-1][0] in ("item", "text"):
            found[-1][2] += " " + line.strip()
        else:
            found.append(["text", 0, line.strip()])
    return [block for block in found if block[0] != "gap"]


def to_html(lines):
    out, depth = [], 0
    for kind, level, text in blocks(lines):
        while depth > level:
            out.append("</li></ul>")
            depth -= 1
        if kind == "item":
            if depth == level:
                out.append("</li>")
            while depth < level:
                out.append("<ul>")
                depth += 1
            out.append(f"<li>{inline(text)}")
        else:
            out.append(f"<h4>{inline(text)}</h4>" if kind == "heading" else f"<p>{inline(text)}</p>")
    out.append("</li></ul>" * depth)
    return "".join(out)


def versions():
    """Each version's date and lines, newest first."""
    coming = tomllib.loads(pathlib.Path("Cargo.toml").read_text())["package"]["version"].removesuffix("-dev")
    found = {}
    lines = None
    for line in pathlib.Path("CHANGELOG.md").read_text().splitlines():
        heading = re.match(r"## \[(.+?)\](?: - (.*))?", line)
        if heading:
            name = coming if heading[1] == "Unreleased" else heading[1]
            lines = []
            if name in found:
                sys.exit(f"CHANGELOG.md has {name} twice (is there an [Unreleased] after a release?)")
            found[name] = (heading[2], lines)
        elif re.match(r"\[.+?\]: ", line):
            lines = None
        elif lines is not None:
            lines.append(line)
    return {name: entry for name, entry in found.items() if any(entry[1])}


def update(path, changes, check):
    page = path.read_text()
    placed = {name for _, name, _ in PLACE.findall(page)} - {"older"}
    if missing := placed - set(changes):
        sys.exit(f"{path} has a place for {', '.join(sorted(missing))}, which CHANGELOG.md doesn't")

    def unfold(name, title):
        date, lines = changes[name]
        when = f' <span class="muted">{date}</span>' if date else ""
        return f"      <details><summary>{title}{when}</summary><div>{to_html(lines)}</div></details>\n"

    def fill(place):
        start, name, end = place.groups()
        if name != "older":
            return start + unfold(name, f"Everything in {name}") + end
        rest = [old for old in changes if old not in placed]
        shown = max(SHOWN - len(placed), 0)
        out = "".join(unfold(old, old) for old in rest[:shown])
        if older := rest[shown:]:
            inside = "".join(unfold(old, old) for old in older)
            out += (f'      <details class="older"><summary>Older versions <span class="muted">{older[0]} to {older[-1]}'
                    f"</span></summary><div>\n{inside}      </div></details>\n")
        return start + out + end

    filled = PLACE.sub(fill, page)
    if check:
        if filled != page:
            sys.exit(f"{path} is behind CHANGELOG.md: run python3 tools/changelog_to_page.py")
    else:
        path.write_text(filled)
    return len(PLACE.findall(page))


def main():
    changes = versions()
    places = sum(update(path, changes, "--check" in sys.argv[1:]) for path in PAGES)
    if not places:
        sys.exit("no page has a place for the changes (<!-- changes older -->)")
    print(f"{len(changes)} versions, {places} places on {len(PAGES)} pages")


main()
