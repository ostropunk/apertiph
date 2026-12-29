#!/bin/sh
# The edit page's tools in a running Wayland session, with its own empty home:
#   edit-tools-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Puts, drags, writes and draws one of each, changes how they look, and checks the library and what
# a screen reader hears. Needs grim, wtype, ydotool, python-gobject, Hyprland; types and points into
# the session, so run it in a test machine. Lines starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(dirname "$0")
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-9*.png; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data" "$TEST_HOME/cache" "$TEST_HOME/config" "$TEST_HOME/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
cp "$PICTURE_FOLDER"/07-* "$TEST_HOME/Pictures/"
LIBRARY_FILE="$TEST_HOME/data/apertiph/library.db"
pkill -x apertiph; sleep 0.5
start_apertiph() {
    LANGUAGE=en XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1
}
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
query_library() { python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in conn.execute(sys.argv[2])))" "$LIBRARY_FILE" "$1"; }
saved_drawing() { query_library "SELECT svg FROM edits e JOIN pictures p ON p.id=e.picture WHERE p.path LIKE '%/$1-%'"; }
expect_in_drawing() { saved_drawing "$1" | grep -qF "$2" || fail "$3: no '$2' in $(saved_drawing "$1")"; }
press_keys() { wtype "$@"; sleep 0.4; }
expect_heard() { python3 "$TESTS_FOLDER/a11y.py" >"$OUT_FOLDER/a11y-edit.txt"; grep -qF -- "$1" "$OUT_FOLDER/a11y-edit.txt" || fail "$2: a screen reader doesn't hear '$1'"; }
press_button() { python3 "$TESTS_FOLDER/a11y.py" --press "$1" || fail "no '$1' to press"; sleep 0.6; }
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
move_pointer_to() { hyprctl dispatch "hl.dsp.cursor.move({x = $1, y = $2})" >/dev/null; ydotool mousemove -x 1 -y 0; sleep 0.2; }

# Presses at $1, $2 and drags through the points after it, counted from the picture's middle.
drag_through() { move_pointer_to $((MIDDLE_X + $1)) $((MIDDLE_Y + $2)); shift 2; ydotool click 0x40; sleep 0.1
    while [ $# -gt 1 ]; do move_pointer_to $((MIDDLE_X + $1)) $((MIDDLE_Y + $2)); shift 2; done; ydotool click 0x80; sleep 0.6; }
click_at() { move_pointer_to $((MIDDLE_X + $1)) $((MIDDLE_Y + $2)); ydotool click 0xC0; sleep 0.6; }
press_done() { press_keys -M ctrl -k Return -m ctrl; sleep 0.8; }
open_edit_page() { press_keys e; sleep 1.2; }

start_apertiph; sleep 2
press_keys -k Return; sleep 2.5; press_keys -k Home; open_edit_page            # 07: 800x600
# By the keys: an arrow in the middle, sized by one step (8 pixels), blue and thick.
press_keys a; press_keys -k Return; press_keys -M shift -k Right -m shift
expect_heard "Arrow, 1 of 1, 208 × 150 at 300, 225" "arrow by the keys"
press_button "Blue"; press_button "Large"; take_screenshot 90-arrow 0.3
# A text, changed again; one step for each.
press_keys t; press_keys -k Return; sleep 0.4; press_keys "Hej du"; take_screenshot 91-writing 0.5; press_keys -k Return; sleep 0.4
expect_heard "Text “Hej du”, 2 of 2" "text by the keys"
press_keys -k Return; sleep 0.4; press_keys "Tack"; press_keys -k Return; sleep 0.4; expect_heard "Text “Tack”, 2 of 2" "text changed"
press_keys -M ctrl z -m ctrl; press_keys -k space; press_keys -k space; expect_heard "Text “Hej du”, 2 of 2" "one undo for a text"
press_keys -M ctrl y -m ctrl
# Nothing written is no text; Escape in the field keeps what is written, and the page.
press_keys -k Return; sleep 0.4; press_keys -k Return; sleep 0.4; expect_heard "Nothing chosen" "an empty text"
middle=$(python3 "$TESTS_FOLDER/a11y.py" --where "07-circle.png"); MIDDLE_X=${middle% *}; MIDDLE_Y=${middle#* }
click_at -200 -150; press_keys "Klick"; press_keys -k Escape; sleep 0.5; expect_heard "Text “Klick”, 3 of 3" "text by a click"
# By the pointer: a white ellipse, then freehand twice, the second across the first.
press_keys b; press_button "Ellipse"; press_button "White"; drag_through 60 -160 150 -120 220 -60; expect_heard "Ellipse, 4 of 4" "ellipse"
take_screenshot 92-ellipse 0.3
press_keys d; press_button "Amber"; drag_through -250 60 -220 100 -180 60 -140 110 -100 60; drag_through -200 40 -190 90 -180 140
expect_heard "Nothing chosen" "after a freehand line"
# Select: the arrow by its line, moved; then the other way to a square box.
press_keys s; click_at -58 -45; expect_heard "Arrow, 1 of 6" "a click chooses"
# A key pressed meanwhile waits: else another item would be replaced by this one.
arrow_x=$((MIDDLE_X - 58)); arrow_y=$((MIDDLE_Y - 45))
move_pointer_to $arrow_x $arrow_y; ydotool click 0x40; sleep 0.1; move_pointer_to $arrow_x $((arrow_y + 20)); press_keys -k space; move_pointer_to $arrow_x $((arrow_y + 40)); ydotool click 0x80; sleep 0.6
expect_heard "Arrow, 1 of 6" "Space during a drag"; take_screenshot 93-moved 0.3
press_keys b; press_button "Box"; press_keys -k Return; expect_heard "Box, 7 of 7, 200 × 150 at 300, 225" "box by the keys"
press_keys -k Delete; press_keys h; drag_through -60 150 0 180 60 210; expect_heard "Blurred part, 7 of 7" "a cover among them"
press_done
expect_in_drawing 07 'stroke="#1f5fd0" stroke-width="8"' "blue and large"
expect_in_drawing 07 '>Tack</tspan>' "the text"; expect_in_drawing 07 '<ellipse class="shape"' "the ellipse"
[ "$(saved_drawing 07 | grep -c '<polyline')" = 2 ] || fail "two freehand lines"
[ "$(saved_drawing 07 | grep '<polyline' | head -1 | grep -o '[0-9.]* [0-9.]* ' | wc -l)" -ge 3 ] || fail "a line of several points"
saved_drawing 07 | grep 'class="arrow"' | grep -q 'M 300 225' && fail "the arrow didn't move"
press_keys -k Return; sleep 1.5; take_screenshot 94-viewer 0.3; press_keys -k Escape; sleep 0.5
# Closing while a text is written asks, and keeps it.
open_edit_page; press_keys t; press_keys -k Return; sleep 0.4; press_keys "Sist"; hyprctl dispatch 'hl.dsp.window.close()' >/dev/null; sleep 0.8
expect_heard "Keep your edits?" "closing while writing"; press_button "Keep"; sleep 1
expect_in_drawing 07 '>Sist</tspan>' "the last text"
grep -i 'critical\|panicked\|warning' "$OUT_FOLDER/apertiph.log" | grep -v 'gtk_at_context_set_accessible_role\|gdk_frame_timings' && fail "warnings in the log"
pkill -x apertiph; rm -rf "$TEST_HOME"
echo done
