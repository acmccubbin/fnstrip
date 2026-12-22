#!/usr/bin/env python3
"""When contrib/t1-webcam/t1-webcam-feed starts and stops the camera, without one.

Run from the project root: python3 tests/webcam_feed.py
"""
import importlib.machinery, importlib.util, sys

sys.dont_write_bytecode = True
loader = importlib.machinery.SourceFileLoader("feed", "contrib/t1-webcam/t1-webcam-feed")
feed = importlib.util.module_from_spec(importlib.util.spec_from_loader("feed", loader))
loader.exec_module(feed)


def play(watched, blocked=lambda t: False, until=20.0):
    """The actions, with their times, for an app that watches when `watched(t)`."""
    follow, actions = feed.Follow(), []
    for tenth in range(int(until * 10)):
        now = tenth / 10
        action = follow.step(now, watched(now), blocked(now))
        if action:
            actions.append((action, now))
    return actions


def check(name, actions, wanted):
    assert [action for action, _ in actions] == wanted, (name, actions)
    print("ok:", name, actions)


check("nobody", play(lambda t: False), [])
check("a call", play(lambda t: 2 <= t < 10), ["start", "stop"])
check("an app that only looks it over", play(lambda t: 2 <= t < 2.2), [])
# Chrome lets go and takes it again within a moment, over and over.
check("flapping", play(lambda t: 2 <= t < 10 and t % 1 > 0.3), ["start", "stop"])
check("off and on in the call", play(lambda t: 2 <= t < 6 or 9 <= t < 12), ["start", "stop"] * 2)
# Blocked in the call: it isn't started again until the block goes.
check("blocked", play(lambda t: 2 <= t < 15, lambda t: 5 <= t < 10), ["start", "start", "stop"])
check("blocked before", play(lambda t: 2 <= t < 15, lambda t: True), ["stop"])
# A camera that fails isn't started over and over, and the card says so.
follow = feed.Follow()
for tenth in range(100):
    follow.step(tenth / 10, True, False)
assert not follow.starting(10.0, False) and follow.starting(3.0, False)
assert not follow.starting(3.0, True)
print("ok: cards")
