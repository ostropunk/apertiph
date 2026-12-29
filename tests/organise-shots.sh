#!/bin/sh
# Organising in a running Wayland session, with its own empty home, driven by the keyboard:
#   organise-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Rates, favourites, tags, makes an album, renames, copies, moves and trashes, and checks each in
# the library file and on disk. Needs grim, wtype, ydotool (wtype's keymap loses Shift; ydotool
# types through a real keyboard device), python-gobject; types into the session, so run it in a
# test machine. Lines starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(dirname "$0")
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-2*.png; : >"$OUT_FOLDER/apertiph.log"
# On disk, not in /tmp: GIO can only trash on the same file system as the home.
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data" "$TEST_HOME/cache" "$TEST_HOME/config" "$TEST_HOME/Pictures/2024" "$TEST_HOME/Pictures/2023" "$TEST_HOME/Elsewhere"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
cp "$PICTURE_FOLDER"/01-* "$PICTURE_FOLDER"/02-* "$PICTURE_FOLDER"/03-* "$TEST_HOME/Pictures/2024/"
cp "$PICTURE_FOLDER"/05-* "$PICTURE_FOLDER"/07-* "$TEST_HOME/Pictures/2023/"
# Dates in a known order: 01 newest.
number=1; for picture_file in "$TEST_HOME"/Pictures/2024/01-* "$TEST_HOME"/Pictures/2024/02-* "$TEST_HOME"/Pictures/2024/03-* "$TEST_HOME"/Pictures/2023/*; do
    touch -d "2024-06-$((20 - number)) 12:00" "$picture_file"; number=$((number + 1)); done
LIBRARY_FILE="$TEST_HOME/data/apertiph/library.db"
pkill -x apertiph; sleep 0.5
start_apertiph() {
    LANGUAGE=en XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1
}
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
query_library() { python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in conn.execute(sys.argv[2])))" "$LIBRARY_FILE" "$1"; }
expect_query() { got=$(query_library "$1"); [ "$got" = "$2" ] || fail "$3: got '$got', want '$2'"; }
press_keys() { wtype "$@"; sleep 0.4; }
# Ctrl+Shift+letter through ydotool (Linux key codes: 29 Ctrl, 42 Shift).
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
# Return in the folder dialog (it's the portal's window; wtype's Return doesn't reach it).
press_return_on_device() { ydotool key 28:1 28:0; sleep 1; }
press_ctrl_shift() { case $1 in c) key_code=46;; m) key_code=50;; esac; ydotool key 29:1 42:1 $key_code:1 $key_code:0 42:0 29:0; sleep 0.4; }

start_apertiph; sleep 2
press_keys -k Return; sleep 3                 # add Pictures; the grid takes the focus
press_keys -k Home                            # chooses the first (newest) picture: 01
press_keys -M ctrl 3 -m ctrl;  expect_query "SELECT rating FROM pictures WHERE path LIKE '%/01-%'" 3 "Ctrl+3"
press_keys -M ctrl d -m ctrl;  expect_query "SELECT favourite FROM pictures WHERE path LIKE '%/01-%'" 1 "Ctrl+D"
press_keys -M ctrl t -m ctrl; sleep 0.5; press_keys Cat; press_keys -k Return; take_screenshot 20-tags 0.5; press_keys -k Escape
expect_query "SELECT t.name FROM tags t JOIN picture_tags pt ON pt.tag=t.id JOIN pictures p ON p.id=pt.picture WHERE p.path LIKE '%/01-%'" Cat "tag"
press_keys -M ctrl l -m ctrl; sleep 0.5; press_keys "Best of"; press_keys -k Return
expect_query "SELECT a.name||':'||COUNT(*) FROM albums a JOIN album_pictures ap ON ap.album=a.id" "Best of:1" "new album"
press_keys -M ctrl a -m ctrl; press_keys -M ctrl t -m ctrl; sleep 0.5; press_keys Trip; press_keys -k Return; press_keys -k Escape
expect_query "SELECT COUNT(*) FROM picture_tags pt JOIN tags t ON t.id=pt.tag WHERE t.name='Trip'" 5 "tag on all (Ctrl+A)"
take_screenshot 21-marked 1
python3 "$TESTS_FOLDER/a11y.py" >"$OUT_FOLDER/a11y-organise.txt"
press_keys -M alt 2 -m alt; sleep 0.5; python3 "$TESTS_FOLDER/a11y.py" >>"$OUT_FOLDER/a11y-organise.txt"; press_keys -M alt 1 -m alt; sleep 0.5
for text in "Favourites, 1 picture" "Best of, 1 picture" "Cat, 1 picture" "Trip, 5 pictures" "Ratings" "favourite, 3 stars"; do
    grep -q "$text" "$OUT_FOLDER/a11y-organise.txt" || fail "screen reader doesn't hear '$text'"
done

press_keys -k Home; press_keys -k F2; sleep 0.5; press_keys -M ctrl a -m ctrl; press_keys renamed.jpg; press_keys -k Return; sleep 0.5
[ -f "$TEST_HOME/Pictures/2024/renamed.jpg" ] || fail "F2: no renamed.jpg"
expect_query "SELECT rating||favourite FROM pictures WHERE path LIKE '%/renamed.jpg'" 31 "marks after renaming"

press_keys -k Home; press_keys -k Return; sleep 1.5      # into the viewer
press_keys -M ctrl 5 -m ctrl; press_keys i; take_screenshot 22-viewer-info 1
expect_query "SELECT rating FROM pictures WHERE path LIKE '%/renamed.jpg'" 5 "Ctrl+5 in the viewer"
press_keys -k Delete; sleep 0.5; take_screenshot 23-trash-ask 0.3; press_keys -k Return; sleep 1.5
[ -f "$TEST_HOME/Pictures/2024/renamed.jpg" ] && fail "Delete: still there"
ls "$TEST_HOME/data/Trash/files/" 2>/dev/null | grep -q renamed || fail "Delete: not in the trash"
python3 "$TESTS_FOLDER/a11y.py" | grep -q "frame: '02-" || fail "after the trash, the viewer doesn't show the next picture"
expect_query "SELECT missing_since IS NOT NULL FROM pictures WHERE path LIKE '%/renamed.jpg'" 1 "trashed = missing"
press_keys -k Escape; sleep 0.5

# Copy and move through the folder dialog: Ctrl+L, type the folder, Return to choose it.
press_keys -k Home; press_ctrl_shift c; sleep 1.5; take_screenshot 24-folder-dialog 0.2
press_keys -M ctrl l -m ctrl; press_keys "$TEST_HOME/Elsewhere/"; sleep 0.4; press_return_on_device; press_return_on_device; sleep 0.5
[ -f "$TEST_HOME/Elsewhere/02-plasma-4000x6000.jpg" ] || fail "copy: not in Elsewhere"
[ -f "$TEST_HOME/Pictures/2024/02-plasma-4000x6000.jpg" ] || fail "copy: the original is gone"
press_keys -k Home; press_ctrl_shift m; sleep 1.5
press_keys -M ctrl l -m ctrl; press_keys "$TEST_HOME/Pictures/2023/"; sleep 0.4; press_return_on_device; press_return_on_device; sleep 0.5
[ -f "$TEST_HOME/Pictures/2023/02-plasma-4000x6000.jpg" ] || fail "move: not in 2023"
expect_query "SELECT COUNT(*) FROM pictures WHERE path LIKE '%/2023/02-%' AND missing_since IS NULL" 1 "move: the record follows"
take_screenshot 25-after 1

grep -i -e critical -e warning "$OUT_FOLDER/apertiph.log" | grep -v -i -e vulkan -e vkEnum -e mesa -e radv
pkill -x apertiph
rm -rf "$TEST_HOME"
