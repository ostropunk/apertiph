#!/bin/sh
# The library in a running Wayland session, with its own empty home (data, cache, config):
#   library-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. Needs grim, wtype, ydotool and python-gobject; it types into
# the session, so run it in a test machine. Screenshots, the accessibility tree and a log go to
# OUT-FOLDER; lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; rm -f "$O"/apertiph-1*.png; : >"$O/apertiph.log"
H=$(mktemp -d /tmp/apertiph-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config" "$H/Pictures/2024/summer" "$H/Pictures/2023"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
cp "$P"/01-* "$P"/02-* "$H/Pictures/2024/"
cp "$P"/03-* "$P"/04-* "$H/Pictures/2024/summer/"
cp "$P"/05-* "$P"/06-* "$P"/07-* "$P"/08-* "$H/Pictures/2023/"
cp "$P"/09-broken.png "$H/Pictures/"
pkill -x apertiph; sleep 0.5
start() {
    LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1
}
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }

start; shot 10-welcome 2
wtype -k Return            # the welcome page's "Add “Pictures”" has the focus
shot 11-library 4
python3 "$T/a11y.py" >"$O/a11y-library.txt"
grep -q "All Pictures, 9 pictures" "$O/a11y-library.txt" || fail "sidebar: no 'All Pictures, 9 pictures'"
wtype -M alt 3 -m alt; sleep 1               # the Folders tab
python3 "$T/a11y.py" >"$O/a11y-library-folders.txt"
grep -q "2024, 2 pictures" "$O/a11y-library-folders.txt" || fail "Folders tab: no '2024, 2 pictures'"
grep -q "All Pictures" "$O/a11y-library-folders.txt" && fail "Folders tab still lists All Pictures"
shot 11b-folders-tab 0.3
# The folder tree from the keyboard: Right opens 2024 (summer shows), Left closes it, Left again
# goes up to the folder it's in.
summer() { python3 "$T/a11y.py" | grep -c "'summer, 2 pictures'"; }
# (Tab from the grid: the sidebar's header button, again: the sidebar; Down to 2024.)
wtype -k Right; sleep 0.3; wtype -k Tab; sleep 0.3; wtype -k Tab; sleep 0.3
for i in 1 2 3 4 5 6; do
    python3 "$T/a11y.py" --focus | tail -1 | grep -q "'2024" && break
    wtype -k Down; sleep 0.3
done
python3 "$T/a11y.py" --focus | tail -1 | grep -q "'2024" || fail "sidebar: couldn't get to 2024 ($(python3 "$T/a11y.py" --focus | tail -1))"
wtype -k Right; sleep 0.5
[ "$(summer)" = 1 ] || fail "sidebar: Right didn't open 2024"
shot 11c-folder-open 0.3
wtype -k Left; sleep 0.5
[ "$(summer)" = 0 ] || fail "sidebar: Left didn't close 2024"
wtype -k plus; sleep 0.5
[ "$(summer)" = 1 ] || fail "sidebar: + didn't open 2024"
wtype -k Right -k Left; sleep 0.5      # into summer, and Left: back up to 2024 (still open)
python3 "$T/a11y.py" --focus | tail -1 | grep -q "'2024" || fail "sidebar: Left from summer didn't go up to 2024"
wtype -k minus; sleep 0.5
[ "$(summer)" = 0 ] || fail "sidebar: - didn't close 2024"
# The tabs' tooltips say their keys.
xy=$(python3 "$T/a11y.py" --where Albums) && {
    hyprctl -q dispatch "hl.dsp.cursor.move({x = ${xy% *}, y = ${xy#* }})"
    pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
    YDOTOOL_SOCKET=/tmp/ydotool.sock ydotool mousemove -x 1 -y 0 >/dev/null
    shot 11d-tab-tooltip 1.5
}
for i in 1 2 3 4 5 6 7 8; do       # back into the grid
    python3 "$T/a11y.py" --focus | tail -1 | grep -q "table cell" && break
    wtype -k Tab; sleep 0.3
done
wtype -M alt 1 -m alt; sleep 1               # back to Library: All Pictures again
python3 "$T/a11y.py" | grep -q "All Pictures, 9 pictures" || fail "Alt+1: not back on the Library tab"
n=$(ls "$H/cache/thumbnails/large" 2>/dev/null | wc -l)
[ "$n" -ge 6 ] || fail "only $n thumbnails made (want the 6 or more on screen)"
[ -n "$(ls "$H/cache/thumbnails/fail/apertiph-1" 2>/dev/null)" ] || fail "the broken picture isn't remembered as failed"

wtype -k Return; shot 12-viewer 2   # the grid has the focus: opens its first picture
python3 "$T/a11y.py" | grep -q "frame: '.* – Apertiph'" || fail "Return in the grid didn't open the viewer"
wtype -k Escape; shot 13-back 1
python3 "$T/a11y.py" | grep -q "frame: 'Apertiph'" || fail "Escape didn't go back to the library"

# Tab leaves the grid (arrows move in it): out to the sidebar, back in, out to the header bar.
# (Shift through ydotool: wtype loses it.)
focus() { sleep 0.5; python3 "$T/a11y.py" --focus | tail -1; }
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
shift_tab() { ydotool key 42:1 15:1 15:0 42:0; }
wtype -k Right -k Left
f=$(focus); echo "a picture: $f"
echo "$f" | grep -q "table cell" || fail "the arrows didn't move to a picture"
wtype -k Tab
f=$(focus); echo "Tab from a picture: $f"
echo "$f" | grep -q "table cell" && fail "Tab stayed in the grid"
shift_tab
f=$(focus); echo "Shift+Tab back: $f"
echo "$f" | grep -q "table cell" || fail "Shift+Tab didn't go back into the grid"
shift_tab
f=$(focus); echo "Shift+Tab from a picture: $f"
echo "$f" | grep -q "button: .Menu." || fail "Shift+Tab from the grid didn't reach the menu"
wtype -k Tab; focus >/dev/null

# An album from a folder: the Menu key on 2024 in the sidebar, Make Album from Folder, its name
# as offered; then Undo in the toast takes it away.
wtype -M alt 3 -m alt; sleep 1
wtype -k Tab; sleep 0.3; wtype -k Tab; sleep 0.3
for i in 1 2 3 4 5 6; do
    python3 "$T/a11y.py" --focus | tail -1 | grep -q "'2024" && break
    wtype -k Down; sleep 0.3
done
wtype -k Menu; sleep 0.8
python3 "$T/a11y.py" | grep -q "Make Album from Folder" || fail "sidebar: no Make Album from Folder on the Menu key"
python3 "$T/a11y.py" --press "Make Album from Folder…" || fail "sidebar: couldn't press Make Album from Folder"
sleep 0.8; shot 11e-album-name 0.2
wtype -k Return; sleep 1
python3 "$T/a11y.py" | grep -q "Album “2024” made: 2 pictures" || fail "album from folder: no toast"
shot 11f-album-made 0.2
wtype -M alt 2 -m alt; sleep 1
python3 "$T/a11y.py" | grep -q "2024, 2 pictures" || fail "album from folder: no album 2024 with 2 pictures"
python3 "$T/a11y.py" --press "Undo" || fail "album from folder: no Undo"
sleep 1
python3 "$T/a11y.py" | grep -q "'2024, 2 pictures'" && fail "album from folder: Undo left the album"
wtype -M alt 1 -m alt; sleep 4       # the toasts gone
cp "$P"/03-* "$H/Pictures/2024/arrived-while-open.jpg"; shot 14-watched 3
python3 "$T/a11y.py" | grep -q "All Pictures, 10 pictures" || fail "a new picture wasn't noticed"

rm "$H/Pictures/2024/arrived-while-open.jpg"; sleep 2

# A picture whose name lost its ending: found, and the toast's Repair gives it one; Undo takes
# it back.
odd="$H/Pictures/2023/tree.org&utm_content=original"
cp "$P"/05-* "$odd"; sleep 3
python3 "$T/a11y.py" | grep -q "1 picture lacks its file ending" || fail "misnamed: no toast"
shot 14b-misnamed 0.2
python3 "$T/a11y.py" --press "Repair" || fail "misnamed: no Repair"
sleep 1
[ -f "$H/Pictures/2023/tree.jpg" ] && [ ! -e "$odd" ] || fail "misnamed: not repaired ($(ls "$H/Pictures/2023"))"
python3 "$T/a11y.py" --press "Undo" || fail "misnamed: no Undo"
sleep 1
[ -f "$odd" ] && [ ! -e "$H/Pictures/2023/tree.jpg" ] || fail "misnamed: Undo didn't put the name back"
rm -f "$odd"; sleep 5
python3 "$T/a11y.py" | grep -q "All Pictures, 9 pictures" || fail "a removed picture wasn't noticed"

# Sorted by file name (settings.toml, as the ☰ menu's Sort By saves it) after a restart.
mkdir -p "$H/config/apertiph"; printf 'sort = "name"\nsort-reverse = false\n' >"$H/config/apertiph/settings.toml"
pkill -x apertiph; sleep 0.5; start; shot 15-restart 1.2
first=$(python3 "$T/a11y.py" | grep "table cell:" | head -1); echo "sorted by name, first: $first"
echo "$first" | grep -q "01-plasma" || fail "Sort By File Name didn't put 01-… first"
grep "scan in" "$O/apertiph.log" | sed 's/.*apertiph-DEBUG: [0-9:.]* //'
grep -i -e critical -e warning "$O/apertiph.log" | grep -v -i -e vulkan -e vkEnum -e mesa -e radv
pkill -x apertiph
rm -rf "$H"
