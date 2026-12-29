#!/bin/sh
# Albums in albums, in a running Wayland session with its own empty home:
#   sub-albums-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. A sub-album is made from the menu, an album that was there
# is moved into another, the pictures are narrowed down to one of them, a picture's menu leads to its
# album, and two are deleted with those in them; checks what a screen reader hears, the library, an
# export, and that no file is touched. Needs grim, wtype, python-gobject; types into the session, so run
# it in a test machine. Lines starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(dirname "$0")
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-sub-*.png; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data/apertiph" "$TEST_HOME/cache" "$TEST_HOME/config" "$TEST_HOME/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
cp "$PICTURE_FOLDER"/0[1-6]-* "$TEST_HOME/Pictures/"
LIBRARY_FILE="$TEST_HOME/data/apertiph/library.db"
export LANGUAGE=en XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph
pkill -x apertiph; sleep 0.5
start_apertiph() { setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1; }
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
press_keys() { wtype "$@"; sleep 0.4; }
expect_heard() { python3 "$TESTS_FOLDER/a11y.py" 2>/dev/null | grep -qF -- "$1" || fail "$2: a screen reader doesn't hear '$1'"; }
press_button() { python3 "$TESTS_FOLDER/a11y.py" --press "$1" || fail "no '$1' to press"; sleep 0.8; }
choose_in_menu() { press_keys -k F10; sleep 0.5; press_button "$1"; }
file_checksums() { find "$TEST_HOME/Pictures" -type f -exec md5sum {} + | sort -k2; }
albums_and_parents() { python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); print(', '.join(a+'<'+(b or '-') for a,b in conn.execute('SELECT a.name, b.name FROM albums a LEFT JOIN albums b ON b.id = a.parent ORDER BY a.name, b.name')))" "$LIBRARY_FILE"; }
expect_albums() { got=$(albums_and_parents); [ "$got" = "$1" ] || fail "$2: got '$got', want '$1'"; }

python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); conn.execute('CREATE TABLE roots (path TEXT PRIMARY KEY)'); conn.execute('INSERT INTO roots VALUES (?)', (sys.argv[2],)); conn.commit()" "$LIBRARY_FILE" "$TEST_HOME/Pictures"
checksums_before=$(file_checksums)
"$PROGRAM" add-to-album Comics "$TEST_HOME"/Pictures/01-* >/dev/null || fail "add-to-album"
"$PROGRAM" add-to-album Hero "$TEST_HOME"/Pictures/0[2-5]-* >/dev/null || fail "add-to-album, the second"
start_apertiph --album Comics; sleep 4
choose_in_menu "New Sub-Album…"; take_screenshot sub-new-sub-album 0.3
expect_heard "New Album in “Comics”" "the question for a name"
press_keys "Robots"; press_keys -k Return; sleep 1.5
expect_albums "Comics<-, Hero<-, Robots<Comics" "a new sub-album"
"$PROGRAM" add-to-album Robots "$TEST_HOME"/Pictures/0[4-6]-* >/dev/null || fail "add-to-album, a sub-album by its name"
start_apertiph --album Hero; sleep 2
choose_in_menu "Move to Another Album…"; take_screenshot sub-move-album 0.3
press_button "Move to Comics"; sleep 1
expect_albums "Comics<-, Hero<Comics, Robots<Comics" "an album moved into another"
start_apertiph --album Comics; sleep 2; take_screenshot sub-album-with-sub-albums 0.5
expect_heard "6 pictures" "the title: those in the sub-albums too"
python3 "$TESTS_FOLDER/a11y.py" 2>/dev/null | grep -qF "Album Hero" && fail "a tile for a sub-album"
expect_heard "Showing: All in “Comics”" "the button above the pictures"
for _ in $(seq 20); do python3 "$TESTS_FOLDER/a11y.py" --focus | grep -q "table cell" && break; press_keys -k Tab; done
press_button "Showing: All in “Comics”"; take_screenshot sub-narrowing 0.3
press_keys -k Down; press_keys -k Return; sleep 1.5; take_screenshot sub-in-a-sub-album 0.2
expect_heard "Showing: Hero" "narrowed down to a sub-album"
python3 "$TESTS_FOLDER/a11y.py" --focus | grep -qF "Showing: Hero" || fail "the button with the focus isn't named: $(python3 "$TESTS_FOLDER/a11y.py" --focus)"
expect_heard "4 pictures" "the sub-album's pictures alone"
for _ in $(seq 20); do python3 "$TESTS_FOLDER/a11y.py" --focus | grep -q "table cell" && break; press_keys -k Tab; done
press_keys -k Home; press_keys -M shift -k F10 -m shift; take_screenshot sub-picture-menu 0.4; press_keys -k Escape
start_apertiph --album Comics; sleep 1.5
for _ in $(seq 20); do python3 "$TESTS_FOLDER/a11y.py" --focus | grep -q "table cell" && break; press_keys -k Tab; done
press_keys -k End; press_keys -M shift -k F10 -m shift; sleep 0.4
expect_heard "Go to Album" "the menu of a picture that is in a sub-album"; take_screenshot sub-go-to-album 0.2
press_button "Go to Album"; take_screenshot sub-go-to-which 0.3
press_button "Comics › Robots"; sleep 1.5; take_screenshot sub-gone-to 0.2
expect_heard "Showing: Robots" "the album the picture was put in"
[ "$(python3 "$TESTS_FOLDER/a11y.py" --selected)" = "selected: 1" ] || fail "the picture isn't chosen there"
"$PROGRAM" export "$TEST_HOME/marks.toml" >/dev/null || fail "export"
[ "$(grep -cF 'in = ["Comics"]' "$TEST_HOME/marks.toml")" = 2 ] || fail "the export doesn't say where the albums are"
# The same name in two albums.
"$PROGRAM" add-to-album Comics/Hero/Covers "$TEST_HOME"/Pictures/02-* >/dev/null || fail "a sub-album made by its way"
"$PROGRAM" add-to-album Comics/Robots/Covers "$TEST_HOME"/Pictures/06-* >/dev/null || fail "another with its name"
"$PROGRAM" add-to-album Covers "$TEST_HOME"/Pictures/01-* 2>&1 | grep -qF "Comics › Hero › Covers, Comics › Robots › Covers" || fail "a name that two have"
start_apertiph --album Comics/Hero; sleep 2; take_screenshot sub-same-names 0.3
choose_in_menu "Delete Album…"; take_screenshot sub-delete-with-sub-albums 0.3
expect_heard "The album in it goes too." "the question before one with a sub-album is deleted"
expect_heard "The pictures stay in “Comics”." "where its pictures stay"
press_button "Delete Album"; sleep 1.5; take_screenshot sub-deleted 0.2
expect_albums "Comics<-, Covers<Robots, Robots<Comics" "a sub-album deleted, with the one in it"
expect_heard "6 pictures" "the one around it shows, with all pictures"
choose_in_menu "Delete Album…"
expect_heard "The 2 albums in it go too." "the question before the outermost is deleted"
press_button "Delete Album"; sleep 1
expect_albums "" "the outermost deleted"
[ "$(file_checksums)" = "$checksums_before" ] || fail "a file was touched"
pkill -x apertiph; sleep 0.5
grep -iE "critical|panicked|Gtk-WARNING" "$OUT_FOLDER/apertiph.log" | head -5
rm -rf "$TEST_HOME"
