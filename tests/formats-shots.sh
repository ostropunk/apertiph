#!/bin/sh
# Picture formats, XMP sidecars, and export and import of the marks, in a running Wayland session with its own home:
#   formats-shots.sh APERTIPH-BINARY PICTURE-FOLDER RAW-FOLDER OUT-FOLDER
# Shows HEIC, AVIF (made from a test picture with ImageMagick) and the camera RAWs in RAW-FOLDER
# in the viewer; checks their dates in the library; rates everything with XMP sidecars on and
# checks the sidecars; exports, clears the marks, imports and checks they came back. Needs grim,
# wtype, magick, exiftool; types into the session, so run it in a test machine.
# Lines starting with FAIL are failed checks.
PATH=$PATH:/usr/bin/vendor_perl   # exiftool, on Arch
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); RAW_FOLDER=$(realpath "${3:?raws}"); OUT_FOLDER=${4:?out}
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-6*.png; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data" "$TEST_HOME/cache" "$TEST_HOME/config/apertiph" "$TEST_HOME/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
echo 'xmp-sidecars = true' >"$TEST_HOME/config/apertiph/settings.toml"
JPEG_PICTURE=$(ls "$PICTURE_FOLDER"/01-* | head -1)
cp "$JPEG_PICTURE" "$TEST_HOME/Pictures/"
magick "$JPEG_PICTURE" -resize 50% "$TEST_HOME/Pictures/still.heic"
magick "$JPEG_PICTURE" -resize 50% "$TEST_HOME/Pictures/still.avif"
cp "$RAW_FOLDER"/*.* "$TEST_HOME/Pictures/"
PICTURE_COUNT=$(ls "$TEST_HOME/Pictures" | wc -l)
LIBRARY_FILE="$TEST_HOME/data/apertiph/library.db"
query_library() { python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in conn.execute(sys.argv[2])))" "$LIBRARY_FILE" "$1"; }
pkill -x apertiph; sleep 0.5
in_test_home() { env LANGUAGE=en XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph "$@"; }
start_apertiph() { in_test_home setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1; }
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
press_keys() { wtype "$@"; sleep 0.4; }
expect_equal() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }

start_apertiph; sleep 2
press_keys -k Return; sleep 4                       # add Pictures
expect_equal "$(query_library 'SELECT COUNT(*) FROM pictures')" "$PICTURE_COUNT" "all pictures in the library"
expect_equal "$(query_library "SELECT COUNT(*) FROM pictures WHERE taken IS NULL AND path NOT LIKE '%.heic' AND path NOT LIKE '%.avif' AND path NOT LIKE '%/01-%'")" 0 "RAW dates read"
take_screenshot 60-grid 3

# Opens a picture of each format in the viewer: checks in the log that it was decoded, and takes a screenshot.
screenshot_number=61
for picture_file in "$TEST_HOME"/Pictures/still.heic "$TEST_HOME"/Pictures/still.avif "$TEST_HOME"/Pictures/*.raf "$TEST_HOME"/Pictures/*.RAF "$TEST_HOME"/Pictures/*.nef "$TEST_HOME"/Pictures/*.NEF "$TEST_HOME"/Pictures/*.cr2 "$TEST_HOME"/Pictures/*.CR2; do
    [ -e "$picture_file" ] || continue
    start_apertiph "$picture_file"; sleep 3
    grep -q "$(basename "$picture_file")" "$OUT_FOLDER/apertiph.log" || fail "viewer: $(basename "$picture_file") not decoded"
    grep -i "$(basename "$picture_file")" "$OUT_FOLDER/apertiph.log" | grep -iq 'fail\|error\|could' && fail "viewer: $(basename "$picture_file") has an error"
    take_screenshot "$screenshot_number-$(basename "$picture_file" | tr . -)" 0.5
    press_keys i; sleep 1; take_screenshot "$screenshot_number-info" 0.3; press_keys i
    screenshot_number=$((screenshot_number + 1))
done
press_keys -k Escape; sleep 1

# Rate all with sidecars on.
press_keys -M ctrl a -m ctrl; press_keys -M ctrl 4 -m ctrl; sleep 2
expect_equal "$(query_library 'SELECT COUNT(*) FROM pictures WHERE rating = 4')" "$PICTURE_COUNT" "Ctrl+A, Ctrl+4"
for picture_file in "$TEST_HOME"/Pictures/*; do
    case $picture_file in *.xmp) continue;; esac
    [ -e "$picture_file.xmp" ] || { fail "no sidecar for $(basename "$picture_file")"; continue; }
    expect_equal "$(exiftool -s3 -Rating "$picture_file.xmp")" 4 "sidecar rating of $(basename "$picture_file")"
done
take_screenshot 69-rated

# Export, clear, import.
in_test_home "$PROGRAM" export "$OUT_FOLDER/marks.toml" || fail "export exited non-zero"
expect_equal "$(grep -c '^\[\[picture\]\]' "$OUT_FOLDER/marks.toml")" "$PICTURE_COUNT" "pictures in the export"
pkill -x apertiph; sleep 1
query_library 'UPDATE pictures SET rating = 0' >/dev/null
in_test_home "$PROGRAM" import "$OUT_FOLDER/marks.toml" >"$OUT_FOLDER/import.txt" 2>&1 || fail "import exited non-zero"
cat "$OUT_FOLDER/import.txt"
expect_equal "$(query_library 'SELECT COUNT(*) FROM pictures WHERE rating = 4')" "$PICTURE_COUNT" "ratings back after import"
pkill -x apertiph
rm -rf "$TEST_HOME"
echo done
