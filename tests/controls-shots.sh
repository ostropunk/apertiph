#!/bin/sh
# The controls over the picture and the picture menus, in a running Wayland session with its own home:
#   controls-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# The viewer's bar (showing when the viewer opens, fading, back with the pointer near it, each
# control once), its buttons (pressed through tests/a11y.py), a click stepping on and a double
# click zooming; the picture menu on a right click and the Menu key in the viewer and the grid;
# the grid's Rotate buttons, and nothing that can't be done showing. Needs grim, wtype, ydotool,
# magick, python-gobject; moves the pointer, so run it in a test machine. Lines starting with FAIL
# are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(realpath "$(dirname "$0")")
mkdir -p "$O"; rm -f "$O"/apertiph-7*.png; : >"$O/apertiph.log"
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config" "$H/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
cp "$P"/01-* "$P"/04-* "$P"/07-* "$H/Pictures/"
n=1; for f in "$H"/Pictures/*; do touch -d "2024-06-$((20 - n)) 12:00" "$f"; n=$((n + 1)); done
J1=$(ls "$H"/Pictures/01-*); J4=$(ls "$H"/Pictures/04-*)
pkill -x apertiph; sleep 0.5
start() {
    LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1
}
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
k() { wtype "$@"; sleep 0.4; }
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
# The pointer to (x, y) on the screen, by Hyprland (ydotool's absolute moves are scaled).
to() {
    hyprctl dispatch "hl.dsp.cursor.move({x = $1, y = $2})" >/dev/null
    ydotool mousemove -x 1 -y 0 >/dev/null; ydotool mousemove -x -1 -y 0 >/dev/null; sleep 0.3
}
# (Hyprland's warps after the first don't reach the app as moves; a device's move does.)
nudge() { ydotool mousemove -x 12 -y 8 >/dev/null; sleep 0.5; }
right_click() { ydotool click 0xC1 >/dev/null; sleep 0.8; }
left_click() { ydotool click 0xC0 >/dev/null; sleep 0.8; }
size() { magick identify -format '%wx%h' "$1[0]"; }
want() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
# The middle of a widget the screen reader sees by this name (tests/a11y.py --where), else "";
# and pressing a button through its screen reader action (AT-SPI's places are some pixels off on
# Wayland, too far to click the bar's small buttons by them).
where() { python3 "$T/a11y.py" --where "$1" 2>/dev/null | tail -1; }
press() { python3 "$T/a11y.py" --press "$1" || fail "no button '$1' to press"; sleep 0.6; }

start; sleep 2
k -k Return; sleep 3                        # add Pictures; the grid has the focus
size_before=$(size "$J1")
# Nothing chosen: no rotate buttons (nothing that can't be done shows).
if python3 "$T/a11y.py" --selected | grep -q 'selected: 0'; then
    [ -z "$(where "Rotate right (R)")" ] || fail "grid: rotate buttons with nothing chosen"
fi
# The grid's Rotate right button, once a picture is chosen.
k -k Home; sleep 0.5
xy=$(where "Rotate right (R)")
[ -n "$xy" ] || fail "grid: no Rotate right button"
[ -n "$xy" ] && { to $xy; left_click; sleep 2; }
want "$(size "$J1")" "$(echo "$size_before" | awk -Fx '{print $2"x"$1}')" "grid's Rotate right button"
shot 70-grid-turned
# Right click on the second cell: its menu, and it's the one chosen.
to 690 220; right_click
shot 71-grid-menu 0.3
python3 "$T/a11y.py" 2>/dev/null | grep -q 'Move File to Trash' || fail "grid: no picture menu on a right click"
k -k Escape
k -k Menu
shot 72-grid-menu-key 0.3
python3 "$T/a11y.py" 2>/dev/null | grep -q 'Move File to Trash' || fail "grid: no picture menu on the Menu key"
k -k Escape

# The viewer: the bar shows when it opens, then fades (the log says which: it fades by its
# opacity, so the screen reader sees it either way).
state() { grep -o 'controls [a-z]*' "$O/apertiph.log" | tail -1 | cut -d' ' -f2; }
title() { python3 "$T/a11y.py" | grep -o "frame: '[^']*'" | head -1; }
# The middle of the bar's place: the window's bottom middle, 42 px up.
bar_xy() {
    hyprctl clients -j | python3 -c "import json,sys
c=[c for c in json.load(sys.stdin) if c['class']=='io.github.ostropunk.Apertiph'][0]
print(c['at'][0]+c['size'][0]//2, c['at'][1]+c['size'][1]-42)"
}
k -k Home; k -k Return; sleep 1
want "$(state)" shown "viewer: the bar shows when it opens"
shot 73-viewer-bar 0.1
sleep 3.5
want "$(state)" hidden "viewer: the bar fades after a while"
shot 74-viewer-rested 0.1
# Opened again, and the pointer leaves the window at once: the bar still stays its 2.5 seconds.
k -k Escape; sleep 1; to 640 300; nudge
k -k Return; to 640 10; nudge; sleep 0.5
want "$(state)" shown "viewer: the bar went early when the pointer left"
sleep 3
want "$(state)" hidden "viewer: the bar stayed after the pointer left"
# Only the title in the header: each control once, on the bar.
want "$(python3 "$T/a11y.py" | grep -c "button: 'Next picture'")" 1 "viewer: Next picture more than once"
want "$(python3 "$T/a11y.py" | grep -c "button: 'Zoom in'")" 1 "viewer: Zoom in more than once"
# A move over the middle doesn't bring the bar; the pointer near it does, and it stays there.
to 640 300; nudge
want "$(state)" hidden "viewer: the bar came on a move over the middle"
set -- $(bar_xy); to "$1" "$2"; sleep 0.5
want "$(state)" shown "viewer: the bar didn't come with the pointer near it"
shot 74b-pointer-on-bar 0.1
sleep 3.5
want "$(state)" shown "viewer: the bar went while the pointer was on it"
# Rotate right from the bar: the picture turns back to how it was.
xy=$(where "Rotate right (R)")
press "Rotate right (R)"; press "Rotate right (R)"; press "Rotate right (R)"; sleep 2
want "$(size "$J1")" "$size_before" "viewer: three Rotate rights from the bar (four in all)"
# Rotating brought up a toast: the bar went up above it.
xy2=$(where "Rotate right (R)"); shot 74c-above-toast 0.1
[ -n "$xy" ] && [ -n "$xy2" ] && [ "${xy2#* }" -lt $((${xy#* } - 40)) ] || fail "viewer: the bar didn't make room for the toast ($xy, then $xy2)"
want "$(state)" shown "viewer: the bar went away from the pointer when the toast lifted it"
sleep 5.5
# A click on the picture: the next one; a double click zooms instead.
to 640 300; t1=$(title); left_click; sleep 1
t2=$(title); [ "$t1" != "$t2" ] || fail "viewer: a click didn't step on ($t1)"
ydotool click -r 2 -D 60 0xC0 >/dev/null; sleep 1.2
want "$(title)" "$t2" "viewer: a double click stepped on"
shot 74d-double-click 0.1
ydotool click -r 2 -D 60 0xC0 >/dev/null; sleep 1   # back to fit
k -k BackSpace; sleep 1
# Right click on the picture: the menu.
to 500 300; right_click
shot 75-viewer-menu 0.3
python3 "$T/a11y.py" 2>/dev/null | grep -q 'Move File to Trash' || fail "viewer: no picture menu on a right click"
k -k Escape
k -k Menu
python3 "$T/a11y.py" 2>/dev/null | grep -q 'Move File to Trash' || fail "viewer: no picture menu on the Menu key"
k -k Escape
# Play: a slideshow (full screen), the button now pauses, Stop ends it.
press "Start slideshow (F5)"; sleep 1.5
[ -n "$(where "Pause slideshow (Space)")" ] || fail "slideshow: the play button doesn't say Pause"
set -- $(bar_xy); to "$1" "$2"; sleep 0.5
shot 76-slideshow-bar 0.2
press "Stop slideshow (Escape)"; sleep 1.5
shot 77-stopped 0.3
[ -z "$(where "Stop slideshow (Escape)")" ] || fail "slideshow: Stop still there after stopping"
# One picture alone: no stepping, no slideshow; rotating, yes.
k -k Escape; sleep 0.5
mkdir -p "$H/one"; cp "$J4" "$H/one/alone.jpg"
start "$H/one/alone.jpg"; sleep 2
shot 78-alone 0.2
[ -n "$(where "Rotate right (R)")" ] || fail "alone: no Rotate right on the bar"
for b in "Next picture" "Previous picture" "Start slideshow (F5)"; do
    [ -z "$(where "$b")" ] || fail "alone: '$b' shows with one picture"
done
pkill -x apertiph; sleep 0.5
# A double click while Apertiph is busy for longer than a double click takes (stopped here): it zooms, and
# doesn't step on, though the second click is read late.
start "$J1"; sleep 3
to 640 300; ydotool click 0xC0 >/dev/null; sleep 1; t1=$(title)
ydotool click 0xC0 >/dev/null; pkill -STOP -x apertiph; ydotool click 0xC0 >/dev/null; sleep 0.6; pkill -CONT -x apertiph
sleep 1.2; want "$(title)" "$t1" "viewer: a double click read late stepped on"
pkill -x apertiph
rm -rf "$H"
echo done
