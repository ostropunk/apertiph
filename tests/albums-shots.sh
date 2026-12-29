#!/bin/sh
# Albums that point to pictures anywhere, and a damaged library, in a running Wayland session with its
# own empty home:
#   albums-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. A picture outside the library's folders, one that goes
# missing and is pointed out with Find File…, one that won't last where it is, the question before the
# trash, and going back to a backup; each question also in a narrow window with text twice as large.
# Checks what a screen reader hears, the library, and that no file is touched. Needs grim, wtype,
# ydotool, python-gobject, gsettings, Hyprland; types into the session and changes its text size for a
# while, so run it in a test machine. Lines starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(dirname "$0")
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-6*.png; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data/apertiph" "$TEST_HOME/cache/viewer" "$TEST_HOME/config" "$TEST_HOME/Pictures" "$TEST_HOME/Elsewhere"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
cp "$PICTURE_FOLDER"/01-* "$PICTURE_FOLDER"/03-* "$TEST_HOME/Pictures/"; cp "$PICTURE_FOLDER"/04-* "$TEST_HOME/Elsewhere/boat.jpg"; cp "$PICTURE_FOLDER"/07-* "$TEST_HOME/Elsewhere/circle.png"
cp "$PICTURE_FOLDER"/05-* "$TEST_HOME/Elsewhere/other.jpg"; cp "$PICTURE_FOLDER"/02-* "$TEST_HOME/cache/viewer/temporary.jpg"
LIBRARY_FILE="$TEST_HOME/data/apertiph/library.db"
export LANGUAGE=${LANGUAGE:-en} XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph
export YDOTOOL_SOCKET=/tmp/ydotool.sock
trap 'gsettings set org.gnome.desktop.interface text-scaling-factor 1.0' EXIT
pkill -x apertiph; sleep 0.5
start_apertiph() { setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1; }
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
query_library() { python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in conn.execute(sys.argv[2])))" "$LIBRARY_FILE" "$1"; }
expect_equal() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
press_keys() { wtype "$@"; sleep 0.4; }
accessibility_tree() { python3 "$TESTS_FOLDER/a11y.py" 2>/dev/null; }
expect_heard() { accessibility_tree >"$OUT_FOLDER/a11y-$3.txt"; grep -qF -- "$1" "$OUT_FOLDER/a11y-$3.txt" || fail "$2: a screen reader doesn't hear '$1'"; }
press_button() { python3 "$TESTS_FOLDER/a11y.py" --press "$1" || fail "no '$1' to press"; sleep 0.6; }
focused_part() { python3 "$TESTS_FOLDER/a11y.py" --focus | tail -1; }
press_until_focus_on() {
    for _ in $(seq 40); do focused_part | grep -q "$2" && return; press_keys -k "$1"; done
    fail "$1 doesn't reach '$2' (the focus: $(focused_part))"
}
file_checksums() { find "$TEST_HOME/Pictures" "$TEST_HOME/Elsewhere" "$TEST_HOME/cache/viewer" -type f -exec md5sum {} + | sort -k2; }
toggle_floating() { hyprctl dispatch 'hl.dsp.window.float({ action = "toggle" })' >/dev/null; sleep 0.6; }
make_narrow_with_large_text() {
    gsettings set org.gnome.desktop.interface text-scaling-factor 2.0
    toggle_floating; hyprctl dispatch 'hl.dsp.window.resize({ x = 440, y = 740 })' >/dev/null; sleep 1.5
}
restore_window() { gsettings set org.gnome.desktop.interface text-scaling-factor 1.0; toggle_floating; sleep 1; }

python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); conn.execute('CREATE TABLE roots (path TEXT PRIMARY KEY)'); conn.execute('INSERT INTO roots VALUES (?)', (sys.argv[2],)); conn.commit()" "$LIBRARY_FILE" "$TEST_HOME/Pictures"
checksums_before=$(file_checksums)
"$PROGRAM" add-to-album Trip "$TEST_HOME"/Pictures/* "$TEST_HOME/Elsewhere/boat.jpg" "$TEST_HOME/Elsewhere/circle.png" >/dev/null || fail "add-to-album"
"$PROGRAM" add-to-album Second "$TEST_HOME/Elsewhere/boat.jpg" >/dev/null || fail "add-to-album, the second"
start_apertiph --album Trip; sleep 4
take_screenshot 60-album-with-pictures-outside 0.3
expect_heard "boat.jpg, 2" "an album" album
expect_heard "outside the library" "a picture outside" album

# Gone by another program: it stays, as missing.
mv "$TEST_HOME/Elsewhere/circle.png" "$TEST_HOME/cache/viewer/away.png"; sleep 3
expect_heard "missing" "a missing picture" missing
press_until_focus_on Tab "'0[0-9]-\|jpg\|png"; press_keys -k Home; press_until_focus_on Right "circle.png"
take_screenshot 61-missing-picture 0.3
echo "the missing picture: $(focused_part)"
press_keys -k Return; sleep 1; expect_heard "Find File…" "opening a missing picture" missing-toast; take_screenshot 62-missing-told 0.2
press_keys -k Menu; sleep 0.6; take_screenshot 63-missing-menu 0.2
accessibility_tree | grep -q "Rotate Right" && fail "a missing picture is offered to be rotated"
press_keys -k Escape
# Pointed out, in GTK's own file dialog.
focused_part | grep -q "circle.png" || fail "after its menu, the focus is on $(focused_part)"
press_keys -k Menu; sleep 0.6; press_keys -k Return; sleep 2; take_screenshot 64-find-file 0.2
press_keys -M ctrl l -m ctrl; press_keys "$TEST_HOME/Elsewhere/other.jpg"; sleep 0.4; ydotool key 28:1 28:0; sleep 2.5
focused_part | grep -q "table cell" || fail "after Find File, the focus is on $(focused_part)"
expect_equal "$(query_library "SELECT COUNT(*) FROM album_pictures ap JOIN pictures p ON p.id = ap.picture WHERE p.path LIKE '%/other.jpg'")" 1 "Find File"
press_keys -M ctrl z -m ctrl; sleep 1
expect_equal "$(query_library "SELECT COUNT(*) FROM album_pictures ap JOIN pictures p ON p.id = ap.picture WHERE p.path LIKE '%/other.jpg'")" 0 "Find File, undone"
mv "$TEST_HOME/cache/viewer/away.png" "$TEST_HOME/Elsewhere/circle.png"; sleep 3
expect_equal "$(query_library "SELECT COUNT(*) FROM pictures WHERE missing_since IS NOT NULL")" 0 "the file is back"

# One in a folder for temporary files.
( "$PROGRAM" add-to-album Trip "$TEST_HOME/cache/viewer/temporary.jpg" >/dev/null 2>&1 ) & sleep 2
expect_heard "won't last" "a temporary picture" temporary; take_screenshot 65-temporary 0.2
make_narrow_with_large_text; take_screenshot 66-temporary-narrow-large 0.3; press_keys -k Escape; sleep 1; restore_window

# The question before the trash: in how many albums.
press_until_focus_on Tab "jpg\|png"; press_keys -k Home; press_until_focus_on Right "boat.jpg"; press_keys -k Delete; sleep 1
expect_heard "in 2 albums" "the trash" trash; take_screenshot 67-trash-in-albums 0.2
make_narrow_with_large_text; take_screenshot 68-trash-narrow-large 0.3; press_keys -k Escape; sleep 1
# The album dialog.
press_keys -M ctrl l -m ctrl; sleep 1; take_screenshot 69-album-dialog-narrow-large 0.3; press_keys -k Escape; sleep 0.5; restore_window
expect_equal "$(file_checksums)" "$checksums_before" "every file is where it was"

# The library damaged: said at the start, and the backup taken.
pkill -x apertiph; sleep 1
expect_equal "$(find "$TEST_HOME/data/apertiph/backups" -name 'library-*.db' | wc -l)" 1 "the day's backup"
query_library "PRAGMA wal_checkpoint(TRUNCATE)" >/dev/null
head -c 6000 /dev/zero | tr '\0' x | dd of="$LIBRARY_FILE" conv=notrunc 2>/dev/null
start_apertiph; sleep 3; expect_heard "The Library Is Damaged" "a damaged library" damaged; take_screenshot 6a-damaged-library 0.2
make_narrow_with_large_text; take_screenshot 6b-damaged-narrow-large 0.3
press_button "Go Back to the Backup"; sleep 3; restore_window; take_screenshot 6c-gone-back 0.3
expect_equal "$(query_library "SELECT COUNT(*) FROM albums")" 2 "gone back: the albums"
expect_equal "$(find "$TEST_HOME/data/apertiph/backups" -name 'damaged-*.db' | wc -l)" 1 "the damaged library is kept"
expect_equal "$(file_checksums)" "$checksums_before" "every file is where it was, at the end"
pkill -x apertiph
grep -i 'critical\|panicked' "$OUT_FOLDER/apertiph.log" | grep -v gtk_at_context_set_accessible_role && fail "warnings in the log"
rm -rf "$TEST_HOME"
echo done
