#!/bin/sh
# Sub-folders in the grid and albums of a folder with its sub-folders, in a running Wayland
# session with its own empty home:
#   folders-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. Needs grim, wtype and python-gobject; it types into
# the session, so run it in a test machine. Lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; rm -f "$O"/apertiph-4*.png; : >"$O/apertiph.log"
# Not /tmp: a test home on disk, like the other tests.
H=$(mktemp -d ~/apertiph-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
# Pictures holds none of its own. 2024: one, and summer two; 2023: none, only trip/day1 three.
mkdir -p "$H/Pictures/2024/summer" "$H/Pictures/2023/trip/day1"
cp "$P"/01-* "$H/Pictures/2024/"
cp "$P"/03-* "$P"/04-* "$H/Pictures/2024/summer/"
cp "$P"/05-* "$P"/06-* "$P"/07-* "$H/Pictures/2023/trip/day1/"
pkill -x apertiph; sleep 0.5
start() {
    LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1
}
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
tree() { python3 "$T/a11y.py"; }
# Presses KEY until the focus is on a part whose line matches PATTERN (at most 12 times).
focus_to() {
    for i in 1 2 3 4 5 6 7 8 9 10 11 12; do
        python3 "$T/a11y.py" --focus | tail -1 | grep -q "$1" && return 0
        wtype -k "$2"; sleep 0.3
    done
    python3 "$T/a11y.py" --focus | tail -1 | grep -q "$1"
}

start; sleep 2
wtype -k Return; sleep 4                  # Add “Pictures”
wtype -M alt 3 -m alt; sleep 1            # the Folders tab: Pictures, shown first
tree >"$O/a11y-folders.txt"
grep -q "Folder 2023, 3 pictures" "$O/a11y-folders.txt" || fail "grid: no tile 'Folder 2023, 3 pictures'"
grep -q "Folder 2024, 3 pictures" "$O/a11y-folders.txt" || fail "grid: no tile 'Folder 2024, 3 pictures'"
grep -q "2 folders, 0 pictures" "$O/a11y-folders.txt" || fail "title: no '2 folders, 0 pictures'"
shot 40-tiles 1.5

# The Menu key on Pictures in the sidebar: no pictures of its own, so only the album with its
# sub-folders.
# (The sidebar's rows are buttons to a screen reader.)
focus_to "button: 'Pictures'" Tab || fail "sidebar: the focus isn't on Pictures"
wtype -k Menu; sleep 0.8
tree >"$O/a11y-menu.txt"
grep -q "Make Album from Folder and Subfolders" "$O/a11y-menu.txt" || fail "sidebar: no Make Album from Folder and Subfolders"
grep -q "Make Album from Folder…" "$O/a11y-menu.txt" && fail "sidebar: Make Album from Folder on a folder without pictures"
shot 41-menu 0.2
python3 "$T/a11y.py" --press "Make Album from Folder and Subfolders…" || fail "couldn't press Make Album from Folder and Subfolders"
sleep 0.8; wtype -k Return; sleep 1
tree | grep -q "Album “Pictures” made: 6 pictures" || fail "album of the tree: no toast with 6 pictures"
shot 42-album-made 0.2
wtype -M alt 2 -m alt; sleep 1
tree | grep -q "Pictures, 6 pictures" || fail "albums: no album Pictures with 6 pictures"
wtype -M alt 3 -m alt; sleep 4            # back, the toast gone

# A tile opens its folder: 2023 (no pictures of its own) shows trip; trip shows day1, whose
# pictures show.
focus_to "table cell" Tab || fail "Tab didn't reach the grid"
focus_to "Folder 2023" Left || fail "grid: the focus isn't on 2023's tile"
wtype -k Return; sleep 1.5
tree >"$O/a11y-2023.txt"
grep -q "Folder trip, 3 pictures" "$O/a11y-2023.txt" || fail "2023: no tile for trip"
shot 43-in-2023 0.5
# Right click on trip's tile: its folder menu.
focus_to "Folder trip" Home || fail "2023: the focus isn't on trip's tile"
wtype -k Menu; sleep 0.8
tree | grep -q "Make Album from Folder and Subfolders" || fail "tile: no folder menu on the Menu key"
wtype -k Escape; sleep 0.3
wtype -k Return; sleep 1.5                 # into trip
wtype -k Return; sleep 1.5                 # into day1
tree >"$O/a11y-day1.txt"
grep -c "table cell:" "$O/a11y-day1.txt" | grep -qx 3 || fail "day1: not 3 pictures shown"
grep -q "table cell: 'Folder " "$O/a11y-day1.txt" && fail "day1: tiles shown in a folder without sub-folders"
shot 44-day1 1

# 2024 holds a picture and a sub-folder: summer's tile first, then the picture; Select All
# takes only the picture, and Return on it opens the picture, not the folder.
start --folder "$H/Pictures/2024"; sleep 1.5
tree >"$O/a11y-2024.txt"
grep -q "Folder summer, 2 pictures" "$O/a11y-2024.txt" || fail "2024: no tile for summer"
grep -q "1 folder, 1 picture" "$O/a11y-2024.txt" || fail "2024: title not '1 folder, 1 picture'"
shot 45-mixed 1
wtype -M ctrl a -m ctrl; sleep 0.5
python3 "$T/a11y.py" --selected | grep -qx "selected: 1" || fail "2024: Select All didn't choose only the picture"
focus_to "table cell" Tab || fail "2024: Tab didn't reach the grid"
focus_to "01-plasma" Right || fail "2024: the focus isn't on the picture"
wtype -k Return; sleep 1.5
shot 46-opened 0.3
tree | grep -q "01-plasma" || fail "2024: Return on the picture didn't open it"
wtype -k Escape; sleep 0.5
grep -i -e critical -e warning "$O/apertiph.log" | grep -v -i -e vulkan -e vkEnum -e mesa -e radv
pkill -x apertiph
rm -rf "$H"
