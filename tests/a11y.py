#!/usr/bin/env python3
"""Snaps as a screen reader sees it: prints the named parts of its AT-SPI tree.

Start Snaps first. Needs python-gobject and at-spi2-core."""
import sys, time, gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

def find_app():
    d = Atspi.get_desktop(0)
    for i in range(d.get_child_count()):
        a = d.get_child_at_index(i)
        if a and a.get_name() in ("snaps", "Snaps"):
            return a

def walk(o, depth, out):
    if o is None or depth > 40: return
    role, name = o.get_role_name(), o.get_name()
    if name or role in ("image", "frame"):
        desc = o.get_description()
        out.append(f"{'  '*min(depth,6)}{role}: {name!r}" + (f" ({desc})" if desc else ""))
    for i in range(o.get_child_count()):
        walk(o.get_child_at_index(i), depth + 1, out)

for _ in range(20):
    app = find_app()
    if app: break
    time.sleep(0.5)
if not app:
    print("FAIL: snaps not on the accessibility bus"); sys.exit(1)
if "--selected" in sys.argv:
    # How many grid cells are selected.
    n = [0]
    def count(o, depth=0):
        if o is None or depth > 40: return
        if o.get_role_name() == "table cell" and o.get_state_set().contains(Atspi.StateType.SELECTED):
            n[0] += 1
        for i in range(o.get_child_count()):
            count(o.get_child_at_index(i), depth + 1)
    count(app)
    print(f"selected: {n[0]}")
    sys.exit(0)
if "--focus" in sys.argv:
    # Only what has the keyboard focus.
    def find(o, depth=0):
        if o is None or depth > 40: return
        if o.get_state_set().contains(Atspi.StateType.FOCUSED):
            print(f"focus: {o.get_role_name()}: {o.get_name()!r}")
        for i in range(o.get_child_count()):
            find(o.get_child_at_index(i), depth + 1)
    find(app)
    sys.exit(0)
out = []; walk(app, 0, out); print("\n".join(out))
