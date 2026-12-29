#!/usr/bin/env python3
"""A keyboard for the tests, in the Wayland session it is started in. It uses the protocol
virtual-keyboard-unstable-v1 directly, so that each event has the time it is sent at, as on a real
keyboard. (wtype gives all events the time 0.)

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


def send_request(object_id, opcode, *args, fds=()):
    body = b""
    for value in args:
        if isinstance(value, str):
            value = value.encode() + b"\0"
            body += struct.pack("=I", len(value)) + value + b"\0" * (-len(value) % 4)
        else:
            body += struct.pack("=I", value)
    header = struct.pack("=II", object_id, (len(body) + 8) << 16 | opcode)
    ancillary_data = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", fds))] if fds else []
    wayland.sendmsg([header + body], ancillary_data)


def receive_events_until(done_id):
    """Gives the events that come before the one of the object `done_id`: each event's object, opcode and content."""
    while True:
        object_id, size = struct.unpack("=II", wayland.recv(8, socket.MSG_WAITALL))
        body = wayland.recv((size >> 16) - 8, socket.MSG_WAITALL) if size >> 16 > 8 else b""
        if object_id == 1 and size & 0xFFFF == 0:
            sys.exit(f"the compositor refuses: {body}")
        if object_id == done_id:
            return
        yield object_id, size & 0xFFFF, body


DISPLAY, REGISTRY, REGISTRY_LISTED, SEAT, MANAGER, KEYBOARD, KEYMAP_READ = range(1, 8)
send_request(DISPLAY, 1, REGISTRY)
send_request(DISPLAY, 0, REGISTRY_LISTED)
interface_names = {}
for object_id, opcode, body in receive_events_until(REGISTRY_LISTED):
    if object_id == REGISTRY and opcode == 0:
        global_name, length = struct.unpack_from("=II", body)
        interface_names[body[8 : 7 + length].decode()] = global_name
for interface, new_id in (("wl_seat", SEAT), ("zwp_virtual_keyboard_manager_v1", MANAGER)):
    send_request(REGISTRY, 0, interface_names[interface], interface, 1, new_id)
send_request(MANAGER, 0, SEAT, KEYBOARD)
keymap = os.memfd_create("keymap")
os.write(keymap, KEYMAP)
send_request(KEYBOARD, 0, 1, len(KEYMAP), fds=[keymap])
send_request(DISPLAY, 0, KEYMAP_READ)
list(receive_events_until(KEYMAP_READ))

held_modifiers = 0


def send_key(key_name, is_down):
    global held_modifiers
    send_request(KEYBOARD, 1, time.clock_gettime_ns(time.CLOCK_MONOTONIC) // 1_000_000 & 0xFFFFFFFF, KEYS[key_name], is_down)
    if key_name in MODIFIERS:
        held_modifiers ^= MODIFIERS[key_name]
        send_request(KEYBOARD, 2, held_modifiers, 0, 0, 0)


for option, value in zip(sys.argv[1::2], sys.argv[2::2]):
    if option == "-s":
        time.sleep(int(value) / 1000)
    if option in ("-P", "-k"):
        send_key(value, 1)
    if option in ("-p", "-k"):
        send_key(value, 0)
# Waits until the compositor has read all of it, before this program ends and the keyboard goes.
send_request(DISPLAY, 0, KEYMAP_READ + 1)
list(receive_events_until(KEYMAP_READ + 1))
