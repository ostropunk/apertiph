#!/bin/sh
# The contract in a running Wayland session, with its own empty home: the command line handed to
# the running Apertiph, add-to-album (with and without a window, from outside the library, one that won't
# last where it is, refusals; every file stays where it was), --album/--folder, D-Bus (Current, CurrentChanged, errors,
# starting Apertiph by a call), the slideshow and the user stylesheet.
#   contract-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Needs grim, wtype, gdbus, python3; types into the session, so run it in a test machine. Lines
# starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-4*.png; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data" "$TEST_HOME/cache" "$TEST_HOME/config" "$TEST_HOME/Pictures/2024" "$TEST_HOME/Elsewhere"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
cp "$PICTURE_FOLDER"/01-* "$PICTURE_FOLDER"/02-* "$PICTURE_FOLDER"/03-* "$TEST_HOME/Pictures/2024/"
cp "$PICTURE_FOLDER"/05-* "$TEST_HOME/Elsewhere/shot-a.jpg"; cp "$PICTURE_FOLDER"/07-* "$TEST_HOME/Elsewhere/shot-b.png" 2>/dev/null || cp "$PICTURE_FOLDER"/02-* "$TEST_HOME/Elsewhere/shot-b.png"
cp "$PICTURE_FOLDER"/01-* "$TEST_HOME/Elsewhere/shot-c.jpg"
LIBRARY_FILE="$TEST_HOME/data/apertiph/library.db"
export LANGUAGE=en XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph
pkill -x apertiph; sleep 0.5
start_apertiph() { setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1; }
apertiph() { timeout 20 "$PROGRAM" "$@" 2>&1; }
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
query_library() { python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in conn.execute(sys.argv[2])))" "$LIBRARY_FILE" "$1"; }
expect_query() { got=$(query_library "$1"); [ "$got" = "$2" ] || fail "$3: got '$got', want '$2'"; }
pictures_in_album() { query_library "SELECT p.path FROM album_pictures ap JOIN pictures p ON p.id = ap.picture JOIN albums a ON a.id = ap.album WHERE a.name = '$1' ORDER BY ap.position" | sed "s|$TEST_HOME/||"; }
file_checksums() { find "$TEST_HOME/Pictures" "$TEST_HOME/Elsewhere" -type f -exec md5sum {} + | sort -k2; }
is_running() { pgrep -x apertiph >/dev/null; }
press_keys() { wtype "$@"; sleep 0.4; }
call_dbus() { gdbus call --session --dest io.github.ostropunk.Apertiph --object-path /io/github/ostropunk/Apertiph --method "io.github.ostropunk.Apertiph.$@" 2>&1; }
current_picture() { gdbus call --session --dest io.github.ostropunk.Apertiph --object-path /io/github/ostropunk/Apertiph \
    --method org.freedesktop.DBus.Properties.Get io.github.ostropunk.Apertiph Current 2>&1 | sed "s|$TEST_HOME/||"; }

# --- the command line, checked before anything starts ---
output=$(apertiph --album A b.jpg); [ $? = 2 ] || fail "usage error: exit $?"
echo "$output" | grep -q "cannot be used with" || fail "usage error says: $output"
apertiph --version | grep -q "^apertiph " || fail "--version"
is_running && fail "a usage error started Apertiph"

# --- add-to-album with no Apertiph running: no window ---
mkdir -p "$TEST_HOME/data/apertiph"
python3 - "$LIBRARY_FILE" "$TEST_HOME/Pictures" <<'EOF' || fail "seeding the library"
import sqlite3, sys
c = sqlite3.connect(sys.argv[1]); c.execute("CREATE TABLE IF NOT EXISTS roots (path TEXT PRIMARY KEY)")
c.execute("INSERT INTO roots VALUES (?)", (sys.argv[2],)); c.commit()
EOF
first_picture=$(ls "$TEST_HOME"/Pictures/2024/01-*)
output=$(apertiph add-to-album Trip "$first_picture"); [ $? = 0 ] || fail "add-to-album, no window: $output"
echo "$output" | grep -q "1 picture added to the album “Trip”" || fail "add-to-album says: $output"
is_running && fail "add-to-album left Apertiph running"
[ "$(pictures_in_album Trip)" = "Pictures/2024/$(basename "$first_picture")" ] || fail "Trip holds: $(pictures_in_album Trip)"
output=$(apertiph add-to-album trip "$first_picture"); echo "$output" | grep -q "Already in" || fail "again says: $output"
output=$(apertiph add-to-album Trip "$TEST_HOME/Elsewhere/nope.png"); [ $? = 1 ] || fail "a missing file: exit $?, $output"
# From outside the library: only an entry; the file and the folder it is in stay as they are.
checksums_before=$(file_checksums)
output=$(apertiph add-to-album Shots "$TEST_HOME/Elsewhere/shot-a.jpg"); [ $? = 0 ] || fail "outside: $output"
[ "$(pictures_in_album Shots)" = "Elsewhere/shot-a.jpg" ] || fail "Shots holds: $(pictures_in_album Shots)"
expect_query "SELECT COUNT(*) FROM pictures WHERE path LIKE '%/Elsewhere/%'" 1 "outside: only the one file"
is_running && fail "outside: it left Apertiph running"
# What can't go in.
for bad_path in "$TEST_HOME/Elsewhere" /dev/null; do
    output=$(apertiph add-to-album New "$bad_path"); [ $? = 1 ] || fail "$bad_path: exit 0, $output"
done
expect_query "SELECT COUNT(*) FROM albums WHERE name = 'New'" 0 "refused: no album made"

# --- with the window: the command line goes to it ---
start_apertiph; sleep 3
is_running || fail "Apertiph didn't start"
# The ostrobar bar still gives --move, from when adding to an album could move the file. It moves nothing now.
output=$(apertiph add-to-album Shots "$TEST_HOME/Elsewhere/shot-b.png" --move); [ $? = 0 ] || fail "with --move: $output"
[ "$(pgrep -cx apertiph)" = 1 ] || fail "a second Apertiph process stayed"
[ "$(file_checksums)" = "$checksums_before" ] || fail "an album touched a file"
# One that won't last where it is: Apertiph asks. Cancelled, nothing goes in.
mkdir -p "$TEST_HOME/cache/viewer"; cp "$PICTURE_FOLDER"/02-* "$TEST_HOME/cache/viewer/temporary.png"
( apertiph add-to-album Shots "$TEST_HOME/cache/viewer/temporary.png" >"$OUT_FOLDER/ask.out"; echo $? >"$OUT_FOLDER/ask.status" ) &
take_screenshot 41-ask 2; press_keys -k Escape; sleep 2
[ "$(cat "$OUT_FOLDER/ask.status" 2>/dev/null)" = 1 ] || fail "cancel: exit $(cat "$OUT_FOLDER/ask.status" 2>/dev/null)"
grep -q Cancelled "$OUT_FOLDER/ask.out" || fail "cancel says: $(cat "$OUT_FOLDER/ask.out")"
[ "$(pictures_in_album Shots | tr '\n' ' ')" = "Elsewhere/shot-a.jpg Elsewhere/shot-b.png " ] \
    || fail "Shots holds: $(pictures_in_album Shots | tr '\n' ' ')"
# The file renamed by another program: the album still has it.
mv "$TEST_HOME/Elsewhere/shot-b.png" "$TEST_HOME/Elsewhere/renamed.png"; sleep 3
[ "$(pictures_in_album Shots | tr '\n' ' ')" = "Elsewhere/shot-a.jpg Elsewhere/renamed.png " ] \
    || fail "after a rename, Shots holds: $(pictures_in_album Shots | tr '\n' ' ')"

# --- --album, --folder ---
output=$(apertiph --album Nope); [ $? = 1 ] && echo "$output" | grep -q "No album is called" || fail "--album Nope: $output"
apertiph --album Shots >/dev/null || fail "--album Shots"
take_screenshot 42-album 1.5
apertiph --folder "$TEST_HOME/Pictures/2024" >/dev/null || fail "--folder"
take_screenshot 43-folder 1.5

# --- D-Bus: Current and CurrentChanged ---
gdbus monitor --session --dest io.github.ostropunk.Apertiph --object-path /io/github/ostropunk/Apertiph >"$OUT_FOLDER/monitor.txt" 2>&1 &
MONITOR_PID=$!
sleep 0.5
apertiph "$TEST_HOME/Elsewhere/shot-a.jpg" >/dev/null
sleep 1.5
case $(current_picture) in *Elsewhere/shot-a.jpg*) ;; *) fail "Current: $(current_picture)";; esac
press_keys -k Right; sleep 1
case $(current_picture) in *Elsewhere/shot-c.jpg*) ;; *) fail "Current after Right: $(current_picture)";; esac
call_dbus Open "['relative.png']" | grep -q "whole paths" || fail "D-Bus: a relative path isn't refused"
reply=$(call_dbus AddToAlbum Trip "['$TEST_HOME/Elsewhere/shot-a.jpg']"); [ "$reply" = "(uint32 1,)" ] || fail "D-Bus AddToAlbum: $reply"

# --- the slideshow ---
apertiph slideshow --album Shots --interval 1 >/dev/null || fail "slideshow"
sleep 0.3; picture_before=$(current_picture); sleep 1.4; picture_after=$(current_picture)
[ "$picture_before" != "$picture_after" ] || fail "the slideshow didn't move on: $picture_before"
take_screenshot 44-slideshow 0.2
press_keys -k space; picture_before=$(current_picture); sleep 2; picture_after=$(current_picture)
[ "$picture_before" = "$picture_after" ] || fail "paused, it moved on: $picture_before → $picture_after"
press_keys -k Escape; sleep 0.5; picture_before=$(current_picture); sleep 1.5
[ "$picture_before" = "$(current_picture)" ] || fail "stopped, it moved on"
take_screenshot 45-stopped 0.5
kill $MONITOR_PID 2>/dev/null
grep -q "CurrentChanged" "$OUT_FOLDER/monitor.txt" || fail "no CurrentChanged signal"

# --- the stylesheet, read again when it changes; a broken one is logged ---
printf 'window.background { background-color: #a03030; }\n' >"$TEST_HOME/config/apertiph/style.css"
take_screenshot 46-style 1.5
printf 'window { colour: red; }\n' >"$TEST_HOME/config/apertiph/style.css"; sleep 1
grep -q "style.css" "$OUT_FOLDER/apertiph.log" || fail "a broken stylesheet isn't logged"
rm "$TEST_HOME/config/apertiph/style.css"

# --- the keys window (slideshow keys; arrows and space were blank once) ---
press_keys -k Escape; press_keys -k Escape
apertiph "$first_picture" >/dev/null; sleep 1; press_keys '?'; take_screenshot 47-shortcuts 2; press_keys -k Escape

# --- a command that fails in another terminal doesn't change the first Apertiph's exit status ---
pkill -x apertiph; sleep 1
timeout 30 "$PROGRAM" >>"$OUT_FOLDER/apertiph.log" 2>&1 & FIRST_PID=$!
sleep 2; apertiph --album Nope >/dev/null && fail "--album Nope ended with 0"
press_keys q; wait $FIRST_PID; exit_status=$?
[ "$exit_status" = 0 ] || fail "the first Apertiph ended with '$exit_status'"

# --- started by a D-Bus call (needs the .service file: see README) ---
pkill -x apertiph; sleep 1
if [ -f ~/.local/share/dbus-1/services/io.github.ostropunk.Apertiph.service ]; then
    # (A new .service file is seen after the bus reloads its configuration.)
    gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
        --method org.freedesktop.DBus.ReloadConfig >/dev/null 2>&1; sleep 0.5
    # (Started by the bus, Apertiph has the bus's home, not this test's: a call that needs no library.)
    reply=$(call_dbus AddToAlbum Loose "['$TEST_HOME/nothing.png']")
    echo "$reply" | grep -q "isn't a file" || fail "D-Bus started: $reply"
else
    echo "skipped: starting by D-Bus (no .service file in ~/.local/share/dbus-1/services)"
fi
pkill -x apertiph
grep -i -e critical -e warning "$OUT_FOLDER/apertiph.log" | grep -v -i -e vulkan -e vkEnum -e mesa -e radv -e "style.css"
rm -rf "$TEST_HOME"
echo done
