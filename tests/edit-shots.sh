#!/bin/sh
# The edit page in a running Wayland session, with its own empty home:
#   edit-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Hides parts by keys and by dragging, keeps, undoes, discards, rotates and saves a copy, from the
# grid and the viewer, and checks the library, the files and what a screen reader hears. Needs
# grim, wtype, ydotool, magick, python-gobject, Hyprland; types and points into the session, so run
# it in a test machine. Lines starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(dirname "$0")
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-8*.png; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data" "$TEST_HOME/cache" "$TEST_HOME/config" "$TEST_HOME/Pictures" "$TEST_HOME/Elsewhere"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
cp "$PICTURE_FOLDER"/04-* "$PICTURE_FOLDER"/07-* "$PICTURE_FOLDER"/08-* "$TEST_HOME/Pictures/"; cp "$PICTURE_FOLDER"/05-* "$TEST_HOME/Elsewhere/"
number=1; for picture_file in "$TEST_HOME"/Pictures/*; do touch -d "2024-06-$((20 - number)) 12:00" "$picture_file"; number=$((number + 1)); done
PICTURE=$(ls "$TEST_HOME"/Pictures/04-*); LIBRARY_FILE="$TEST_HOME/data/apertiph/library.db"; checksum_before=$(md5sum <"$PICTURE")
mkdir -p "$TEST_HOME/config/apertiph"; echo "xmp-sidecars = true" >"$TEST_HOME/config/apertiph/settings.toml"
pkill -x apertiph; sleep 0.5
start_apertiph() {
    LANGUAGE=en XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1
}
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
query_library() { python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in conn.execute(sys.argv[2])))" "$LIBRARY_FILE" "$1"; }
expect_equal() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
saved_drawing() { query_library "SELECT svg FROM edits e JOIN pictures p ON p.id=e.picture WHERE p.path LIKE '%/$1-%'"; }
expect_in_drawing() { saved_drawing "$1" | grep -qF "$2" || fail "$3: no '$2' in $(saved_drawing "$1")"; }
press_keys() { wtype "$@"; sleep 0.4; }
expect_heard() { python3 "$TESTS_FOLDER/a11y.py" >"$OUT_FOLDER/a11y-edit.txt"; grep -qF -- "$1" "$OUT_FOLDER/a11y-edit.txt" || fail "$2: a screen reader doesn't hear '$1'"; }
expect_not_heard() { python3 "$TESTS_FOLDER/a11y.py" >"$OUT_FOLDER/a11y-edit.txt"; grep -qF -- "$1" "$OUT_FOLDER/a11y-edit.txt" && fail "$2: '$1' is there"; }
press_button() { python3 "$TESTS_FOLDER/a11y.py" --press "$1" || fail "no '$1' to press"; sleep 0.6; }
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
press_return_on_device() { ydotool key 28:1 28:0; sleep 1; }
move_pointer_to() { hyprctl dispatch "hl.dsp.cursor.move({x = $1, y = $2})" >/dev/null; ydotool mousemove -x 1 -y 0; sleep 0.2; }

start_apertiph; sleep 2
press_keys -k Return; sleep 3; press_keys -k Home                  # the grid: 04 (1200x800)
# From the grid: a cover by the keys. In the middle 300x200 at 450,300; two steps right: 12 each.
press_keys e; sleep 1.5
expect_heard "button: 'Done" "edit page"; expect_not_heard "button: 'Undo" "nothing to undo"
press_keys h; press_keys -k Return; press_keys -k Right; press_keys -k Right; sleep 0.5
take_screenshot 80-edit-blur 0.5
expect_heard "Blurred part, 1 of 1, 300 × 200 at 474, 300" "cover moved"; expect_heard "button: 'Undo" "undo"
press_keys -M ctrl z -m ctrl; sleep 0.4; expect_not_heard "at 474" "one undo for the held key"
press_keys -M ctrl y -m ctrl; press_keys -M ctrl -k Return -m ctrl; sleep 1
expect_in_drawing 04 'x="474"' "Done keeps the cover"
expect_equal "$(md5sum <"$PICTURE")" "$checksum_before" "the file is untouched"
python3 "$TESTS_FOLDER/a11y.py" --focus | grep -q . || fail "no focus after Done"
expect_heard "edited" "the grid"; take_screenshot 81-grid-after 0.5
tr -d '\n' <"$PICTURE.svg" >"$OUT_FOLDER/drawing.txt"; grep -q 'href="04-.*x="474"' "$OUT_FOLDER/drawing.txt" || fail "no drawing next to the picture"

# The viewer shows it; an unfinished change asks.
press_keys -k Return; sleep 2; expect_heard "Edited" "viewer"; take_screenshot 82-viewer-edited 0.3
press_keys e; sleep 1.5; press_keys -k space; press_keys -k Delete; press_keys -k Escape; sleep 0.6
expect_heard "Keep your edits?" "Escape with changes"; take_screenshot 83-asks 0.3
press_button "Discard"; sleep 1; expect_in_drawing 04 'x="474"' "Discard keeps what was kept"
expect_heard "Edited" "back in the viewer"

# Rotating the file turns the cover: 300x200 at 474,300 in 1200x800 is 200x300 at 300,474.
press_keys r; sleep 2.5; expect_in_drawing 04 'x="300" y="474" width="200" height="300"' "rotated"
grep -q 'x="300" y="474"' "$PICTURE.svg" || fail "the drawing next to the picture didn't turn"
press_keys e; sleep 1.5; expect_not_heard "has changed" "edits follow the rotated file"; take_screenshot 84-rotated 0.3
press_keys -k Escape; sleep 0.8
press_keys -M ctrl z -m ctrl; sleep 2.5; expect_in_drawing 04 'x="474" y="300"' "rotated back"

# At once after rotating: the edit page waits for the file.
press_keys r; press_keys e; sleep 2.5; expect_not_heard "has changed" "edit right after rotating"; press_keys -k Escape; sleep 0.6
press_keys -M ctrl z -m ctrl; sleep 2.5

# Remove Edits, and Undo.
press_keys e; sleep 1.5; press_keys -k F10; sleep 0.6; take_screenshot 85-menu 0.2; press_keys -k Down; press_keys -k Return; sleep 0.5
press_keys -M ctrl -k Return -m ctrl; sleep 1; expect_equal "$(saved_drawing 04)" "" "Remove Edits"; [ -e "$PICTURE.svg" ] && fail "the drawing is still next to the picture"
press_keys -M ctrl z -m ctrl; sleep 1; expect_in_drawing 04 'x="474"' "Undo brings the edits back"; [ -e "$PICTURE.svg" ] || fail "Undo brought no drawing back"
press_keys -k Escape; sleep 0.8

# Dragging, on 07 (800x600), solid; the copy has nothing under it.
press_keys -k Right; press_keys e; sleep 1.5; press_button "Solid"
middle=$(python3 "$TESTS_FOLDER/a11y.py" --where "07-circle.png"); middle_x=${middle% *}; middle_y=${middle#* }
move_pointer_to $((middle_x - 80)) $((middle_y - 60)); ydotool click 0x40; sleep 0.2
move_pointer_to $((middle_x)) $((middle_y)); move_pointer_to $((middle_x + 80)) $((middle_y + 60)); ydotool click 0x80; sleep 1
expect_heard "Covered part, 1 of 1" "dragged"; take_screenshot 86-solid 0.3
press_keys -M ctrl s -m ctrl; sleep 2; take_screenshot 87-save 0.3; press_return_on_device; sleep 2
COPY="$TEST_HOME/Pictures/07-circle edited.png"
if [ -f "$COPY" ]; then
    expect_equal "$(magick "$COPY" -format '%[pixel:p{400,300}]' info:)" "srgba(0,0,0,1)" "the copy's middle"
    expect_equal "$(magick identify -format '%wx%h' "$COPY")" 800x600 "the copy's size"
else fail "no copy saved"; fi

# Another request meanwhile asks first; so does closing.
start_apertiph "$TEST_HOME/Elsewhere"/05-*; sleep 1.5; expect_heard "Keep your edits?" "opened from outside"; press_button "Go On Editing"
expect_heard "Covered part, 1 of 1" "still editing"
press_keys q; sleep 0.8; pgrep -x apertiph >/dev/null || fail "q closed Apertiph with unfinished edits"
expect_heard "Keep your edits?" "closing"; press_button "Go On Editing"
start_apertiph "$TEST_HOME/Elsewhere"/05-*; sleep 1.5; press_button "Keep"; sleep 1.5
expect_in_drawing 07 'fill="#000000"' "Keep"; expect_heard "05-plasma" "then the other picture"
# Another program shows the picture with its cover by that file: librsvg's own.
DRAWING=$(ls "$TEST_HOME"/Pictures/07-*.svg); rsvg-convert "$DRAWING" -o "$OUT_FOLDER/drawn.png" || fail "rsvg-convert can't draw $DRAWING"
expect_equal "$(magick "$OUT_FOLDER/drawn.png" -depth 8 -alpha off -format '%[hex:p{400,300}]' info:)" 000000 "the drawing's cover"
expect_equal "$(magick "$OUT_FOLDER/drawn.png" -depth 8 -alpha off -format '%[hex:p{400,120}]' info:)" "$(magick "${DRAWING%.svg}" -depth 8 -alpha off -format '%[hex:p{400,120}]' info:)" "the drawing's picture"

# Outside the library: only a copy.
press_keys e; sleep 1.5; expect_not_heard "button: 'Done" "outside the library"; press_keys h; press_keys -k Return; sleep 0.5
expect_heard "button: 'Save a Copy…" "outside the library"; take_screenshot 88-outside 0.3
press_keys -k Escape; press_keys -k Escape; sleep 0.6; expect_heard "Leave without your edits?" "outside"; press_button "Discard"
press_keys -k Escape; sleep 1

# No Edit for an animated picture.
press_keys -k End; press_keys e; sleep 0.6; expect_heard "Animated pictures can't be edited" "GIF"
# GTK says the first about any page shown again after a screen reader read it (the viewer too).
grep -i 'critical\|panicked' "$OUT_FOLDER/apertiph.log" | grep -v gtk_at_context_set_accessible_role && fail "warnings in the log"
pkill -x apertiph; rm -rf "$TEST_HOME"
echo done
