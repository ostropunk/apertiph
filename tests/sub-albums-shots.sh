#!/bin/sh
# Albums in albums, in a running Wayland session with its own empty home:
#   sub-albums-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. A sub-album is made from the menu, an album that was there
# is moved into another, the pictures are narrowed down to one of them, a picture's menu leads to its
# album, and two are deleted with those in them; checks what a screen reader hears, the library, an
# export, and that no file is touched. Needs grim, wtype, python-gobject; types into the session, so run
# it in a test machine. Lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; rm -f "$O"/apertiph-sub-*.png; : >"$O/apertiph.log"
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data/apertiph" "$H/cache" "$H/config" "$H/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
cp "$P"/0[1-6]-* "$H/Pictures/"
DB="$H/data/apertiph/library.db"
export LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph
pkill -x apertiph; sleep 0.5
start() { setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1; }
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
k() { wtype "$@"; sleep 0.4; }
hears() { python3 "$T/a11y.py" 2>/dev/null | grep -qF -- "$1" || fail "$2: a screen reader doesn't hear '$1'"; }
press() { python3 "$T/a11y.py" --press "$1" || fail "no '$1' to press"; sleep 0.8; }
menu() { k -k F10; sleep 0.5; press "$1"; }
files() { find "$H/Pictures" -type f -exec md5sum {} + | sort -k2; }
albums() { python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print(', '.join(a+'<'+(b or '-') for a,b in c.execute('SELECT a.name, b.name FROM albums a LEFT JOIN albums b ON b.id = a.parent ORDER BY a.name, b.name')))" "$DB"; }
want() { got=$(albums); [ "$got" = "$1" ] || fail "$2: got '$got', want '$1'"; }

python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.execute('CREATE TABLE roots (path TEXT PRIMARY KEY)'); c.execute('INSERT INTO roots VALUES (?)', (sys.argv[2],)); c.commit()" "$DB" "$H/Pictures"
before=$(files)
"$B" add-to-album Comics "$H"/Pictures/01-* >/dev/null || fail "add-to-album"
"$B" add-to-album Hero "$H"/Pictures/0[2-5]-* >/dev/null || fail "add-to-album, the second"
start --album Comics; sleep 4
menu "New Sub-Album…"; shot sub-new-sub-album 0.3
hears "New Album in “Comics”" "the question for a name"
k "Robots"; k -k Return; sleep 1.5
want "Comics<-, Hero<-, Robots<Comics" "a new sub-album"
"$B" add-to-album Robots "$H"/Pictures/0[4-6]-* >/dev/null || fail "add-to-album, a sub-album by its name"
start --album Hero; sleep 2
menu "Move to Another Album…"; shot sub-move-album 0.3
press "Move to Comics"; sleep 1
want "Comics<-, Hero<Comics, Robots<Comics" "an album moved into another"
start --album Comics; sleep 2; shot sub-album-with-sub-albums 0.5
hears "6 pictures" "the title: those in the sub-albums too"
python3 "$T/a11y.py" 2>/dev/null | grep -qF "Album Hero" && fail "a tile for a sub-album"
hears "Showing: All in “Comics”" "the button above the pictures"
for _ in $(seq 20); do python3 "$T/a11y.py" --focus | grep -q "table cell" && break; k -k Tab; done
press "Showing: All in “Comics”"; shot sub-narrowing 0.3
k -k Down; k -k Return; sleep 1.5; shot sub-in-a-sub-album 0.2
hears "Showing: Hero" "narrowed down to a sub-album"
python3 "$T/a11y.py" --focus | grep -qF "Showing: Hero" || fail "the button with the focus isn't named: $(python3 "$T/a11y.py" --focus)"
hears "4 pictures" "the sub-album's pictures alone"
for _ in $(seq 20); do python3 "$T/a11y.py" --focus | grep -q "table cell" && break; k -k Tab; done
k -k Home; k -M shift -k F10 -m shift; shot sub-picture-menu 0.4; k -k Escape
start --album Comics; sleep 1.5
for _ in $(seq 20); do python3 "$T/a11y.py" --focus | grep -q "table cell" && break; k -k Tab; done
k -k End; k -M shift -k F10 -m shift; sleep 0.4
hears "Go to Album" "the menu of a picture that is in a sub-album"; shot sub-go-to-album 0.2
press "Go to Album"; shot sub-go-to-which 0.3
press "Comics › Robots"; sleep 1.5; shot sub-gone-to 0.2
hears "Showing: Robots" "the album the picture was put in"
[ "$(python3 "$T/a11y.py" --selected)" = "selected: 1" ] || fail "the picture isn't chosen there"
"$B" export "$H/marks.toml" >/dev/null || fail "export"
[ "$(grep -cF 'in = ["Comics"]' "$H/marks.toml")" = 2 ] || fail "the export doesn't say where the albums are"
# The same name in two albums.
"$B" add-to-album Comics/Hero/Covers "$H"/Pictures/02-* >/dev/null || fail "a sub-album made by its way"
"$B" add-to-album Comics/Robots/Covers "$H"/Pictures/06-* >/dev/null || fail "another with its name"
"$B" add-to-album Covers "$H"/Pictures/01-* 2>&1 | grep -qF "Comics › Hero › Covers, Comics › Robots › Covers" || fail "a name that two have"
start --album Comics/Hero; sleep 2; shot sub-same-names 0.3
menu "Delete Album…"; shot sub-delete-with-sub-albums 0.3
hears "The album in it goes too." "the question before one with a sub-album is deleted"
hears "The pictures stay in “Comics”." "where its pictures stay"
press "Delete Album"; sleep 1.5; shot sub-deleted 0.2
want "Comics<-, Covers<Robots, Robots<Comics" "a sub-album deleted, with the one in it"
hears "6 pictures" "the one around it shows, with all pictures"
menu "Delete Album…"
hears "The 2 albums in it go too." "the question before the outermost is deleted"
press "Delete Album"; sleep 1
want "" "the outermost deleted"
[ "$(files)" = "$before" ] || fail "a file was touched"
pkill -x apertiph; sleep 0.5
grep -iE "critical|panicked|Gtk-WARNING" "$O/apertiph.log" | head -5
rm -rf "$H"
