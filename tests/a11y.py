#!/usr/bin/env python3
"""Apertiph as a screen reader sees it: prints the named parts of its AT-SPI tree.

Start Apertiph first. Needs python-gobject and at-spi2-core."""
import sys, time, gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

def find_app():
    d = Atspi.get_desktop(0)
    for i in range(d.get_child_count()):
        a = d.get_child_at_index(i)
        if a and a.get_name() in ("apertiph", "Apertiph"):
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
    print("FAIL: apertiph not on the accessibility bus"); sys.exit(1)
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
if "--press" in sys.argv:
    # Presses the first shown button with this name, as a screen reader would (its action).
    want = sys.argv[sys.argv.index("--press") + 1]
    done = []
    def press(o, depth=0):
        if o is None or depth > 40 or done: return
        st = o.get_state_set()
        if o.get_name() == want and st.contains(Atspi.StateType.SHOWING):
            act = o.get_action_iface()
            if act and act.get_n_actions() > 0:
                act.do_action(0); done.append(1); return
        for i in range(o.get_child_count()):
            press(o.get_child_at_index(i), depth + 1)
    press(app)
    sys.exit(0 if done else 1)
if "--grab" in sys.argv:
    # Gives the keyboard focus to the first shown part with this name.
    want = sys.argv[sys.argv.index("--grab") + 1]
    done = []
    def grab(o, depth=0):
        if o is None or depth > 40 or done: return
        if o.get_name() == want and o.get_state_set().contains(Atspi.StateType.SHOWING):
            c = o.get_component_iface()
            if c and c.grab_focus():
                done.append(1); return
        for i in range(o.get_child_count()):
            grab(o.get_child_at_index(i), depth + 1)
    grab(app)
    sys.exit(0 if done else 1)
if "--where" in sys.argv:
    # The screen middle (x y) of the first shown part with this name: its place in the window
    # (AT-SPI on Wayland knows no more) plus the window's place (Hyprland's).
    import json, subprocess
    want = sys.argv[sys.argv.index("--where") + 1]
    found = []
    def look(o, depth=0):
        if o is None or depth > 40 or found: return
        st = o.get_state_set()
        if o.get_name() == want and st.contains(Atspi.StateType.SHOWING) and st.contains(Atspi.StateType.VISIBLE):
            e = o.get_extents(Atspi.CoordType.WINDOW)
            if e.width > 0 and e.height > 0:
                found.append((e.x + e.width // 2, e.y + e.height // 2))
                return
        for i in range(o.get_child_count()):
            look(o.get_child_at_index(i), depth + 1)
    look(app)
    if not found: sys.exit(1)
    wins = [c for c in json.loads(subprocess.run(["hyprctl", "clients", "-j"], capture_output=True, text=True).stdout)
            if c.get("class") == "io.github.ostropunk.Apertiph"]
    wx, wy = (wins[0]["at"] if wins else (0, 0))
    print(f"{found[0][0] + wx} {found[0][1] + wy}")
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
