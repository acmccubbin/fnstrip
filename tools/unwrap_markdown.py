#!/usr/bin/env python3
"""Joins the wrapped lines of Markdown, from stdin to stdout.

GitHub shows each line break in a release's notes as one, so text wrapped by hand, as in
CHANGELOG.md, gets ragged there. Code blocks, headings, tables and quotes stay as they are.
"""

import re
import sys

ITEM = re.compile(r"\s*([-*+]|\d+[.)])\s")
ALONE = re.compile(r"\s*(#{1,6}\s|\||>|<|(-{3,}|\*{3,}|_{3,})\s*$|\[[^\]]+\]:\s)")
FENCE = re.compile(r"\s*(```|~~~)")


def unwrap(text):
    lines = []
    joins = False  # whether the next line may continue the last one
    code = False
    for line in text.splitlines():
        if FENCE.match(line):
            code = not code
            joins = False
            lines.append(line)
        elif code or not line.strip() or ALONE.match(line):
            joins = False
            lines.append(line)
        elif joins and not ITEM.match(line):
            lines[-1] += " " + line.strip()
        else:
            # Four spaces after a blank line are code.
            joins = not (line.startswith("    ") and not (lines and lines[-1].strip()))
            lines.append(line)
        # Two spaces or a backslash at the end: a break that's meant.
        if joins and (line.endswith("  ") or line.endswith("\\")):
            joins = False
    return "\n".join(lines).strip("\n") + "\n"


if __name__ == "__main__":
    sys.stdout.write(unwrap(sys.stdin.read()))
