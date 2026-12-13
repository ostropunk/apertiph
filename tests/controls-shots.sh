#!/bin/sh
# The controls over the picture and the picture menus, in a running Wayland session with its own home:
#   controls-shots.sh SNAPS-BINARY PICTURE-FOLDER OUT-FOLDER
# The viewer's bar fading in on a pointer move and out after a rest; its Rotate right and play
# buttons (found by tests/a11y.py); the picture menu on a right click and the Menu key in the
# viewer and the grid; the grid's Rotate buttons, and nothing that can't be done showing. Needs grim, wtype, ydotool, magick,
# python-gobject; moves the pointer, so run it in a test machine. Lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(realpath "$(dirname "$0")")
mkdir -p "$O"; rm -f "$O"/snaps-7*.png; : >"$O/snaps.log"
H=$(mktemp -d ~/.cache/snaps-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config" "$H/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
cp "$P"/01-* "$P"/04-* "$P"/07-* "$H/Pictures/"
n=1; for f in "$H"/Pictures/*; do touch -d "2024-06-$((20 - n)) 12:00" "$f"; n=$((n + 1)); done
J1=$(ls "$H"/Pictures/01-*); J4=$(ls "$H"/Pictures/04-*)
pkill -x snaps; sleep 0.5
start() {
    XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=snaps \
        setsid -f "$B" "$@" >>"$O/snaps.log" 2>&1
}
shot() { sleep "${2:-1}"; grim "$O/snaps-$1.png"; echo "shot $1"; }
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
python3 "$T/a11y.py" 2>/dev/null | grep -q 'Move to Trash' || fail "grid: no picture menu on a right click"
k -k Escape
k -k Menu
shot 72-grid-menu-key 0.3
python3 "$T/a11y.py" 2>/dev/null | grep -q 'Move to Trash' || fail "grid: no picture menu on the Menu key"
k -k Escape

# The viewer.
k -k Home; k -k Return; sleep 2
to 640 400; nudge
shot 73-viewer-bar 0.2
xy=$(where "Rotate right (R)")
[ -n "$xy" ] || fail "viewer: no bar after a pointer move"
sleep 3.5
shot 74-viewer-rested 0.1
[ -z "$(where "Rotate right (R)")" ] || fail "viewer: the bar is still there after a rest"
# Rotate right from the bar: the picture turns back to how it was.
to 640 400; nudge
xy=$(where "Rotate right (R)")
press "Rotate right (R)"; press "Rotate right (R)"; press "Rotate right (R)"; sleep 2
want "$(size "$J1")" "$size_before" "viewer: three Rotate rights from the bar (four in all)"
# Rotating brought up a toast: the bar went up above it.
to 640 400; nudge
xy2=$(where "Rotate right (R)"); shot 74c-above-toast 0.1
[ -n "$xy" ] && [ -n "$xy2" ] && [ "${xy2#* }" -lt $((${xy#* } - 40)) ] || fail "viewer: the bar didn't make room for the toast ($xy, then $xy2)"
# The bar stays while the pointer rests on it (once the toast has gone: back down).
sleep 6; to 640 400; nudge
xy=$(where "Rotate right (R)")
set -- $xy; to "$1" $(($2 + 18)); sleep 3.5
[ -n "$(where "Rotate right (R)")" ] || fail "viewer: the bar went while the pointer was on it"
# Right click on the picture: the menu.
to 500 400; right_click
shot 75-viewer-menu 0.3
python3 "$T/a11y.py" 2>/dev/null | grep -q 'Move to Trash' || fail "viewer: no picture menu on a right click"
k -k Escape
k -k Menu
python3 "$T/a11y.py" 2>/dev/null | grep -q 'Move to Trash' || fail "viewer: no picture menu on the Menu key"
k -k Escape
# Play: a slideshow (full screen), the button now pauses, Stop ends it.
to 640 400; nudge
xy=$(where "Start slideshow (F5)")
[ -n "$xy" ] || fail "viewer: no Start slideshow button"
press "Start slideshow (F5)"; sleep 1.5
nudge
shot 76-slideshow-bar 0.2
[ -n "$(where "Pause slideshow (Space)")" ] || fail "slideshow: the play button doesn't say Pause"
xy=$(where "Stop slideshow (Escape)")
[ -n "$xy" ] || fail "slideshow: no Stop button"
press "Stop slideshow (Escape)"; sleep 1.5
shot 77-stopped 0.3
[ -z "$(where "Stop slideshow (Escape)")" ] || fail "slideshow: Stop still there after stopping"
# One picture alone: no stepping, no slideshow; rotating, yes.
k -k Escape; sleep 0.5
mkdir -p "$H/one"; cp "$J4" "$H/one/alone.jpg"
start "$H/one/alone.jpg"; sleep 2
to 640 400; nudge
shot 78-alone 0.2
[ -n "$(where "Rotate right (R)")" ] || fail "alone: no Rotate right on the bar"
for b in "Next picture" "Previous picture" "Start slideshow (F5)"; do
    [ -z "$(where "$b")" ] || fail "alone: '$b' shows with one picture"
done
pkill -x snaps
rm -rf "$H"
echo done
