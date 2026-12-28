#!/bin/sh
# Organising in a running Wayland session, with its own empty home, driven by the keyboard:
#   organise-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Rates, favourites, tags, makes an album, renames, copies, moves and trashes, and checks each in
# the library file and on disk. Needs grim, wtype, ydotool (wtype's keymap loses Shift; ydotool
# types through a real keyboard device), python-gobject; types into the session, so run it in a
# test machine. Lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; rm -f "$O"/apertiph-2*.png; : >"$O/apertiph.log"
# On disk, not in /tmp: GIO can only trash on the same file system as the home.
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config" "$H/Pictures/2024" "$H/Pictures/2023" "$H/Elsewhere"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
cp "$P"/01-* "$P"/02-* "$P"/03-* "$H/Pictures/2024/"
cp "$P"/05-* "$P"/07-* "$H/Pictures/2023/"
# Dates in a known order: 01 newest.
n=1; for f in "$H"/Pictures/2024/01-* "$H"/Pictures/2024/02-* "$H"/Pictures/2024/03-* "$H"/Pictures/2023/*; do
    touch -d "2024-06-$((20 - n)) 12:00" "$f"; n=$((n + 1)); done
DB="$H/data/apertiph/library.db"
pkill -x apertiph; sleep 0.5
start() {
    LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1
}
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
sql() { python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in c.execute(sys.argv[2])))" "$DB" "$1"; }
want() { got=$(sql "$1"); [ "$got" = "$2" ] || fail "$3: got '$got', want '$2'"; }
k() { wtype "$@"; sleep 0.4; }
# Ctrl+Shift+letter through ydotool (Linux key codes: 29 Ctrl, 42 Shift).
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
# Return in the folder dialog (it's the portal's window; wtype's Return doesn't reach it).
ret() { ydotool key 28:1 28:0; sleep 1; }
cs() { case $1 in c) c=46;; m) c=50;; esac; ydotool key 29:1 42:1 $c:1 $c:0 42:0 29:0; sleep 0.4; }

start; sleep 2
k -k Return; sleep 3                 # add Pictures; the grid takes the focus
k -k Home                            # chooses the first (newest) picture: 01
k -M ctrl 3 -m ctrl;  want "SELECT rating FROM pictures WHERE path LIKE '%/01-%'" 3 "Ctrl+3"
k -M ctrl d -m ctrl;  want "SELECT favourite FROM pictures WHERE path LIKE '%/01-%'" 1 "Ctrl+D"
k -M ctrl t -m ctrl; sleep 0.5; k Cat; k -k Return; shot 20-tags 0.5; k -k Escape
want "SELECT t.name FROM tags t JOIN picture_tags pt ON pt.tag=t.id JOIN pictures p ON p.id=pt.picture WHERE p.path LIKE '%/01-%'" Cat "tag"
k -M ctrl l -m ctrl; sleep 0.5; k "Best of"; k -k Return
want "SELECT a.name||':'||COUNT(*) FROM albums a JOIN album_pictures ap ON ap.album=a.id" "Best of:1" "new album"
k -M ctrl a -m ctrl; k -M ctrl t -m ctrl; sleep 0.5; k Trip; k -k Return; k -k Escape
want "SELECT COUNT(*) FROM picture_tags pt JOIN tags t ON t.id=pt.tag WHERE t.name='Trip'" 5 "tag on all (Ctrl+A)"
shot 21-marked 1
python3 "$T/a11y.py" >"$O/a11y-organise.txt"
k -M alt 2 -m alt; sleep 0.5; python3 "$T/a11y.py" >>"$O/a11y-organise.txt"; k -M alt 1 -m alt; sleep 0.5
for w in "Favourites, 1 picture" "Best of, 1 picture" "Cat, 1 picture" "Trip, 5 pictures" "Ratings" "favourite, 3 stars"; do
    grep -q "$w" "$O/a11y-organise.txt" || fail "screen reader doesn't hear '$w'"
done

k -k Home; k -k F2; sleep 0.5; k -M ctrl a -m ctrl; k renamed.jpg; k -k Return; sleep 0.5
[ -f "$H/Pictures/2024/renamed.jpg" ] || fail "F2: no renamed.jpg"
want "SELECT rating||favourite FROM pictures WHERE path LIKE '%/renamed.jpg'" 31 "marks after renaming"

k -k Home; k -k Return; sleep 1.5      # into the viewer
k -M ctrl 5 -m ctrl; k i; shot 22-viewer-info 1
want "SELECT rating FROM pictures WHERE path LIKE '%/renamed.jpg'" 5 "Ctrl+5 in the viewer"
k -k Delete; sleep 0.5; shot 23-trash-ask 0.3; k -k Return; sleep 1.5
[ -f "$H/Pictures/2024/renamed.jpg" ] && fail "Delete: still there"
ls "$H/data/Trash/files/" 2>/dev/null | grep -q renamed || fail "Delete: not in the trash"
python3 "$T/a11y.py" | grep -q "frame: '02-" || fail "after the trash, the viewer doesn't show the next picture"
want "SELECT missing_since IS NOT NULL FROM pictures WHERE path LIKE '%/renamed.jpg'" 1 "trashed = missing"
k -k Escape; sleep 0.5

# Copy and move through the folder dialog: Ctrl+L, type the folder, Return to choose it.
k -k Home; cs c; sleep 1.5; shot 24-folder-dialog 0.2
k -M ctrl l -m ctrl; k "$H/Elsewhere/"; sleep 0.4; ret; ret; sleep 0.5
[ -f "$H/Elsewhere/02-plasma-4000x6000.jpg" ] || fail "copy: not in Elsewhere"
[ -f "$H/Pictures/2024/02-plasma-4000x6000.jpg" ] || fail "copy: the original is gone"
k -k Home; cs m; sleep 1.5
k -M ctrl l -m ctrl; k "$H/Pictures/2023/"; sleep 0.4; ret; ret; sleep 0.5
[ -f "$H/Pictures/2023/02-plasma-4000x6000.jpg" ] || fail "move: not in 2023"
want "SELECT COUNT(*) FROM pictures WHERE path LIKE '%/2023/02-%' AND missing_since IS NULL" 1 "move: the record follows"
shot 25-after 1

grep -i -e critical -e warning "$O/apertiph.log" | grep -v -i -e vulkan -e vkEnum -e mesa -e radv
pkill -x apertiph
rm -rf "$H"
