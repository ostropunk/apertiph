#!/usr/bin/env python3
"""Apertiph as a screen reader sees it: prints the named parts of its AT-SPI tree.

Start Apertiph first. Needs python-gobject and at-spi2-core."""
import sys, time, gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

def find_app():
    desktop = Atspi.get_desktop(0)
    for i in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(i)
        if app and app.get_name() in ("apertiph", "Apertiph"):
            return app

def list_parts(part, depth, lines):
    if part is None or depth > 40: return
    role, name = part.get_role_name(), part.get_name()
    if name or role in ("image", "frame"):
        description = part.get_description()
        lines.append(f"{'  '*min(depth,6)}{role}: {name!r}" + (f" ({description})" if description else ""))
    for i in range(part.get_child_count()):
        list_parts(part.get_child_at_index(i), depth + 1, lines)

for _ in range(20):
    app = find_app()
    if app: break
    time.sleep(0.5)
if not app:
    print("FAIL: apertiph not on the accessibility bus"); sys.exit(1)
if "--selected" in sys.argv:
    # How many grid cells are selected.
    selected_count = [0]
    def count_selected(part, depth=0):
        if part is None or depth > 40: return
        if part.get_role_name() == "table cell" and part.get_state_set().contains(Atspi.StateType.SELECTED):
            selected_count[0] += 1
        for i in range(part.get_child_count()):
            count_selected(part.get_child_at_index(i), depth + 1)
    count_selected(app)
    print(f"selected: {selected_count[0]}")
    sys.exit(0)
if "--press" in sys.argv:
    # Presses the first shown button with this name, as a screen reader would (its action).
    wanted_name = sys.argv[sys.argv.index("--press") + 1]
    pressed = []
    def press_button(part, depth=0):
        if part is None or depth > 40 or pressed: return
        states = part.get_state_set()
        if part.get_name() == wanted_name and states.contains(Atspi.StateType.SHOWING):
            actions = part.get_action_iface()
            if actions and actions.get_n_actions() > 0:
                actions.do_action(0); pressed.append(1); return
        for i in range(part.get_child_count()):
            press_button(part.get_child_at_index(i), depth + 1)
    press_button(app)
    sys.exit(0 if pressed else 1)
if "--grab" in sys.argv:
    # Gives the keyboard focus to the first shown part with this name.
    wanted_name = sys.argv[sys.argv.index("--grab") + 1]
    focused = []
    def grab_focus(part, depth=0):
        if part is None or depth > 40 or focused: return
        if part.get_name() == wanted_name and part.get_state_set().contains(Atspi.StateType.SHOWING):
            component = part.get_component_iface()
            if component and component.grab_focus():
                focused.append(1); return
        for i in range(part.get_child_count()):
            grab_focus(part.get_child_at_index(i), depth + 1)
    grab_focus(app)
    sys.exit(0 if focused else 1)
if "--where" in sys.argv:
    # The screen middle (x y) of the first shown part with this name: its place in the window
    # (AT-SPI on Wayland knows no more) plus the window's place (Hyprland's).
    import json, subprocess
    wanted_name = sys.argv[sys.argv.index("--where") + 1]
    middles = []
    def collect_middles(part, depth=0):
        if part is None or depth > 40 or middles: return
        states = part.get_state_set()
        if part.get_name() == wanted_name and states.contains(Atspi.StateType.SHOWING) and states.contains(Atspi.StateType.VISIBLE):
            extents = part.get_extents(Atspi.CoordType.WINDOW)
            if extents.width > 0 and extents.height > 0:
                middles.append((extents.x + extents.width // 2, extents.y + extents.height // 2))
                return
        for i in range(part.get_child_count()):
            collect_middles(part.get_child_at_index(i), depth + 1)
    collect_middles(app)
    if not middles: sys.exit(1)
    windows = [window for window in json.loads(subprocess.run(["hyprctl", "clients", "-j"], capture_output=True, text=True).stdout)
            if window.get("class") == "io.github.ostropunk.Apertiph"]
    window_x, window_y = (windows[0]["at"] if windows else (0, 0))
    print(f"{middles[0][0] + window_x} {middles[0][1] + window_y}")
    sys.exit(0)
if "--focus" in sys.argv:
    # Only what has the keyboard focus.
    def print_focused(part, depth=0):
        if part is None or depth > 40: return
        if part.get_state_set().contains(Atspi.StateType.FOCUSED):
            print(f"focus: {part.get_role_name()}: {part.get_name()!r}")
        for i in range(part.get_child_count()):
            print_focused(part.get_child_at_index(i), depth + 1)
    print_focused(app)
    sys.exit(0)
lines = []; list_parts(app, 0, lines); print("\n".join(lines))
