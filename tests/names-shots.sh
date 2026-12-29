#!/bin/sh
# Names by a pattern in a running Wayland session, with its own empty home: renaming many
# (and Undo), export (smaller, as JPEG) and import from a card (a picture the library has
# already left out; Undo):
#   names-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. Needs grim, wtype, ydotool and python-gobject; it
# types into the session, so run it in a test machine. Lines starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(dirname "$0")
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-6*.png; : >"$OUT_FOLDER/apertiph.log"
# On disk, not in /tmp: GIO can only trash on the same file system as the home.
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data" "$TEST_HOME/cache" "$TEST_HOME/config/apertiph" "$TEST_HOME/Pictures/2024" "$TEST_HOME/Pictures/2023" "$TEST_HOME/Out" "$TEST_HOME/card/DCIM/100TEST"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
cp "$PICTURE_FOLDER"/01-* "$PICTURE_FOLDER"/02-* "$TEST_HOME/Pictures/2024/"
cp "$PICTURE_FOLDER"/05-* "$PICTURE_FOLDER"/06-* "$PICTURE_FOLDER"/07-* "$TEST_HOME/Pictures/2023/"
# On the card: two new ones, and one the library has already.
cp "$PICTURE_FOLDER"/03-* "$PICTURE_FOLDER"/04-* "$PICTURE_FOLDER"/05-* "$TEST_HOME/card/DCIM/100TEST/"
touch -d "2021-03-04 12:00" "$TEST_HOME"/card/DCIM/100TEST/*
# Dates in a known order: 01 newest, 02 oldest (End).
number=1; for picture_file in "$TEST_HOME"/Pictures/2024/01-* "$TEST_HOME"/Pictures/2023/* "$TEST_HOME"/Pictures/2024/02-*; do
    touch -d "2024-06-$((20 - number)) 12:00" "$picture_file"; number=$((number + 1)); done
printf 'export-size = 1280\n' >"$TEST_HOME/config/apertiph/settings.toml"
LIBRARY_FILE="$TEST_HOME/data/apertiph/library.db"
pkill -x apertiph; sleep 0.5
start_apertiph() {
    LANGUAGE=en XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1
}
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
query_library() { python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in conn.execute(sys.argv[2])))" "$LIBRARY_FILE" "$1"; }
press_keys() { wtype "$@"; sleep 0.4; }
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
# Return in the folder dialog (it's the portal's window; wtype's Return doesn't reach it).
press_return_on_device() { ydotool key 28:1 28:0; sleep 1; }
# A folder through the portal's dialog: Ctrl+L, the path, Return.
# (One Return: a second would reach Apertiph's dialog and run it.)
choose_folder_in_dialog() {
    python3 "$TESTS_FOLDER/a11y.py" --press "Choose…" || fail "no Choose…"; sleep 1.5
    press_keys -M ctrl l -m ctrl; sleep 0.8; press_keys "$1/"; sleep 0.6; press_return_on_device
    for attempt in 1 2 3 4 5 6; do python3 "$TESTS_FOLDER/a11y.py" | grep -q "label: '~/.*${1##*/}'" && break; sleep 0.5; done
}
file_names() { ls "$@" 2>/dev/null | tr '\n' ' '; }

start_apertiph; sleep 2
press_keys -k Return; sleep 3                 # add Pictures; the grid takes the focus

# Renaming all five: one pattern, each in its own folder, its ending kept; Undo takes it back.
press_keys -M ctrl a -m ctrl; press_keys -k F2; sleep 1
python3 "$TESTS_FOLDER/a11y.py" | grep -q "Rename 5 Pictures" || fail "rename: no dialog for 5"
press_keys -M ctrl a -m ctrl; press_keys "trip_{n}"; sleep 0.5; take_screenshot 60-rename 0.2
python3 "$TESTS_FOLDER/a11y.py" | grep -q "'trip_1\." || fail "rename: the preview doesn't show trip_1"
press_keys -k Return; sleep 1
[ "$(ls "$TEST_HOME"/Pictures/*/trip_* | wc -l)" = 5 ] || fail "rename: $(file_names "$TEST_HOME"/Pictures/*/)"
ls "$TEST_HOME"/Pictures/2023/ | grep -q 'trip_.\.webp' || fail "rename: the webp lost its ending ($(file_names "$TEST_HOME/Pictures/2023"))"
[ "$(query_library "SELECT COUNT(*) FROM pictures WHERE path LIKE '%/trip\_%' ESCAPE '\\' AND missing_since IS NULL")" = 5 ] \
    || fail "rename: the library doesn't follow"
press_keys -M ctrl z -m ctrl; sleep 1.5
[ "$(ls "$TEST_HOME"/Pictures/*/trip_* 2>/dev/null | wc -l)" = 0 ] && [ -f "$TEST_HOME/Pictures/2024/01-plasma-6000x4000.jpg" ] \
    || fail "rename: Undo didn't put the names back ($(file_names "$TEST_HOME"/Pictures/*/))"
sleep 4                              # the toasts go

# Export the 4000×6000 picture (the oldest: End): smaller (the setting: 1280), as JPEG, named by the pattern.
press_keys -k End; press_keys -k Menu; sleep 0.5
python3 "$TESTS_FOLDER/a11y.py" --press "Export…" || fail "export: no Export… in the picture menu"
sleep 1; choose_folder_in_dialog "$TEST_HOME/Out"
python3 "$TESTS_FOLDER/a11y.py" --focus | tail -1 | grep -q "Name pattern" || fail "export: the name pattern hasn't the focus ($(python3 "$TESTS_FOLDER/a11y.py" --focus | tail -1))"
press_keys -M ctrl a -m ctrl; press_keys "small-{name}"; sleep 0.5; take_screenshot 61-export 0.2
python3 "$TESTS_FOLDER/a11y.py" --press "Export" || fail "export: no Export button"
sleep 3
exported_name=$(ls "$TEST_HOME/Out"); case $exported_name in small-02-plasma-4000x6000.jpg) ;; *) fail "export: '$exported_name'";; esac
file "$TEST_HOME/Out/$exported_name" | grep -q "JPEG image data.*853x1280" || fail "export: not 1280 high JPEG: $(file "$TEST_HOME/Out/$exported_name")"
[ -f "$TEST_HOME/Pictures/2024/02-plasma-4000x6000.jpg" ] || fail "export: the original is gone"
sleep 4

# Import from the card: by year (from the files' date: 2021) and name; 05 the library has.
press_keys -k F10; sleep 0.5
python3 "$TESTS_FOLDER/a11y.py" --press "Import Pictures…" || fail "import: not in ☰"
sleep 1; choose_folder_in_dialog "$TEST_HOME/card"; sleep 2
python3 "$TESTS_FOLDER/a11y.py" | grep -q "2 pictures (1 the library has already, left out)" \
    || fail "import: the count ($(python3 "$TESTS_FOLDER/a11y.py" | grep -i 'pictures' | head -3))"
take_screenshot 62-import 0.2
python3 "$TESTS_FOLDER/a11y.py" --press "Import" || fail "import: no Import button"
sleep 3
[ "$(file_names "$TEST_HOME/Pictures/2021")" = "03-plasma-5000x3800.jpg 04-plasma-1200x800.jpg " ] || fail "import: '$(file_names "$TEST_HOME/Pictures/2021")'"
[ -f "$TEST_HOME/card/DCIM/100TEST/03-plasma-5000x3800.jpg" ] || fail "import: copying took it off the card"
[ "$(query_library "SELECT COUNT(*) FROM pictures WHERE path LIKE '%/2021/%'")" = 2 ] || fail "import: not in the library"
take_screenshot 63-imported 0.5
press_keys -M ctrl z -m ctrl; sleep 2
[ -z "$(file_names "$TEST_HOME/Pictures/2021")" ] || fail "import: Undo left '$(file_names "$TEST_HOME/Pictures/2021")'"

sleep 4

# The header's Rename… and Export…: only with more than one chosen. (Tab to the grid first:
# the import dialog leaves the focus on the header.)
for attempt in 1 2 3 4 5 6 7 8; do
    python3 "$TESTS_FOLDER/a11y.py" --focus | tail -1 | grep -q "\.\(jpg\|png\|webp\)" && break
    press_keys -k Tab
done
press_keys -k Home; sleep 0.5
python3 "$TESTS_FOLDER/a11y.py" | grep -q "button: 'Export…'" && fail "buttons: shown with one chosen"
press_keys -M shift -k Right -m shift; sleep 0.6
python3 "$TESTS_FOLDER/a11y.py" | grep -q "button: 'Export…'" || fail "buttons: not shown with two chosen"
take_screenshot 64-buttons 0.2
python3 "$TESTS_FOLDER/a11y.py" --press "Rename Files…" || fail "buttons: no Rename Files…"
sleep 1; python3 "$TESTS_FOLDER/a11y.py" | grep -q "Rename 2 Pictures" || fail "buttons: Rename… isn't for the two"
press_keys -k Escape; sleep 0.5

# A folder's pictures renamed from the sidebar's menu: a right click on the folder.
press_keys -M alt 3 -m alt; sleep 1
point=$(python3 "$TESTS_FOLDER/a11y.py" --where "2023" 2>/dev/null | tail -1)
[ -n "$point" ] || fail "folder: no 2023 in the sidebar"
hyprctl -q dispatch "hl.dsp.cursor.move({x = ${point% *}, y = ${point#* }})"
ydotool mousemove -x 1 -y 0 >/dev/null; sleep 0.3; ydotool click 0xC1 >/dev/null; sleep 0.8
take_screenshot 65-folder-menu 0.2
python3 "$TESTS_FOLDER/a11y.py" --press "Rename Pictures…" || fail "folder: no Rename Pictures…"
sleep 1; python3 "$TESTS_FOLDER/a11y.py" | grep -q "Rename 3 Pictures" || fail "folder: the dialog isn't for 2023's 3"
press_keys -M ctrl a -m ctrl; press_keys "y{n}"; press_keys -k Return; sleep 1
[ "$(file_names "$TEST_HOME/Pictures/2023")" = "y1.jpg y2.webp y3.png " ] || fail "folder: '$(file_names "$TEST_HOME/Pictures/2023")'"

pkill -x apertiph
rm -rf "$TEST_HOME"
echo "done"
