#!/usr/bin/env python3
"""A keyboard for the tests, in the Wayland session it is started in: it speaks the protocol
itself (virtual-keyboard-unstable-v1), and gives its events the time they are sent at, as a real one
does. (wtype gives them all the time 0.)

    keyboard.py [-P KEY] [-p KEY] [-k KEY] [-s MS]…

-P presses a key, -p lets it go, -k does both, -s waits. Keys by their names in KEYS.
"""

import array, os, socket, struct, sys, time

# The kernel's codes, which the keymap below gives its letters.
KEYS = dict(Escape=1, BackSpace=14, Tab=15, Return=28, ctrl=29, shift=42, space=57, Left=105, Right=106,
            Up=103, Down=108, End=107, Page_Up=104, Delete=111, Menu=127, F2=60, F5=63, F10=68,
            a=30, b=48, c=46, d=32, e=18, h=35, r=19, t=20, y=21, z=44) | {"2": 3, "3": 4, "4": 5}
MODIFIERS = {"shift": 1, "ctrl": 4}
KEYMAP = b"""xkb_keymap {
xkb_keycodes { include "evdev+aliases(qwerty)" };
xkb_types { include "complete" };
xkb_compat { include "complete" };
xkb_symbols { include "pc+us+inet(evdev)" };
};\0"""

wayland = socket.socket(socket.AF_UNIX)
wayland.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))


def ask(of, what, *args, fds=()):
    body = b""
    for a in args:
        if isinstance(a, str):
            a = a.encode() + b"\0"
            body += struct.pack("=I", len(a)) + a + b"\0" * (-len(a) % 4)
        else:
            body += struct.pack("=I", a)
    head = struct.pack("=II", of, (len(body) + 8) << 16 | what)
    rights = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", fds))] if fds else []
    wayland.sendmsg([head + body], rights)


def hear_until_done(done):
    """What is said until `done` is: its object, number and words."""
    while True:
        of, size = struct.unpack("=II", wayland.recv(8, socket.MSG_WAITALL))
        body = wayland.recv((size >> 16) - 8, socket.MSG_WAITALL) if size >> 16 > 8 else b""
        if of == 1 and size & 0xFFFF == 0:
            sys.exit(f"the compositor refuses: {body}")
        if of == done:
            return
        yield of, size & 0xFFFF, body


DISPLAY, REGISTRY, DONE, SEAT, MANAGER, KEYBOARD, READY = range(1, 8)
ask(DISPLAY, 1, REGISTRY)
ask(DISPLAY, 0, DONE)
found = {}
for of, what, body in hear_until_done(DONE):
    if of == REGISTRY and what == 0:
        name, length = struct.unpack_from("=II", body)
        found[body[8 : 7 + length].decode()] = name
for interface, new in (("wl_seat", SEAT), ("zwp_virtual_keyboard_manager_v1", MANAGER)):
    ask(REGISTRY, 0, found[interface], interface, 1, new)
ask(MANAGER, 0, SEAT, KEYBOARD)
keymap = os.memfd_create("keymap")
os.write(keymap, KEYMAP)
ask(KEYBOARD, 0, 1, len(KEYMAP), fds=[keymap])
ask(DISPLAY, 0, READY)
list(hear_until_done(READY))

held = 0


def key(name, is_down):
    global held
    ask(KEYBOARD, 1, time.clock_gettime_ns(time.CLOCK_MONOTONIC) // 1_000_000 & 0xFFFFFFFF, KEYS[name], is_down)
    if name in MODIFIERS:
        held ^= MODIFIERS[name]
        ask(KEYBOARD, 2, held, 0, 0, 0)


for what, value in zip(sys.argv[1::2], sys.argv[2::2]):
    if what == "-s":
        time.sleep(int(value) / 1000)
    if what in ("-P", "-k"):
        key(value, 1)
    if what in ("-p", "-k"):
        key(value, 0)
# All of it has been heard before the keyboard goes.
ask(DISPLAY, 0, READY + 1)
list(hear_until_done(READY + 1))
