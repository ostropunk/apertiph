#!/bin/sh
# The controls over the picture and the picture menus, in a running Wayland session with its own home:
#   controls-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# The viewer's bar (showing when the viewer opens, fading, back with the pointer near it, each
# control once), its buttons (pressed through tests/a11y.py), a click stepping on and a double
# click zooming; the picture menu on a right click and the Menu key in the viewer and the grid;
# the grid's Rotate buttons, and nothing that can't be done showing. Needs grim, wtype, ydotool,
# magick, python-gobject; moves the pointer, so run it in a test machine. Lines starting with FAIL
# are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(realpath "$(dirname "$0")")
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-7*.png; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data" "$TEST_HOME/cache" "$TEST_HOME/config" "$TEST_HOME/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
cp "$PICTURE_FOLDER"/01-* "$PICTURE_FOLDER"/04-* "$PICTURE_FOLDER"/07-* "$TEST_HOME/Pictures/"
number=1; for picture_file in "$TEST_HOME"/Pictures/*; do touch -d "2024-06-$((20 - number)) 12:00" "$picture_file"; number=$((number + 1)); done
PICTURE_01=$(ls "$TEST_HOME"/Pictures/01-*); PICTURE_04=$(ls "$TEST_HOME"/Pictures/04-*)
pkill -x apertiph; sleep 0.5
start_apertiph() {
    LANGUAGE=en XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1
}
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
press_keys() { wtype "$@"; sleep 0.4; }
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
# The pointer to (x, y) on the screen, by Hyprland (ydotool's absolute moves are scaled).
move_pointer_to() {
    hyprctl dispatch "hl.dsp.cursor.move({x = $1, y = $2})" >/dev/null
    ydotool mousemove -x 1 -y 0 >/dev/null; ydotool mousemove -x -1 -y 0 >/dev/null; sleep 0.3
}
# (Hyprland's warps after the first don't reach the app as moves; a device's move does.)
nudge_pointer() { ydotool mousemove -x 12 -y 8 >/dev/null; sleep 0.5; }
right_click() { ydotool click 0xC1 >/dev/null; sleep 0.8; }
left_click() { ydotool click 0xC0 >/dev/null; sleep 0.8; }
picture_size() { magick identify -format '%wx%h' "$1[0]"; }
expect_equal() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
# `middle_of` gives the middle of the widget that a screen reader knows by this name (tests/a11y.py --where), or "".
# `press_button` presses a button by its screen reader action. (It can't click there: on Wayland AT-SPI's
# positions are some pixels off, too far for the bar's small buttons.)
middle_of() { python3 "$TESTS_FOLDER/a11y.py" --where "$1" 2>/dev/null | tail -1; }
press_button() { python3 "$TESTS_FOLDER/a11y.py" --press "$1" || fail "no button '$1' to press"; sleep 0.6; }

start_apertiph; sleep 2
press_keys -k Return; sleep 3                        # add Pictures; the grid has the focus
size_before=$(picture_size "$PICTURE_01")
# Nothing chosen: no rotate buttons (nothing that can't be done shows).
if python3 "$TESTS_FOLDER/a11y.py" --selected | grep -q 'selected: 0'; then
    [ -z "$(middle_of "Rotate right (R)")" ] || fail "grid: rotate buttons with nothing chosen"
fi
# The grid's Rotate right button, once a picture is chosen.
press_keys -k Home; sleep 0.5
point=$(middle_of "Rotate right (R)")
[ -n "$point" ] || fail "grid: no Rotate right button"
[ -n "$point" ] && { move_pointer_to $point; left_click; sleep 2; }
expect_equal "$(picture_size "$PICTURE_01")" "$(echo "$size_before" | awk -Fx '{print $2"x"$1}')" "grid's Rotate right button"
take_screenshot 70-grid-turned
# Right click on the second cell: its menu, and it's the one chosen.
move_pointer_to 690 220; right_click
take_screenshot 71-grid-menu 0.3
python3 "$TESTS_FOLDER/a11y.py" 2>/dev/null | grep -q 'Move File to Trash' || fail "grid: no picture menu on a right click"
press_keys -k Escape
press_keys -k Menu
take_screenshot 72-grid-menu-key 0.3
python3 "$TESTS_FOLDER/a11y.py" 2>/dev/null | grep -q 'Move File to Trash' || fail "grid: no picture menu on the Menu key"
press_keys -k Escape

# The viewer: the bar shows when it opens, then fades (the log says which: it fades by its
# opacity, so the screen reader sees it either way).
bar_state() { grep -o 'controls [a-z]*' "$OUT_FOLDER/apertiph.log" | tail -1 | cut -d' ' -f2; }
window_title() { python3 "$TESTS_FOLDER/a11y.py" | grep -o "frame: '[^']*'" | head -1; }
# The middle of the bar's place: the window's bottom middle, 42 px up.
middle_of_bar() {
    hyprctl clients -j | python3 -c "import json,sys
window=[c for c in json.load(sys.stdin) if c['class']=='io.github.ostropunk.Apertiph'][0]
print(window['at'][0]+window['size'][0]//2, window['at'][1]+window['size'][1]-42)"
}
press_keys -k Home; press_keys -k Return; sleep 1
expect_equal "$(bar_state)" shown "viewer: the bar shows when it opens"
take_screenshot 73-viewer-bar 0.1
sleep 3.5
expect_equal "$(bar_state)" hidden "viewer: the bar fades after a while"
take_screenshot 74-viewer-rested 0.1
# Opened again, and the pointer leaves the window at once: the bar still stays its 2.5 seconds.
press_keys -k Escape; sleep 1; move_pointer_to 640 300; nudge_pointer
press_keys -k Return; move_pointer_to 640 10; nudge_pointer; sleep 0.5
expect_equal "$(bar_state)" shown "viewer: the bar went early when the pointer left"
sleep 3
expect_equal "$(bar_state)" hidden "viewer: the bar stayed after the pointer left"
# Only the title in the header: each control once, on the bar.
expect_equal "$(python3 "$TESTS_FOLDER/a11y.py" | grep -c "button: 'Next picture'")" 1 "viewer: Next picture more than once"
expect_equal "$(python3 "$TESTS_FOLDER/a11y.py" | grep -c "button: 'Zoom in'")" 1 "viewer: Zoom in more than once"
# A move over the middle doesn't bring the bar; the pointer near it does, and it stays there.
move_pointer_to 640 300; nudge_pointer
expect_equal "$(bar_state)" hidden "viewer: the bar came on a move over the middle"
set -- $(middle_of_bar); move_pointer_to "$1" "$2"; sleep 0.5
expect_equal "$(bar_state)" shown "viewer: the bar didn't come with the pointer near it"
take_screenshot 74b-pointer-on-bar 0.1
sleep 3.5
expect_equal "$(bar_state)" shown "viewer: the bar went while the pointer was on it"
# Rotate right from the bar: the picture turns back to how it was.
point=$(middle_of "Rotate right (R)")
press_button "Rotate right (R)"; press_button "Rotate right (R)"; press_button "Rotate right (R)"; sleep 2
expect_equal "$(picture_size "$PICTURE_01")" "$size_before" "viewer: three Rotate rights from the bar (four in all)"
# Rotating brought up a toast: the bar went up above it.
point_above_toast=$(middle_of "Rotate right (R)"); take_screenshot 74c-above-toast 0.1
[ -n "$point" ] && [ -n "$point_above_toast" ] && [ "${point_above_toast#* }" -lt $((${point#* } - 40)) ] || fail "viewer: the bar didn't make room for the toast ($point, then $point_above_toast)"
expect_equal "$(bar_state)" shown "viewer: the bar went away from the pointer when the toast lifted it"
sleep 5.5
# A click on the picture: the next one; a double click zooms instead.
move_pointer_to 640 300; title_before=$(window_title); left_click; sleep 1
title_after=$(window_title); [ "$title_before" != "$title_after" ] || fail "viewer: a click didn't step on ($title_before)"
ydotool click -r 2 -D 60 0xC0 >/dev/null; sleep 1.2
expect_equal "$(window_title)" "$title_after" "viewer: a double click stepped on"
take_screenshot 74d-double-click 0.1
ydotool click -r 2 -D 60 0xC0 >/dev/null; sleep 1   # back to fit
press_keys -k BackSpace; sleep 1
# Right click on the picture: the menu.
move_pointer_to 500 300; right_click
take_screenshot 75-viewer-menu 0.3
python3 "$TESTS_FOLDER/a11y.py" 2>/dev/null | grep -q 'Move File to Trash' || fail "viewer: no picture menu on a right click"
press_keys -k Escape
press_keys -k Menu
python3 "$TESTS_FOLDER/a11y.py" 2>/dev/null | grep -q 'Move File to Trash' || fail "viewer: no picture menu on the Menu key"
press_keys -k Escape
# Play: a slideshow (full screen), the button now pauses, Stop ends it.
press_button "Start slideshow (F5)"; sleep 1.5
[ -n "$(middle_of "Pause slideshow (Space)")" ] || fail "slideshow: the play button doesn't say Pause"
set -- $(middle_of_bar); move_pointer_to "$1" "$2"; sleep 0.5
take_screenshot 76-slideshow-bar 0.2
press_button "Stop slideshow (Escape)"; sleep 1.5
take_screenshot 77-stopped 0.3
[ -z "$(middle_of "Stop slideshow (Escape)")" ] || fail "slideshow: Stop still there after stopping"
# One picture alone: no stepping, no slideshow; rotating, yes.
press_keys -k Escape; sleep 0.5
mkdir -p "$TEST_HOME/one"; cp "$PICTURE_04" "$TEST_HOME/one/alone.jpg"
start_apertiph "$TEST_HOME/one/alone.jpg"; sleep 2
take_screenshot 78-alone 0.2
[ -n "$(middle_of "Rotate right (R)")" ] || fail "alone: no Rotate right on the bar"
for button in "Next picture" "Previous picture" "Start slideshow (F5)"; do
    [ -z "$(middle_of "$button")" ] || fail "alone: '$button' shows with one picture"
done
pkill -x apertiph; sleep 0.5
# A double click while Apertiph is busy for longer than a double click takes (stopped here): it zooms, and
# doesn't step on, though the second click is read late.
start_apertiph "$PICTURE_01"; sleep 3
move_pointer_to 640 300; ydotool click 0xC0 >/dev/null; sleep 1; title_before=$(window_title)
ydotool click 0xC0 >/dev/null; pkill -STOP -x apertiph; ydotool click 0xC0 >/dev/null; sleep 0.6; pkill -CONT -x apertiph
sleep 1.2; expect_equal "$(window_title)" "$title_before" "viewer: a double click read late stepped on"
pkill -x apertiph
rm -rf "$TEST_HOME"
echo done
