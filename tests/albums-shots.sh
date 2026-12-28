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
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; rm -f "$O"/apertiph-6*.png; : >"$O/apertiph.log"
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data/apertiph" "$H/cache/viewer" "$H/config" "$H/Pictures" "$H/Elsewhere"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
cp "$P"/01-* "$P"/03-* "$H/Pictures/"; cp "$P"/04-* "$H/Elsewhere/boat.jpg"; cp "$P"/07-* "$H/Elsewhere/circle.png"
cp "$P"/05-* "$H/Elsewhere/other.jpg"; cp "$P"/02-* "$H/cache/viewer/temporary.jpg"
DB="$H/data/apertiph/library.db"
export LANGUAGE=${LANGUAGE:-en} XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph
export YDOTOOL_SOCKET=/tmp/ydotool.sock
trap 'gsettings set org.gnome.desktop.interface text-scaling-factor 1.0' EXIT
pkill -x apertiph; sleep 0.5
start() { setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1; }
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
sql() { python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in c.execute(sys.argv[2])))" "$DB" "$1"; }
want() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
k() { wtype "$@"; sleep 0.4; }
tree() { python3 "$T/a11y.py" 2>/dev/null; }
hears() { tree >"$O/a11y-$3.txt"; grep -qF -- "$1" "$O/a11y-$3.txt" || fail "$2: a screen reader doesn't hear '$1'"; }
press() { python3 "$T/a11y.py" --press "$1" || fail "no '$1' to press"; sleep 0.6; }
focus() { python3 "$T/a11y.py" --focus | tail -1; }
go_to() {
    for _ in $(seq 40); do focus | grep -q "$2" && return; k -k "$1"; done
    fail "$1 doesn't reach '$2' (the focus: $(focus))"
}
files() { find "$H/Pictures" "$H/Elsewhere" "$H/cache/viewer" -type f -exec md5sum {} + | sort -k2; }
float() { hyprctl dispatch 'hl.dsp.window.float({ action = "toggle" })' >/dev/null; sleep 0.6; }
large_and_narrow() {
    gsettings set org.gnome.desktop.interface text-scaling-factor 2.0
    float; hyprctl dispatch 'hl.dsp.window.resize({ x = 440, y = 740 })' >/dev/null; sleep 1.5
}
as_before() { gsettings set org.gnome.desktop.interface text-scaling-factor 1.0; float; sleep 1; }

python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.execute('CREATE TABLE roots (path TEXT PRIMARY KEY)'); c.execute('INSERT INTO roots VALUES (?)', (sys.argv[2],)); c.commit()" "$DB" "$H/Pictures"
before=$(files)
"$B" add-to-album Trip "$H"/Pictures/* "$H/Elsewhere/boat.jpg" "$H/Elsewhere/circle.png" >/dev/null || fail "add-to-album"
"$B" add-to-album Second "$H/Elsewhere/boat.jpg" >/dev/null || fail "add-to-album, the second"
start --album Trip; sleep 4
shot 60-album-with-pictures-outside 0.3
hears "boat.jpg, 2" "an album" album
hears "outside the library" "a picture outside" album

# Gone by another program: it stays, as missing.
mv "$H/Elsewhere/circle.png" "$H/cache/viewer/away.png"; sleep 3
hears "missing" "a missing picture" missing
go_to Tab "'0[0-9]-\|jpg\|png"; k -k Home; go_to Right "circle.png"
shot 61-missing-picture 0.3
echo "the missing picture: $(focus)"
k -k Return; sleep 1; hears "Find File…" "opening a missing picture" missing-toast; shot 62-missing-told 0.2
k -k Menu; sleep 0.6; shot 63-missing-menu 0.2
tree | grep -q "Rotate Right" && fail "a missing picture is offered to be rotated"
k -k Escape
# Pointed out, in GTK's own file dialog.
focus | grep -q "circle.png" || fail "after its menu, the focus is on $(focus)"
k -k Menu; sleep 0.6; k -k Return; sleep 2; shot 64-find-file 0.2
k -M ctrl l -m ctrl; k "$H/Elsewhere/other.jpg"; sleep 0.4; ydotool key 28:1 28:0; sleep 2.5
focus | grep -q "table cell" || fail "after Find File, the focus is on $(focus)"
want "$(sql "SELECT COUNT(*) FROM album_pictures ap JOIN pictures p ON p.id = ap.picture WHERE p.path LIKE '%/other.jpg'")" 1 "Find File"
k -M ctrl z -m ctrl; sleep 1
want "$(sql "SELECT COUNT(*) FROM album_pictures ap JOIN pictures p ON p.id = ap.picture WHERE p.path LIKE '%/other.jpg'")" 0 "Find File, undone"
mv "$H/cache/viewer/away.png" "$H/Elsewhere/circle.png"; sleep 3
want "$(sql "SELECT COUNT(*) FROM pictures WHERE missing_since IS NOT NULL")" 0 "the file is back"

# One in a folder for temporary files.
( "$B" add-to-album Trip "$H/cache/viewer/temporary.jpg" >/dev/null 2>&1 ) & sleep 2
hears "won't last" "a temporary picture" temporary; shot 65-temporary 0.2
large_and_narrow; shot 66-temporary-narrow-large 0.3; k -k Escape; sleep 1; as_before

# The question before the trash: in how many albums.
go_to Tab "jpg\|png"; k -k Home; go_to Right "boat.jpg"; k -k Delete; sleep 1
hears "in 2 albums" "the trash" trash; shot 67-trash-in-albums 0.2
large_and_narrow; shot 68-trash-narrow-large 0.3; k -k Escape; sleep 1
# The album dialog.
k -M ctrl l -m ctrl; sleep 1; shot 69-album-dialog-narrow-large 0.3; k -k Escape; sleep 0.5; as_before
want "$(files)" "$before" "every file is where it was"

# The library damaged: said at the start, and the backup taken.
pkill -x apertiph; sleep 1
want "$(find "$H/data/apertiph/backups" -name 'library-*.db' | wc -l)" 1 "the day's backup"
sql "PRAGMA wal_checkpoint(TRUNCATE)" >/dev/null
head -c 6000 /dev/zero | tr '\0' x | dd of="$DB" conv=notrunc 2>/dev/null
start; sleep 3; hears "The Library Is Damaged" "a damaged library" damaged; shot 6a-damaged-library 0.2
large_and_narrow; shot 6b-damaged-narrow-large 0.3
press "Go Back to the Backup"; sleep 3; as_before; shot 6c-gone-back 0.3
want "$(sql "SELECT COUNT(*) FROM albums")" 2 "gone back: the albums"
want "$(find "$H/data/apertiph/backups" -name 'damaged-*.db' | wc -l)" 1 "the damaged library is kept"
want "$(files)" "$before" "every file is where it was, at the end"
pkill -x apertiph
grep -i 'critical\|panicked' "$O/apertiph.log" | grep -v gtk_at_context_set_accessible_role && fail "warnings in the log"
rm -rf "$H"
echo done
