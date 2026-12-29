#!/bin/sh
# Sub-folders in the grid and albums of a folder with its sub-folders, in a running Wayland
# session with its own empty home:
#   folders-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. Needs grim, wtype and python-gobject; it types into
# the session, so run it in a test machine. Lines starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(dirname "$0")
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-4*.png; : >"$OUT_FOLDER/apertiph.log"
# The test home is on the disk, not in /tmp.
TEST_HOME=$(mktemp -d ~/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data" "$TEST_HOME/cache" "$TEST_HOME/config"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
# Pictures holds none of its own. 2024: one, and summer two; 2023: none, only trip/day1 three.
mkdir -p "$TEST_HOME/Pictures/2024/summer" "$TEST_HOME/Pictures/2023/trip/day1"
cp "$PICTURE_FOLDER"/01-* "$TEST_HOME/Pictures/2024/"
cp "$PICTURE_FOLDER"/03-* "$PICTURE_FOLDER"/04-* "$TEST_HOME/Pictures/2024/summer/"
cp "$PICTURE_FOLDER"/05-* "$PICTURE_FOLDER"/06-* "$PICTURE_FOLDER"/07-* "$TEST_HOME/Pictures/2023/trip/day1/"
pkill -x apertiph; sleep 0.5
start_apertiph() {
    LANGUAGE=en XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1
}
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
accessibility_tree() { python3 "$TESTS_FOLDER/a11y.py"; }
# press_until_focus_on PATTERN KEY: presses KEY, at most 12 times, until the line of the part with the focus matches PATTERN.
press_until_focus_on() {
    for attempt in 1 2 3 4 5 6 7 8 9 10 11 12; do
        python3 "$TESTS_FOLDER/a11y.py" --focus | tail -1 | grep -q "$1" && return 0
        wtype -k "$2"; sleep 0.3
    done
    python3 "$TESTS_FOLDER/a11y.py" --focus | tail -1 | grep -q "$1"
}

start_apertiph; sleep 2
wtype -k Return; sleep 4                  # Add “Pictures”
wtype -M alt 3 -m alt; sleep 1            # the Folders tab: Pictures, shown first
accessibility_tree >"$OUT_FOLDER/a11y-folders.txt"
grep -q "Folder 2023, 3 pictures" "$OUT_FOLDER/a11y-folders.txt" || fail "grid: no tile 'Folder 2023, 3 pictures'"
grep -q "Folder 2024, 3 pictures" "$OUT_FOLDER/a11y-folders.txt" || fail "grid: no tile 'Folder 2024, 3 pictures'"
grep -q "2 folders, 0 pictures" "$OUT_FOLDER/a11y-folders.txt" || fail "title: no '2 folders, 0 pictures'"
take_screenshot 40-tiles 1.5

# The Menu key on Pictures in the sidebar: no pictures of its own, so only the album with its
# sub-folders.
# (The sidebar's rows are buttons to a screen reader.)
press_until_focus_on "button: 'Pictures'" Tab || fail "sidebar: the focus isn't on Pictures"
wtype -k Menu; sleep 0.8
accessibility_tree >"$OUT_FOLDER/a11y-menu.txt"
grep -q "Make Album from Folder and Subfolders" "$OUT_FOLDER/a11y-menu.txt" || fail "sidebar: no Make Album from Folder and Subfolders"
grep -q "Make Album from Folder…" "$OUT_FOLDER/a11y-menu.txt" && fail "sidebar: Make Album from Folder on a folder without pictures"
take_screenshot 41-menu 0.2
python3 "$TESTS_FOLDER/a11y.py" --press "Make Album from Folder and Subfolders…" || fail "couldn't press Make Album from Folder and Subfolders"
sleep 0.8; wtype -k Return; sleep 1
accessibility_tree | grep -q "Album “Pictures” made: 6 pictures" || fail "album of the tree: no toast with 6 pictures"
take_screenshot 42-album-made 0.2
wtype -M alt 2 -m alt; sleep 1
accessibility_tree | grep -q "Pictures, 6 pictures" || fail "albums: no album Pictures with 6 pictures"
wtype -M alt 3 -m alt; sleep 4            # back, the toast gone

# A tile opens its folder: 2023 (no pictures of its own) shows trip; trip shows day1, whose
# pictures show.
press_until_focus_on "table cell" Tab || fail "Tab didn't reach the grid"
press_until_focus_on "Folder 2023" Left || fail "grid: the focus isn't on 2023's tile"
wtype -k Return; sleep 1.5
accessibility_tree >"$OUT_FOLDER/a11y-2023.txt"
grep -q "Folder trip, 3 pictures" "$OUT_FOLDER/a11y-2023.txt" || fail "2023: no tile for trip"
take_screenshot 43-in-2023 0.5
# The Menu key on trip's tile: its folder menu.
press_until_focus_on "Folder trip" Home || fail "2023: the focus isn't on trip's tile"
wtype -k Menu; sleep 0.8
accessibility_tree | grep -q "Make Album from Folder and Subfolders" || fail "tile: no folder menu on the Menu key"
wtype -k Escape; sleep 0.3
wtype -k Return; sleep 1.5                 # into trip
wtype -k Return; sleep 1.5                 # into day1
accessibility_tree >"$OUT_FOLDER/a11y-day1.txt"
grep -c "table cell:" "$OUT_FOLDER/a11y-day1.txt" | grep -qx 3 || fail "day1: not 3 pictures shown"
grep -q "table cell: 'Folder " "$OUT_FOLDER/a11y-day1.txt" && fail "day1: tiles shown in a folder without sub-folders"
take_screenshot 44-day1 1

# 2024 holds a picture and a sub-folder: summer's tile first, then the picture; Select All
# takes only the picture, and Return on it opens the picture, not the folder.
start_apertiph --folder "$TEST_HOME/Pictures/2024"; sleep 1.5
accessibility_tree >"$OUT_FOLDER/a11y-2024.txt"
grep -q "Folder summer, 2 pictures" "$OUT_FOLDER/a11y-2024.txt" || fail "2024: no tile for summer"
grep -q "1 folder, 1 picture" "$OUT_FOLDER/a11y-2024.txt" || fail "2024: title not '1 folder, 1 picture'"
take_screenshot 45-mixed 1
wtype -M ctrl a -m ctrl; sleep 0.5
python3 "$TESTS_FOLDER/a11y.py" --selected | grep -qx "selected: 1" || fail "2024: Select All didn't choose only the picture"
press_until_focus_on "table cell" Tab || fail "2024: Tab didn't reach the grid"
press_until_focus_on "01-plasma" Right || fail "2024: the focus isn't on the picture"
wtype -k Return; sleep 1.5
take_screenshot 46-opened 0.3
accessibility_tree | grep -q "01-plasma" || fail "2024: Return on the picture didn't open it"
wtype -k Escape; sleep 0.5
grep -i -e critical -e warning "$OUT_FOLDER/apertiph.log" | grep -v -i -e vulkan -e vkEnum -e mesa -e radv
pkill -x apertiph
rm -rf "$TEST_HOME"
