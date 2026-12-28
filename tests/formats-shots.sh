#!/bin/sh
# Milestone 6 in a running Wayland session, with its own home:
#   formats-shots.sh APERTIPH-BINARY PICTURE-FOLDER RAW-FOLDER OUT-FOLDER
# Shows HEIC, AVIF (made from a test picture with ImageMagick) and the camera RAWs in RAW-FOLDER
# in the viewer; checks their dates in the library; rates everything with XMP sidecars on and
# checks the sidecars; exports, clears the marks, imports and checks they came back. Needs grim,
# wtype, magick, exiftool; types into the session, so run it in a test machine.
# Lines starting with FAIL are failed checks.
PATH=$PATH:/usr/bin/vendor_perl   # exiftool, on Arch
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); R=$(realpath "${3:?raws}"); O=${4:?out}
mkdir -p "$O"; rm -f "$O"/apertiph-6*.png; : >"$O/apertiph.log"
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config/apertiph" "$H/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
echo 'xmp-sidecars = true' >"$H/config/apertiph/settings.toml"
J=$(ls "$P"/01-* | head -1)
cp "$J" "$H/Pictures/"
magick "$J" -resize 50% "$H/Pictures/still.heic"
magick "$J" -resize 50% "$H/Pictures/still.avif"
cp "$R"/*.* "$H/Pictures/"
N=$(ls "$H/Pictures" | wc -l)
DB="$H/data/apertiph/library.db"
sql() { python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in c.execute(sys.argv[2])))" "$DB" "$1"; }
pkill -x apertiph; sleep 0.5
env_() { env LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph "$@"; }
start() { env_ setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1; }
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
k() { wtype "$@"; sleep 0.4; }
want() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }

start; sleep 2
k -k Return; sleep 4                       # add Pictures
want "$(sql 'SELECT COUNT(*) FROM pictures')" "$N" "all pictures in the library"
want "$(sql "SELECT COUNT(*) FROM pictures WHERE taken IS NULL AND path NOT LIKE '%.heic' AND path NOT LIKE '%.avif' AND path NOT LIKE '%/01-%'")" 0 "RAW dates read"
shot 60-grid 3

# Each new kind in the viewer: decoded (the log says so), and a screenshot.
i=61
for f in "$H"/Pictures/still.heic "$H"/Pictures/still.avif "$H"/Pictures/*.raf "$H"/Pictures/*.RAF "$H"/Pictures/*.nef "$H"/Pictures/*.NEF "$H"/Pictures/*.cr2 "$H"/Pictures/*.CR2; do
    [ -e "$f" ] || continue
    start "$f"; sleep 3
    grep -q "$(basename "$f")" "$O/apertiph.log" || fail "viewer: $(basename "$f") not decoded"
    grep -i "$(basename "$f")" "$O/apertiph.log" | grep -iq 'fail\|error\|could' && fail "viewer: $(basename "$f") has an error"
    shot "$i-$(basename "$f" | tr . -)" 0.5
    k i; sleep 1; shot "$i-info" 0.3; k i
    i=$((i + 1))
done
k -k Escape; sleep 1

# Rate all with sidecars on.
k -M ctrl a -m ctrl; k -M ctrl 4 -m ctrl; sleep 2
want "$(sql 'SELECT COUNT(*) FROM pictures WHERE rating = 4')" "$N" "Ctrl+A, Ctrl+4"
for f in "$H"/Pictures/*; do
    case $f in *.xmp) continue;; esac
    [ -e "$f.xmp" ] || { fail "no sidecar for $(basename "$f")"; continue; }
    want "$(exiftool -s3 -Rating "$f.xmp")" 4 "sidecar rating of $(basename "$f")"
done
shot 69-rated

# Export, clear, import.
env_ "$B" export "$O/marks.toml" || fail "export exited non-zero"
want "$(grep -c '^\[\[picture\]\]' "$O/marks.toml")" "$N" "pictures in the export"
pkill -x apertiph; sleep 1
sql 'UPDATE pictures SET rating = 0' >/dev/null
env_ "$B" import "$O/marks.toml" >"$O/import.txt" 2>&1 || fail "import exited non-zero"
cat "$O/import.txt"
want "$(sql 'SELECT COUNT(*) FROM pictures WHERE rating = 4')" "$N" "ratings back after import"
pkill -x apertiph
rm -rf "$H"
echo done
