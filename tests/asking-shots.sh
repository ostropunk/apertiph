#!/bin/sh
# The questions before something is taken away, and the settings in ☰, in a running Wayland session with its own home:
#   asking-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Turns each ☰ setting on and off; deletes an album and takes a folder out of the library, each
# cancelled first (Return cancels), then confirmed. Needs grim, wtype and python-gobject; types
# into the session, so run it in a test machine. Lines starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(dirname "$0")
mkdir -p "$OUT_FOLDER"; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data" "$TEST_HOME/cache" "$TEST_HOME/config/apertiph" "$TEST_HOME/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
cp "$PICTURE_FOLDER"/01-* "$PICTURE_FOLDER"/02-* "$TEST_HOME/Pictures/"
LIBRARY_FILE="$TEST_HOME/data/apertiph/library.db"
in_test_home() { env LANGUAGE=en XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph "$@"; }
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
query_library() { python3 -c "import sqlite3,sys; print(sqlite3.connect(sys.argv[1]).execute(sys.argv[2]).fetchone()[0])" "$LIBRARY_FILE" "$1"; }
press_keys() { wtype "$@"; sleep 0.4; }
press_button() { python3 "$TESTS_FOLDER/a11y.py" --press "$1" || fail "no $1"; sleep "${2:-1}"; }
expect_equal() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }

pkill -x apertiph; sleep 0.5
in_test_home setsid -f "$PROGRAM" >>"$OUT_FOLDER/apertiph.log" 2>&1; sleep 2
press_keys -k Return; sleep 3                 # add Pictures; the grid takes the focus

# Each setting: on, then off again, in the file.
while read -r setting_name menu_label; do
    for value in true false; do
        press_keys -k F10; sleep 0.5; press_button "$menu_label"
        expect_equal "$(sed -n "s/^$setting_name = //p" "$TEST_HOME/config/apertiph/settings.toml")" $value "$menu_label"
        press_keys -k Escape
    done
done <<END
xmp-sidecars Write Sidecar Files
import-move Move When Importing
places-online Look Up Places Online
END

# An album: Return cancels, its button deletes it; the pictures stay.
in_test_home "$PROGRAM" add-to-album Trip "$TEST_HOME"/Pictures/* || fail "add-to-album"
in_test_home "$PROGRAM" --album Trip; sleep 1
press_keys -k F10; sleep 0.5; press_button "Delete Album…"; take_screenshot 80-delete-album 0.2
press_keys -k Return; sleep 0.6
expect_equal "$(query_library 'SELECT COUNT(*) FROM albums')" 1 "album after Return"
press_keys -k F10; sleep 0.5; press_button "Delete Album…"; press_button "Delete Album"
expect_equal "$(query_library 'SELECT COUNT(*) FROM albums')" 0 "album after Delete"
expect_equal "$(query_library 'SELECT COUNT(*) FROM pictures')" 2 "pictures after Delete"

# The folder: the same; its files stay on the disk.
in_test_home "$PROGRAM" --folder "$TEST_HOME/Pictures"; sleep 1
press_button "Remove folder from library"; take_screenshot 81-remove-folder 0.2
press_keys -k Return; sleep 0.6
expect_equal "$(query_library 'SELECT COUNT(*) FROM pictures WHERE missing_since IS NULL')" 2 "folder after Return"
press_button "Remove folder from library"; press_button "Remove" 2
# Marked missing, not deleted: their ratings and tags are kept a while.
expect_equal "$(query_library 'SELECT COUNT(*) FROM roots')" 0 "folders after Remove"
expect_equal "$(query_library 'SELECT COUNT(*) FROM pictures WHERE missing_since IS NULL')" 0 "pictures after Remove"
expect_equal "$(ls "$TEST_HOME/Pictures" | wc -l)" 2 "files on the disk"

pkill -x apertiph
rm -rf "$TEST_HOME"
echo done
