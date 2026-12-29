#!/bin/sh
# Turning files in a running Wayland session, with its own home, driven by the keyboard:
#   turn-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Turns pictures in the grid and the viewer, undoes, and checks the files on disk (their size and
# orientation tag, with ImageMagick); checks the Open items moved into the ☰ menus. Needs grim,
# wtype, ydotool, magick, python-gobject; types into the session, so run it in a test machine.
# Lines starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(dirname "$0")
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-3*.png; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data" "$TEST_HOME/cache" "$TEST_HOME/config" "$TEST_HOME/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
cp "$PICTURE_FOLDER"/01-* "$PICTURE_FOLDER"/04-* "$PICTURE_FOLDER"/06-* "$PICTURE_FOLDER"/07-* "$PICTURE_FOLDER"/08-* "$TEST_HOME/Pictures/"
# Dates in a known order: 01 newest.
number=1; for picture_file in "$TEST_HOME"/Pictures/*; do touch -d "2024-06-$((20 - number)) 12:00" "$picture_file"; number=$((number + 1)); done
PICTURE_01=$(ls "$TEST_HOME"/Pictures/01-*); PICTURE_04=$(ls "$TEST_HOME"/Pictures/04-*); PICTURE_06=$(ls "$TEST_HOME"/Pictures/06-*)
PICTURE_07=$(ls "$TEST_HOME"/Pictures/07-*); GIF_PICTURE=$(ls "$TEST_HOME"/Pictures/08-*)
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
press_shift_r() { ydotool key 42:1 19:1 19:0 42:0; sleep 0.4; }   # wtype's keymap loses Shift
picture_size() { magick identify -format '%wx%h' "$1[0]"; }
orientation() { magick identify -format '%[orientation]' "$1[0]"; }
expect_equal() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
gif_checksum=$(md5sum <"$GIF_PICTURE")

start_apertiph; sleep 2
press_keys -k Return; sleep 3                       # add Pictures; the grid takes the focus
press_keys -k Home                                  # 01 (6000x4000)
press_keys r; sleep 2
expect_equal "$(picture_size "$PICTURE_01")" 4000x6000 "grid r: 01 turned right"
case $(orientation "$PICTURE_01") in TopLeft|Undefined) ;; *) fail "grid r: orientation not normal after";; esac
take_screenshot 30-grid-turned 0.5
press_keys -M ctrl z -m ctrl; sleep 2
expect_equal "$(picture_size "$PICTURE_01")" 6000x4000 "Ctrl+z: 01 back"

press_keys -M ctrl a -m ctrl; press_shift_r; sleep 4      # all to the left
expect_equal "$(picture_size "$PICTURE_01")" 4000x6000 "Shift+r all: 01"
expect_equal "$(picture_size "$PICTURE_04")" 800x1200 "Shift+r all: 04"
expect_equal "$(picture_size "$PICTURE_07")" 600x800 "Shift+r all: 07 (PNG)"
expect_equal "$(orientation "$PICTURE_06")" LeftBottom "Shift+r all: 06 (lossy WebP, tag)"
expect_equal "$(picture_size "$PICTURE_06")" 1600x1000 "Shift+r all: 06 pixels untouched"
expect_equal "$(md5sum <"$GIF_PICTURE")" "$gif_checksum" "Shift+r all: the GIF untouched"
take_screenshot 31-grid-all-left 0.3
press_keys -M ctrl z -m ctrl; sleep 4
expect_equal "$(picture_size "$PICTURE_01")" 6000x4000 "undo all: 01"
expect_equal "$(picture_size "$PICTURE_07")" 800x600 "undo all: 07"
expect_equal "$(orientation "$PICTURE_06")" TopLeft "undo all: 06"
take_screenshot 32-grid-back 1

# The viewer: three quick turns make one write; moving on writes at once.
press_keys -k Home; press_keys -k Return; sleep 2
press_keys r; press_keys r; press_keys r; sleep 0.3
expect_equal "$(picture_size "$PICTURE_01")" 6000x4000 "viewer: not written while the keys go on"
sleep 2
expect_equal "$(picture_size "$PICTURE_01")" 4000x6000 "viewer r r r: 01 turned left in the end"
take_screenshot 33-viewer-turned 0.3
press_keys -k space; sleep 1.5                      # 04
press_keys r; press_keys -k space; sleep 2                   # moving on writes it
expect_equal "$(picture_size "$PICTURE_04")" 800x1200 "viewer: r then next turned 04"
press_keys -k BackSpace; sleep 1.5
take_screenshot 34-viewer-back-to-04 0.5
python3 "$TESTS_FOLDER/a11y.py" >"$OUT_FOLDER/a11y-turn-viewer.txt"
grep -q "button 'Open picture'" "$OUT_FOLDER/a11y-turn-viewer.txt" && fail "viewer header still has an Open button"
press_keys -k F10; sleep 0.8; take_screenshot 35-viewer-menu 0.3
python3 "$TESTS_FOLDER/a11y.py" >"$OUT_FOLDER/a11y-turn-menu.txt"
grep -q "Open Picture" "$OUT_FOLDER/a11y-turn-menu.txt" || fail "the viewer's ☰ has no Open Picture…"
press_keys -k Escape; press_keys -k Escape; sleep 1
press_keys -k F10; sleep 0.8; take_screenshot 36-grid-menu 0.3
python3 "$TESTS_FOLDER/a11y.py" >"$OUT_FOLDER/a11y-turn-grid-menu.txt"
grep -q "Open Folder" "$OUT_FOLDER/a11y-turn-grid-menu.txt" || fail "the grid's ☰ has no Open Folder…"
press_keys -k Escape
grep -i 'critical\|panicked' "$OUT_FOLDER/apertiph.log" && fail "warnings in the log"
pkill -x apertiph; rm -rf "$TEST_HOME"
echo done
