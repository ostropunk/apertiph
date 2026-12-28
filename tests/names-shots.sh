#!/bin/sh
# Names by a pattern in a running Wayland session, with its own empty home: renaming many
# (and Undo), export (smaller, as JPEG) and import from a card (a picture the library has
# already left out; Undo):
#   names-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. Needs grim, wtype, ydotool and python-gobject; it
# types into the session, so run it in a test machine. Lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; rm -f "$O"/apertiph-6*.png; : >"$O/apertiph.log"
# On disk, not in /tmp: GIO can only trash on the same file system as the home.
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config/apertiph" "$H/Pictures/2024" "$H/Pictures/2023" "$H/Out" "$H/card/DCIM/100TEST"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
cp "$P"/01-* "$P"/02-* "$H/Pictures/2024/"
cp "$P"/05-* "$P"/06-* "$P"/07-* "$H/Pictures/2023/"
# On the card: two new ones, and one the library has already.
cp "$P"/03-* "$P"/04-* "$P"/05-* "$H/card/DCIM/100TEST/"
touch -d "2021-03-04 12:00" "$H"/card/DCIM/100TEST/*
# Dates in a known order: 01 newest, 02 oldest (End).
n=1; for f in "$H"/Pictures/2024/01-* "$H"/Pictures/2023/* "$H"/Pictures/2024/02-*; do
    touch -d "2024-06-$((20 - n)) 12:00" "$f"; n=$((n + 1)); done
printf 'export-size = 1280\n' >"$H/config/apertiph/settings.toml"
DB="$H/data/apertiph/library.db"
pkill -x apertiph; sleep 0.5
start() {
    LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1
}
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
sql() { python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in c.execute(sys.argv[2])))" "$DB" "$1"; }
k() { wtype "$@"; sleep 0.4; }
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
# Return in the folder dialog (it's the portal's window; wtype's Return doesn't reach it).
ret() { ydotool key 28:1 28:0; sleep 1; }
# A folder through the portal's dialog: Ctrl+L, the path, Return.
# (One Return: a second would reach Apertiph's dialog and run it.)
folder() {
    python3 "$T/a11y.py" --press "Choose…" || fail "no Choose…"; sleep 1.5
    k -M ctrl l -m ctrl; sleep 0.8; k "$1/"; sleep 0.6; ret
    for i in 1 2 3 4 5 6; do python3 "$T/a11y.py" | grep -q "label: '~/.*${1##*/}'" && break; sleep 0.5; done
}
named() { ls "$@" 2>/dev/null | tr '\n' ' '; }

start; sleep 2
k -k Return; sleep 3                 # add Pictures; the grid takes the focus

# Renaming all five: one pattern, each in its own folder, its ending kept; Undo takes it back.
k -M ctrl a -m ctrl; k -k F2; sleep 1
python3 "$T/a11y.py" | grep -q "Rename 5 Pictures" || fail "rename: no dialog for 5"
k -M ctrl a -m ctrl; k "trip_{n}"; sleep 0.5; shot 60-rename 0.2
python3 "$T/a11y.py" | grep -q "'trip_1\." || fail "rename: the preview doesn't show trip_1"
k -k Return; sleep 1
[ "$(ls "$H"/Pictures/*/trip_* | wc -l)" = 5 ] || fail "rename: $(named "$H"/Pictures/*/)"
ls "$H"/Pictures/2023/ | grep -q 'trip_.\.webp' || fail "rename: the webp lost its ending ($(named "$H/Pictures/2023"))"
[ "$(sql "SELECT COUNT(*) FROM pictures WHERE path LIKE '%/trip\_%' ESCAPE '\\' AND missing_since IS NULL")" = 5 ] \
    || fail "rename: the library doesn't follow"
k -M ctrl z -m ctrl; sleep 1.5
[ "$(ls "$H"/Pictures/*/trip_* 2>/dev/null | wc -l)" = 0 ] && [ -f "$H/Pictures/2024/01-plasma-6000x4000.jpg" ] \
    || fail "rename: Undo didn't put the names back ($(named "$H"/Pictures/*/))"
sleep 4                              # the toasts go

# Export the 4000×6000 picture (the oldest: End): smaller (the setting: 1280), as JPEG, named by the pattern.
k -k End; k -k Menu; sleep 0.5
python3 "$T/a11y.py" --press "Export…" || fail "export: no Export… in the picture menu"
sleep 1; folder "$H/Out"
python3 "$T/a11y.py" --focus | tail -1 | grep -q "Name pattern" || fail "export: the name pattern hasn't the focus ($(python3 "$T/a11y.py" --focus | tail -1))"
k -M ctrl a -m ctrl; k "small-{name}"; sleep 0.5; shot 61-export 0.2
python3 "$T/a11y.py" --press "Export" || fail "export: no Export button"
sleep 3
out=$(ls "$H/Out"); case $out in small-02-plasma-4000x6000.jpg) ;; *) fail "export: '$out'";; esac
file "$H/Out/$out" | grep -q "JPEG image data.*853x1280" || fail "export: not 1280 high JPEG: $(file "$H/Out/$out")"
[ -f "$H/Pictures/2024/02-plasma-4000x6000.jpg" ] || fail "export: the original is gone"
sleep 4

# Import from the card: by year (from the files' date: 2021) and name; 05 the library has.
k -k F10; sleep 0.5
python3 "$T/a11y.py" --press "Import Pictures…" || fail "import: not in ☰"
sleep 1; folder "$H/card"; sleep 2
python3 "$T/a11y.py" | grep -q "2 pictures (1 the library has already, left out)" \
    || fail "import: the count ($(python3 "$T/a11y.py" | grep -i 'pictures' | head -3))"
shot 62-import 0.2
python3 "$T/a11y.py" --press "Import" || fail "import: no Import button"
sleep 3
[ "$(named "$H/Pictures/2021")" = "03-plasma-5000x3800.jpg 04-plasma-1200x800.jpg " ] || fail "import: '$(named "$H/Pictures/2021")'"
[ -f "$H/card/DCIM/100TEST/03-plasma-5000x3800.jpg" ] || fail "import: copying took it off the card"
[ "$(sql "SELECT COUNT(*) FROM pictures WHERE path LIKE '%/2021/%'")" = 2 ] || fail "import: not in the library"
shot 63-imported 0.5
k -M ctrl z -m ctrl; sleep 2
[ -z "$(named "$H/Pictures/2021")" ] || fail "import: Undo left '$(named "$H/Pictures/2021")'"

sleep 4

# The header's Rename… and Export…: only with more than one chosen. (Tab to the grid first:
# the import dialog leaves the focus on the header.)
for i in 1 2 3 4 5 6 7 8; do
    python3 "$T/a11y.py" --focus | tail -1 | grep -q "\.\(jpg\|png\|webp\)" && break
    k -k Tab
done
k -k Home; sleep 0.5
python3 "$T/a11y.py" | grep -q "button: 'Export…'" && fail "buttons: shown with one chosen"
k -M shift -k Right -m shift; sleep 0.6
python3 "$T/a11y.py" | grep -q "button: 'Export…'" || fail "buttons: not shown with two chosen"
shot 64-buttons 0.2
python3 "$T/a11y.py" --press "Rename Files…" || fail "buttons: no Rename Files…"
sleep 1; python3 "$T/a11y.py" | grep -q "Rename 2 Pictures" || fail "buttons: Rename… isn't for the two"
k -k Escape; sleep 0.5

# A folder's pictures renamed from the sidebar's menu: a right click on the folder.
k -M alt 3 -m alt; sleep 1
xy=$(python3 "$T/a11y.py" --where "2023" 2>/dev/null | tail -1)
[ -n "$xy" ] || fail "folder: no 2023 in the sidebar"
hyprctl -q dispatch "hl.dsp.cursor.move({x = ${xy% *}, y = ${xy#* }})"
ydotool mousemove -x 1 -y 0 >/dev/null; sleep 0.3; ydotool click 0xC1 >/dev/null; sleep 0.8
shot 65-folder-menu 0.2
python3 "$T/a11y.py" --press "Rename Pictures…" || fail "folder: no Rename Pictures…"
sleep 1; python3 "$T/a11y.py" | grep -q "Rename 3 Pictures" || fail "folder: the dialog isn't for 2023's 3"
k -M ctrl a -m ctrl; k "y{n}"; k -k Return; sleep 1
[ "$(named "$H/Pictures/2023")" = "y1.jpg y2.webp y3.png " ] || fail "folder: '$(named "$H/Pictures/2023")'"

pkill -x apertiph
rm -rf "$H"
echo "done"
