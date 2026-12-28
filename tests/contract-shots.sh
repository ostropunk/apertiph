#!/bin/sh
# The contract in a running Wayland session, with its own empty home: the command line handed to
# the running Apertiph, add-to-album (with and without a window, from outside the library, one that won't
# last where it is, refusals; every file stays where it was), --album/--folder, D-Bus (Current, CurrentChanged, errors,
# starting Apertiph by a call), the slideshow and the user stylesheet.
#   contract-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Needs grim, wtype, gdbus, python3; types into the session, so run it in a test machine. Lines
# starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}
mkdir -p "$O"; rm -f "$O"/apertiph-4*.png; : >"$O/apertiph.log"
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config" "$H/Pictures/2024" "$H/Elsewhere"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
cp "$P"/01-* "$P"/02-* "$P"/03-* "$H/Pictures/2024/"
cp "$P"/05-* "$H/Elsewhere/shot-a.jpg"; cp "$P"/07-* "$H/Elsewhere/shot-b.png" 2>/dev/null || cp "$P"/02-* "$H/Elsewhere/shot-b.png"
cp "$P"/01-* "$H/Elsewhere/shot-c.jpg"
DB="$H/data/apertiph/library.db"
export LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph
pkill -x apertiph; sleep 0.5
start() { setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1; }
apertiph() { timeout 20 "$B" "$@" 2>&1; }
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
sql() { python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in c.execute(sys.argv[2])))" "$DB" "$1"; }
want() { got=$(sql "$1"); [ "$got" = "$2" ] || fail "$3: got '$got', want '$2'"; }
album() { sql "SELECT p.path FROM album_pictures ap JOIN pictures p ON p.id = ap.picture JOIN albums a ON a.id = ap.album WHERE a.name = '$1' ORDER BY ap.position" | sed "s|$H/||"; }
files() { find "$H/Pictures" "$H/Elsewhere" -type f -exec md5sum {} + | sort -k2; }
running() { pgrep -x apertiph >/dev/null; }
k() { wtype "$@"; sleep 0.4; }
call() { gdbus call --session --dest io.github.ostropunk.Apertiph --object-path /io/github/ostropunk/Apertiph --method "io.github.ostropunk.Apertiph.$@" 2>&1; }
current() { gdbus call --session --dest io.github.ostropunk.Apertiph --object-path /io/github/ostropunk/Apertiph \
    --method org.freedesktop.DBus.Properties.Get io.github.ostropunk.Apertiph Current 2>&1 | sed "s|$H/||"; }

# --- the command line, checked before anything starts ---
out=$(apertiph --album A b.jpg); [ $? = 2 ] || fail "usage error: exit $?"
echo "$out" | grep -q "cannot be used with" || fail "usage error says: $out"
apertiph --version | grep -q "^apertiph " || fail "--version"
running && fail "a usage error started Apertiph"

# --- add-to-album with no Apertiph running: no window ---
mkdir -p "$H/data/apertiph"
python3 - "$DB" "$H/Pictures" <<'EOF' || fail "seeding the library"
import sqlite3, sys
c = sqlite3.connect(sys.argv[1]); c.execute("CREATE TABLE IF NOT EXISTS roots (path TEXT PRIMARY KEY)")
c.execute("INSERT INTO roots VALUES (?)", (sys.argv[2],)); c.commit()
EOF
first=$(ls "$H"/Pictures/2024/01-*)
out=$(apertiph add-to-album Trip "$first"); [ $? = 0 ] || fail "add-to-album, no window: $out"
echo "$out" | grep -q "1 picture added to the album “Trip”" || fail "add-to-album says: $out"
running && fail "add-to-album left Apertiph running"
[ "$(album Trip)" = "Pictures/2024/$(basename "$first")" ] || fail "Trip holds: $(album Trip)"
out=$(apertiph add-to-album trip "$first"); echo "$out" | grep -q "Already in" || fail "again says: $out"
out=$(apertiph add-to-album Trip "$H/Elsewhere/nope.png"); [ $? = 1 ] || fail "a missing file: exit $?, $out"
# From outside the library: only an entry; the file and the folder it is in stay as they are.
before=$(files)
out=$(apertiph add-to-album Shots "$H/Elsewhere/shot-a.jpg"); [ $? = 0 ] || fail "outside: $out"
[ "$(album Shots)" = "Elsewhere/shot-a.jpg" ] || fail "Shots holds: $(album Shots)"
want "SELECT COUNT(*) FROM pictures WHERE path LIKE '%/Elsewhere/%'" 1 "outside: only the one file"
running && fail "outside: it left Apertiph running"
# What can't go in.
for bad in "$H/Elsewhere" /dev/null; do
    out=$(apertiph add-to-album New "$bad"); [ $? = 1 ] || fail "$bad: exit 0, $out"
done
want "SELECT COUNT(*) FROM albums WHERE name = 'New'" 0 "refused: no album made"

# --- with the window: the command line goes to it ---
start; sleep 3
running || fail "Apertiph didn't start"
# As the bar has asked since before albums only pointed to files: --move moves nothing.
out=$(apertiph add-to-album Shots "$H/Elsewhere/shot-b.png" --move); [ $? = 0 ] || fail "with --move: $out"
[ "$(pgrep -cx apertiph)" = 1 ] || fail "a second Apertiph process stayed"
[ "$(files)" = "$before" ] || fail "an album touched a file"
# One that won't last where it is: Apertiph asks. Cancelled, nothing goes in.
mkdir -p "$H/cache/viewer"; cp "$P"/02-* "$H/cache/viewer/temporary.png"
( apertiph add-to-album Shots "$H/cache/viewer/temporary.png" >"$O/ask.out"; echo $? >"$O/ask.status" ) &
shot 41-ask 2; k -k Escape; sleep 2
[ "$(cat "$O/ask.status" 2>/dev/null)" = 1 ] || fail "cancel: exit $(cat "$O/ask.status" 2>/dev/null)"
grep -q Cancelled "$O/ask.out" || fail "cancel says: $(cat "$O/ask.out")"
[ "$(album Shots | tr '\n' ' ')" = "Elsewhere/shot-a.jpg Elsewhere/shot-b.png " ] \
    || fail "Shots holds: $(album Shots | tr '\n' ' ')"
# The file renamed by another program: the album still has it.
mv "$H/Elsewhere/shot-b.png" "$H/Elsewhere/renamed.png"; sleep 3
[ "$(album Shots | tr '\n' ' ')" = "Elsewhere/shot-a.jpg Elsewhere/renamed.png " ] \
    || fail "after a rename, Shots holds: $(album Shots | tr '\n' ' ')"

# --- --album, --folder ---
out=$(apertiph --album Nope); [ $? = 1 ] && echo "$out" | grep -q "No album is called" || fail "--album Nope: $out"
apertiph --album Shots >/dev/null || fail "--album Shots"
shot 42-album 1.5
apertiph --folder "$H/Pictures/2024" >/dev/null || fail "--folder"
shot 43-folder 1.5

# --- D-Bus: Current and CurrentChanged ---
gdbus monitor --session --dest io.github.ostropunk.Apertiph --object-path /io/github/ostropunk/Apertiph >"$O/monitor.txt" 2>&1 &
MON=$!
sleep 0.5
apertiph "$H/Elsewhere/shot-a.jpg" >/dev/null
sleep 1.5
case $(current) in *Elsewhere/shot-a.jpg*) ;; *) fail "Current: $(current)";; esac
k -k Right; sleep 1
case $(current) in *Elsewhere/shot-c.jpg*) ;; *) fail "Current after Right: $(current)";; esac
call Open "['relative.png']" | grep -q "whole paths" || fail "D-Bus: a relative path isn't refused"
r=$(call AddToAlbum Trip "['$H/Elsewhere/shot-a.jpg']"); [ "$r" = "(uint32 1,)" ] || fail "D-Bus AddToAlbum: $r"

# --- the slideshow ---
apertiph slideshow --album Shots --interval 1 >/dev/null || fail "slideshow"
sleep 0.3; a=$(current); sleep 1.4; b=$(current)
[ "$a" != "$b" ] || fail "the slideshow didn't move on: $a"
shot 44-slideshow 0.2
k -k space; a=$(current); sleep 2; b=$(current)
[ "$a" = "$b" ] || fail "paused, it moved on: $a → $b"
k -k Escape; sleep 0.5; a=$(current); sleep 1.5
[ "$a" = "$(current)" ] || fail "stopped, it moved on"
shot 45-stopped 0.5
kill $MON 2>/dev/null
grep -q "CurrentChanged" "$O/monitor.txt" || fail "no CurrentChanged signal"

# --- the stylesheet, read again when it changes; a broken one is logged ---
printf 'window.background { background-color: #a03030; }\n' >"$H/config/apertiph/style.css"
shot 46-style 1.5
printf 'window { colour: red; }\n' >"$H/config/apertiph/style.css"; sleep 1
grep -q "style.css" "$O/apertiph.log" || fail "a broken stylesheet isn't logged"
rm "$H/config/apertiph/style.css"

# --- the keys window (slideshow keys; arrows and space were blank once) ---
k -k Escape; k -k Escape
apertiph "$first" >/dev/null; sleep 1; k '?'; shot 47-shortcuts 2; k -k Escape

# --- started by a D-Bus call (needs the .service file: see README) ---
pkill -x apertiph; sleep 1
if [ -f ~/.local/share/dbus-1/services/io.github.ostropunk.Apertiph.service ]; then
    # (A new .service file is seen after the bus reloads its configuration.)
    gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
        --method org.freedesktop.DBus.ReloadConfig >/dev/null 2>&1; sleep 0.5
    # (Started by the bus, Apertiph has the bus's home, not this test's: a call that needs no library.)
    r=$(call AddToAlbum Loose "['$H/nothing.png']")
    echo "$r" | grep -q "isn't a file" || fail "D-Bus started: $r"
else
    echo "skipped: starting by D-Bus (no .service file in ~/.local/share/dbus-1/services)"
fi
pkill -x apertiph
grep -i -e critical -e warning "$O/apertiph.log" | grep -v -i -e vulkan -e vkEnum -e mesa -e radv -e "style.css"
rm -rf "$H"
echo done
