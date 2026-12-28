#!/bin/sh
# What asks first, and the settings in ☰, in a running Wayland session with its own home:
#   asking-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Turns each ☰ setting on and off; deletes an album and takes a folder out of the library, each
# cancelled first (Return cancels), then confirmed. Needs grim, wtype and python-gobject; types
# into the session, so run it in a test machine. Lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; : >"$O/apertiph.log"
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config/apertiph" "$H/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
cp "$P"/01-* "$P"/02-* "$H/Pictures/"
DB="$H/data/apertiph/library.db"
env_() { env LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph "$@"; }
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
sql() { python3 -c "import sqlite3,sys; print(sqlite3.connect(sys.argv[1]).execute(sys.argv[2]).fetchone()[0])" "$DB" "$1"; }
k() { wtype "$@"; sleep 0.4; }
press() { python3 "$T/a11y.py" --press "$1" || fail "no $1"; sleep "${2:-1}"; }
want() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }

pkill -x apertiph; sleep 0.5
env_ setsid -f "$B" >>"$O/apertiph.log" 2>&1; sleep 2
k -k Return; sleep 3                 # add Pictures; the grid takes the focus

# Each setting: on, then off again, in the file.
while read -r key label; do
    for v in true false; do
        k -k F10; sleep 0.5; press "$label"
        want "$(sed -n "s/^$key = //p" "$H/config/apertiph/settings.toml")" $v "$label"
        k -k Escape
    done
done <<END
xmp-sidecars Write Sidecar Files
import-move Move When Importing
places-online Look Up Places Online
END

# An album: Return cancels, its button deletes it; the pictures stay.
env_ "$B" add-to-album Trip "$H"/Pictures/* || fail "add-to-album"
env_ "$B" --album Trip; sleep 1
k -k F10; sleep 0.5; press "Delete Album…"; shot 80-delete-album 0.2
k -k Return; sleep 0.6
want "$(sql 'SELECT COUNT(*) FROM albums')" 1 "album after Return"
k -k F10; sleep 0.5; press "Delete Album…"; press "Delete Album"
want "$(sql 'SELECT COUNT(*) FROM albums')" 0 "album after Delete"
want "$(sql 'SELECT COUNT(*) FROM pictures')" 2 "pictures after Delete"

# The folder: the same; its files stay on the disk.
env_ "$B" --folder "$H/Pictures"; sleep 1
press "Remove folder from library"; shot 81-remove-folder 0.2
k -k Return; sleep 0.6
want "$(sql 'SELECT COUNT(*) FROM pictures WHERE missing_since IS NULL')" 2 "folder after Return"
press "Remove folder from library"; press "Remove" 2
# Marked missing, not deleted: their ratings and tags are kept a while.
want "$(sql 'SELECT COUNT(*) FROM roots')" 0 "folders after Remove"
want "$(sql 'SELECT COUNT(*) FROM pictures WHERE missing_since IS NULL')" 0 "pictures after Remove"
want "$(ls "$H/Pictures" | wc -l)" 2 "files on the disk"

pkill -x apertiph
rm -rf "$H"
echo done
