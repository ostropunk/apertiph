#!/bin/sh
# The Crop tool, and keys held down, in a running Wayland session, with its own empty home:
#   crop-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. Crops by the pointer and the keys, rotates and exports
# what is cropped, tiles the edit page with large text, and holds Return and Ctrl+Z down. Checks the
# size a screen reader hears, the library, and the pixels on the screen and in the exported files.
# Needs grim, wtype, ydotool, magick, python-gobject, gsettings, Hyprland (screen scale 1); types and
# points into the session and changes its text size for a while, so run it in a test machine. Lines
# starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(dirname "$0")
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-5[0-9]-*.png; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)        # on disk, not in /tmp: GIO couldn't trash there
mkdir -p "$TEST_HOME/data" "$TEST_HOME/cache" "$TEST_HOME/config/apertiph" "$TEST_HOME/Pictures" "$TEST_HOME/Out"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
echo 'export-size = 0' >"$TEST_HOME/config/apertiph/settings.toml"
# In the grid in this order, the newest first.
number=1; for picture_number in 07 04 03 05; do
    cp "$PICTURE_FOLDER/$picture_number"-* "$TEST_HOME/Pictures/"; touch -d "2024-06-$((20 - number)) 12:00" "$TEST_HOME/Pictures/$picture_number"-*; number=$((number + 1)); done
LIBRARY_FILE="$TEST_HOME/data/apertiph/library.db"
checksums_before=$(cd "$TEST_HOME/Pictures" && md5sum -- *)
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
text_size=$(gsettings get org.gnome.desktop.interface text-scaling-factor)
# Whatever happens: no key or button stays down, and the text is as large as it was.
clean_up() {
    ydotool key 28:0 44:0 106:0 29:0; ydotool click 0x80
    gsettings set org.gnome.desktop.interface text-scaling-factor "$text_size"
    pkill -x apertiph; rm -rf "$TEST_HOME"
}
trap clean_up EXIT; trap 'exit 1' INT TERM HUP
pkill -x apertiph; sleep 0.5

start_apertiph() {
    LANGUAGE=en XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1
}
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
expect_equal() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
# expect_near 5 "GOT…" "WANT…" WHAT: checks that each number is at most 5 from the one wanted.
expect_near() {
    echo "$2 / $3" | awk -v most="$1" '{ n = (NF - 1) / 2; bad = n < 1 || $(n + 1) != "/"
        for (i = 1; i <= n; i++) { d = $i - $(n + 1 + i); if (d > most || d < -most) bad = 1 } exit bad }' \
        || fail "$4: got '$2', want '$3' (or $1 from it)"
}
query_library() { python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in conn.execute(sys.argv[2])))" "$LIBRARY_FILE" "$1"; }
saved_drawing() { query_library "SELECT svg FROM edits e JOIN pictures p ON p.id=e.picture WHERE p.path LIKE '%/$1-%'"; }
saved_crop() { saved_drawing "$1" | grep -o 'viewBox="[^"]*"' | head -1; }
rating_of() { query_library "SELECT rating FROM pictures WHERE path LIKE '%/$1-%'"; }
press_keys() { wtype "$@"; sleep 0.4; }
expect_heard() { python3 "$TESTS_FOLDER/a11y.py" >"$OUT_FOLDER/a11y-crop.txt"; grep -qF -- "$1" "$OUT_FOLDER/a11y-crop.txt" || fail "$2: a screen reader doesn't hear '$1'"; }
expect_not_heard() { python3 "$TESTS_FOLDER/a11y.py" >"$OUT_FOLDER/a11y-crop.txt"; grep -qF -- "$1" "$OUT_FOLDER/a11y-crop.txt" && fail "$2: a screen reader hears '$1'"; }
press_button() { python3 "$TESTS_FOLDER/a11y.py" --press "$1" || fail "no '$1' to press"; sleep 0.6; }
focused_part() { python3 "$TESTS_FOLDER/a11y.py" --focus | tail -1; }
# press_until_focus_on KEY PATTERN: presses KEY until the line of the part with the focus matches PATTERN.
press_until_focus_on() {
    for _ in $(seq 30); do focused_part | grep -q "$2" && return; press_keys -k "$1"; done
    fail "$1 doesn't reach '$2' (the focus: $(focused_part))"
}
focus_grid() { press_until_focus_on Tab "'0[0-9]-"; }
# A key held down on a real keyboard, for longer than it takes to repeat (Linux key codes).
hold_key() { ydotool key "$1:1"; sleep 1.5; ydotool key "$1:0"; sleep 0.8; }
# The crop a screen reader hears: width, height, x, y.
heard_crop() { python3 "$TESTS_FOLDER/a11y.py" | sed -n 's/.*Cropped to \([0-9]*\) × \([0-9]*\) at \([0-9]*\), \([0-9]*\).*/\1 \2 \3 \4/p' | head -1; }
# Apertiph's window: x, y, width, height, whether it floats.
window_geometry() {
    hyprctl clients -j | python3 -c 'import json, sys
for window in json.load(sys.stdin):
    if window["class"] == "io.github.ostropunk.Apertiph": print(*window["at"], *window["size"], window["floating"]); break'
}
# 07 is orange behind a dark circle: where its orange shows on the screen, as x y width height. What is
# cropped away is darker, so it doesn't count. (Not what is smaller than 3 pixels.)
orange_area() {
    # shellcheck disable=SC2046
    set -- $(window_geometry)
    grim -g "$1,$2 $3x$4" "$TEST_HOME/window.png"
    # shellcheck disable=SC2046
    set -- "$1" "$2" $(magick "$TEST_HOME/window.png" -alpha off -fuzz 3% -fill black +opaque '#e69875' \
        -fill white -opaque '#e69875' -fuzz 0 -morphology Open Square:3 -trim -format '%X %Y %w %h' info:)
    echo "$(($1 + ${3:-0})) $(($2 + ${4:-0})) ${5:-0} ${6:-0}"
}
move_pointer_to() { hyprctl dispatch "hl.dsp.cursor.move({x = $1, y = $2})" >/dev/null; ydotool mousemove -x 1 -y 0; sleep 0.2; }
# To pixel $1, $2 of 07 (800x600), which is at PX, PY on the screen and PW wide.
move_pointer_to_pixel() { move_pointer_to $((PICTURE_X + $1 * PICTURE_WIDTH / 800)) $((PICTURE_Y + $2 * PICTURE_WIDTH / 800)); }
# Presses at the first of these pixels and drags through the others.
drag_through() { move_pointer_to_pixel "$1" "$2"; shift 2; ydotool click 0x40; sleep 0.2
    while [ $# -gt 1 ]; do move_pointer_to_pixel "$1" "$2"; shift 2; done; ydotool click 0x80; sleep 0.8; }

start_apertiph; sleep 2
press_keys -k Return; sleep 3                             # add Pictures; the grid takes the focus
press_keys -k Home; press_keys -k Return; sleep 1.5                # 07 in the viewer
# shellcheck disable=SC2046
set -- $(orange_area)
expect_near 6 "$(($3 * 3))" "$(($4 * 4))" "the viewer shows all of 07 (4 to 3)"

# 1. By the pointer, then by Return.
press_keys e; sleep 1.5; press_keys c; sleep 0.5
expect_heard "Not cropped, 800 × 600" "Crop in hand"
# shellcheck disable=SC2046
set -- $(orange_area); PICTURE_X=$1; PICTURE_Y=$2; PICTURE_WIDTH=$3
if [ "$PICTURE_WIDTH" -lt 200 ]; then fail "07 isn't found on the screen ($*)"; exit 1; fi
drag_through 100 100 300 200 500 400
expect_near 8 "$(heard_crop)" "400 300 100 100" "dragged out"
drag_through 500 400 550 450 600 500
expect_near 8 "$(heard_crop)" "500 400 100 100" "a corner dragged"
drag_through 300 300 320 310 350 320
expect_near 8 "$(heard_crop)" "500 400 150 120" "the crop dragged"
press_keys -k Delete; expect_heard "Not cropped, 800 × 600" "Delete takes the crop away"
press_keys -k Return; sleep 0.5; expect_heard "Cropped to 400 × 300 at 200, 150" "Return"
expect_near 12 "$(orange_area)" "$((PICTURE_X + PICTURE_WIDTH / 4)) $((PICTURE_Y + PICTURE_WIDTH * 3 / 16)) $((PICTURE_WIDTH / 2)) $((PICTURE_WIDTH * 3 / 8))" "what is cropped away is dark"
take_screenshot 50-crop 0.3

# 2. By the keys: a step is 8 pixels, with Ctrl one. Then in a shape.
press_keys -M shift -k Right -m shift; press_keys -M shift -k Right -m shift; press_keys -M shift -k Down -m shift; sleep 0.4
expect_heard "Cropped to 416 × 308 at 200, 150" "sized by the keys"
press_keys -k Left; press_keys -k Left; press_keys -k Left; press_keys -k Down; sleep 0.4
expect_heard "Cropped to 416 × 308 at 176, 158" "moved by the keys"
press_button "1 to 1"; expect_heard "Cropped to 308 × 308 at 230, 158" "a square"
press_keys c; press_keys -M shift -k Right -m shift; sleep 0.4; expect_heard "Cropped to 316 × 316 at 230, 158" "both sides go along"
press_keys -M ctrl -k Left -m ctrl; sleep 0.4; expect_heard "Cropped to 316 × 316 at 229, 158" "one pixel"
take_screenshot 51-square 0.3

# 3. Kept: the viewer shows only that, and rotating the file takes the crop along.
press_keys -M ctrl -k Return -m ctrl; sleep 1.5
expect_equal "$(saved_crop 07)" 'viewBox="229 158 316 316"' "the crop is kept"
expect_equal "$(cd "$TEST_HOME/Pictures" && md5sum -- *)" "$checksums_before" "the files are untouched"
# shellcheck disable=SC2046
set -- $(orange_area)
[ "$3" -gt 100 ] || fail "nothing of 07 in the viewer ($*)"
expect_near 6 "$3" "$4" "the viewer shows only the square"
take_screenshot 52-viewer 0.3
press_keys r; sleep 2.5; expect_equal "$(saved_crop 07)" 'viewBox="126 229 316 316"' "rotated with its file"
expect_equal "$(magick identify -format '%wx%h' "$TEST_HOME"/Pictures/07-*)" 600x800 "07 is rotated"
press_keys -M ctrl z -m ctrl; sleep 2.5; expect_equal "$(saved_crop 07)" 'viewBox="229 158 316 316"' "rotated back"

# 4. The next picture has no crop, and the shape is Free: a square, or 3 to 2, wouldn't be 612 × 400.
press_keys -k space; sleep 1.5; press_keys e; sleep 1.5; press_keys c
expect_heard "Not cropped, 1200 × 800" "the next picture"
press_keys -k Return; sleep 0.4; press_keys -M shift -k Right -m shift; sleep 0.4
expect_heard "Cropped to 612 × 400 at 300, 200" "the next picture's shape is Free"
take_screenshot 53-next 0.3
press_keys -k Escape; sleep 0.6; press_button "Discard"; sleep 0.8; expect_equal "$(saved_drawing 04)" "" "Discard keeps nothing"
press_keys -k Escape; sleep 1

# 5. Exported: only what is left, in full size and smaller.
focus_grid; press_keys -k Home; press_keys -k Right; press_keys -k Right; press_keys e; sleep 3        # 03: 5000x3800
press_keys c; press_keys -k Return; sleep 0.5; expect_heard "Cropped to 2500 × 1900 at 1250, 950" "03"
press_keys -M ctrl -k Return -m ctrl; sleep 1.5; expect_equal "$(saved_crop 03)" 'viewBox="1250 950 2500 1900"' "03's crop is kept"
focus_grid; press_keys -k Home; press_keys -k Menu; sleep 0.5; press_button "Export…"; sleep 0.5
press_button "Choose…"; sleep 1
press_keys -M ctrl l -m ctrl; sleep 0.8; press_keys "$TEST_HOME/Out/"; sleep 0.6; ydotool key 28:1 28:0; sleep 1       # the portal's window
for _ in 1 2 3 4 5 6; do python3 "$TESTS_FOLDER/a11y.py" | grep -q "label: '~/.*Out'" && break; sleep 0.5; done
take_screenshot 54-export 0.2; press_button "Export"; sleep 3
EXPORTED="$TEST_HOME/Out/07-circle.png"
if [ -f "$EXPORTED" ]; then
    expect_equal "$(magick identify -format '%wx%h' "$EXPORTED")" 316x316 "07 exported: its size"
    # The circle's middle is at 400, 300 of the whole, and its edge 200 from there.
    difference=$(magick -size 316x316 xc:'#e69875' -fill '#2d353b' -draw 'circle 171,142 171,-58' "$TEST_HOME/want.png"
        magick compare -metric RMSE "$TEST_HOME/want.png" "$EXPORTED" null: 2>&1 | sed 's/.*(\(.*\)).*/\1/')
    echo "$difference" | awk '!/^[0-9.e-]+$/ || $1 > 0.02 { exit 1 }' || fail "07 exported: not the part that was kept ($difference)"
else fail "07 isn't exported: '$(ls "$TEST_HOME/Out")'"; fi
sed -i 's/^export-size.*/export-size = 1280/' "$TEST_HOME/config/apertiph/settings.toml"
grep -q '^export-size = 1280' "$TEST_HOME/config/apertiph/settings.toml" || fail "the smaller size isn't set"
sleep 3; focus_grid; press_keys -k Home; press_keys -k Right; press_keys -k Right; press_keys -k Menu; sleep 0.5; press_button "Export…"; sleep 0.5
press_button "Export"; sleep 5
EXPORTED=$(ls "$TEST_HOME"/Out/03-*.jpg 2>/dev/null)
if [ -f "$EXPORTED" ]; then
    exported_size=$(magick identify -format '%wx%h' "$EXPORTED")
    case $exported_size in 1280x972|1280x973) ;; *) fail "03 exported: $exported_size, not 1280 wide";; esac
    # How much it differs from this part of the original; and from the whole, to show that the measure can tell.
    difference_from_original() { magick "$TEST_HOME"/Pictures/03-* $1 +repage -resize "$exported_size!" "$TEST_HOME/want.png"
        magick compare -metric RMSE "$TEST_HOME/want.png" "$EXPORTED" null: 2>&1 | sed 's/.*(\(.*\)).*/\1/'; }
    difference_from_part=$(difference_from_original "-crop 2500x1900+1250+950"); difference_from_whole=$(difference_from_original "")
    echo "$difference_from_part $difference_from_whole" | awk '!/^[0-9.e-]+ [0-9.e-]+$/ || $1 > 0.025 || $2 < 0.05 { exit 1 }' \
        || fail "03 exported: not the part that was kept ($difference_from_part from it, $difference_from_whole from the whole picture)"
else fail "03 isn't exported: '$(ls "$TEST_HOME/Out")'"; fi
expect_equal "$(cd "$TEST_HOME/Pictures" && md5sum -- 03-*)" "$(echo "$checksums_before" | grep ' 03-')" "03's file is untouched"
sleep 3

# Keys held down. First checks that keys repeat here at all: if they don't, the checks after it prove nothing.
focus_grid; press_keys -k Home; hold_key 106; focused_part | grep -q "'0[35]-" || fail "Right held goes only to $(focused_part): do keys repeat here?"
press_keys -k Home; for stars in 1 2 3 4; do press_keys -M ctrl $stars -m ctrl; done; expect_equal "$(rating_of 07)" 4 "rated"
ydotool key 29:1; hold_key 44; ydotool key 29:0; sleep 0.5
expect_equal "$(rating_of 07)" 3 "Ctrl+Z held takes one step back"
press_keys -M ctrl z -m ctrl; sleep 0.5; expect_equal "$(rating_of 07)" 2 "Ctrl+Z again"
# Return held on Move File to Trash: the question comes up, and stays.
TRASHED_PICTURE=$(ls "$TEST_HOME"/Pictures/05-*)
press_keys -k End; press_keys -k Menu; sleep 0.5; press_until_focus_on Down "'Move File to Trash'"; hold_key 28
[ -f "$TRASHED_PICTURE" ] || fail "Return held answered the question: 05 is in the trash"
expect_heard "to the trash?" "the question stays"; take_screenshot 55-question 0.2
ydotool key 28:1 28:0; sleep 1.5
[ -f "$TRASHED_PICTURE" ] && fail "Return pressed again doesn't answer the question"
expect_not_heard "to the trash?" "the question is answered"
expect_equal "$(ls "$TEST_HOME"/Pictures/0[347]-* | wc -l)" 3 "only 05 is in the trash"

# 6. Text twice as large, in a narrow window and a wide one: Cancel and Done have a line of their own
# in the narrow one, and the focus stays on Cancel.
check_cancel_line() { # how far below ☰ Cancel is
    cancel_middle=$(python3 "$TESTS_FOLDER/a11y.py" --where "Cancel"); menu_middle=$(python3 "$TESTS_FOLDER/a11y.py" --where "Menu")
    [ -n "$cancel_middle" ] && [ -n "$menu_middle" ] || { fail "$1: no Cancel or no ☰"; return; }
    pixels_below=$((${cancel_middle#* } - ${menu_middle#* }))
    if [ "$1" = narrow ]; then [ "$pixels_below" -gt 20 ]; else [ "$pixels_below" -gt -15 ] && [ "$pixels_below" -lt 15 ]; fi \
        || fail "$1: Cancel is $pixels_below pixels below ☰"
}
toggle_floating() { hyprctl dispatch 'hl.dsp.window.float({ action = "toggle" })' >/dev/null; sleep 0.5; }
make_window_narrow() {
    toggle_floating; hyprctl dispatch 'hl.dsp.window.resize({ x = 440, y = 700 })' >/dev/null; sleep 1.5
    # shellcheck disable=SC2046
    set -- $(window_geometry); expect_equal "$3 $5" "440 True" "the narrow window"
}
make_window_tiled() {
    toggle_floating; sleep 1
    # shellcheck disable=SC2046
    set -- $(window_geometry)
    [ "$5" = False ] && [ "$3" -gt 860 ] || fail "the tiled window isn't wide: $*"
}
gsettings set org.gnome.desktop.interface text-scaling-factor 2.0; sleep 1
focus_grid; press_keys -k Home; press_keys e; sleep 1.5; press_keys c
check_cancel_line wide
make_window_narrow; check_cancel_line narrow; expect_heard "button: 'Done'" "narrow"; take_screenshot 56-narrow 0.3
press_until_focus_on Tab "'Cancel'"
make_window_tiled; check_cancel_line wide; focused_part | grep -q "'Cancel'" || fail "tiled: the focus is on $(focused_part)"
take_screenshot 57-tiled 0.3
make_window_narrow; check_cancel_line narrow; focused_part | grep -q "'Cancel'" || fail "narrow again: the focus is on $(focused_part)"
press_keys -k Return; sleep 1; expect_not_heard "button: 'Done'" "Cancel leaves"
expect_equal "$(saved_crop 07)" 'viewBox="229 158 316 316"' "Cancel changes nothing"

# GTK says this about any page shown again after a screen reader read it.
grep -i 'critical\|panicked' "$OUT_FOLDER/apertiph.log" | grep -v gtk_at_context_set_accessible_role && fail "warnings in the log"
echo done
