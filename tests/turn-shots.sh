#!/bin/sh
# Turning files in a running Wayland session, with its own home, driven by the keyboard:
#   turn-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Turns pictures in the grid and the viewer, undoes, and checks the files on disk (their size and
# orientation tag, with ImageMagick); checks the Open items moved into the ☰ menus. Needs grim,
# wtype, ydotool, magick, python-gobject; types into the session, so run it in a test machine.
# Lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; rm -f "$O"/apertiph-3*.png; : >"$O/apertiph.log"
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config" "$H/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
cp "$P"/01-* "$P"/04-* "$P"/06-* "$P"/07-* "$P"/08-* "$H/Pictures/"
# Dates in a known order: 01 newest.
n=1; for f in "$H"/Pictures/*; do touch -d "2024-06-$((20 - n)) 12:00" "$f"; n=$((n + 1)); done
J1=$(ls "$H"/Pictures/01-*); J4=$(ls "$H"/Pictures/04-*); W=$(ls "$H"/Pictures/06-*)
PN=$(ls "$H"/Pictures/07-*); G=$(ls "$H"/Pictures/08-*)
pkill -x apertiph; sleep 0.5
start() {
    LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1
}
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
k() { wtype "$@"; sleep 0.4; }
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
shift_r() { ydotool key 42:1 19:1 19:0 42:0; sleep 0.4; }   # wtype's keymap loses Shift
size() { magick identify -format '%wx%h' "$1[0]"; }
orient() { magick identify -format '%[orientation]' "$1[0]"; }
want() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
gif_before=$(md5sum <"$G")

start; sleep 2
k -k Return; sleep 3                       # add Pictures; the grid takes the focus
k -k Home                                  # 01 (6000x4000)
k r; sleep 2
want "$(size "$J1")" 4000x6000 "grid r: 01 turned right"
case $(orient "$J1") in TopLeft|Undefined) ;; *) fail "grid r: orientation not normal after";; esac
shot 30-grid-turned 0.5
k -M ctrl z -m ctrl; sleep 2
want "$(size "$J1")" 6000x4000 "Ctrl+z: 01 back"

k -M ctrl a -m ctrl; shift_r; sleep 4      # all to the left
want "$(size "$J1")" 4000x6000 "Shift+r all: 01"
want "$(size "$J4")" 800x1200 "Shift+r all: 04"
want "$(size "$PN")" 600x800 "Shift+r all: 07 (PNG)"
want "$(orient "$W")" LeftBottom "Shift+r all: 06 (lossy WebP, tag)"
want "$(size "$W")" 1600x1000 "Shift+r all: 06 pixels untouched"
want "$(md5sum <"$G")" "$gif_before" "Shift+r all: the GIF untouched"
shot 31-grid-all-left 0.3
k -M ctrl z -m ctrl; sleep 4
want "$(size "$J1")" 6000x4000 "undo all: 01"
want "$(size "$PN")" 800x600 "undo all: 07"
want "$(orient "$W")" TopLeft "undo all: 06"
shot 32-grid-back 1

# The viewer: three quick turns make one write; moving on writes at once.
k -k Home; k -k Return; sleep 2
k r; k r; k r; sleep 0.3
want "$(size "$J1")" 6000x4000 "viewer: not written while the keys go on"
sleep 2
want "$(size "$J1")" 4000x6000 "viewer r r r: 01 turned left in the end"
shot 33-viewer-turned 0.3
k -k space; sleep 1.5                      # 04
k r; k -k space; sleep 2                   # moving on writes it
want "$(size "$J4")" 800x1200 "viewer: r then next turned 04"
k -k BackSpace; sleep 1.5
shot 34-viewer-back-to-04 0.5
python3 "$T/a11y.py" >"$O/a11y-turn-viewer.txt"
grep -q "button 'Open picture'" "$O/a11y-turn-viewer.txt" && fail "viewer header still has an Open button"
k -k F10; sleep 0.8; shot 35-viewer-menu 0.3
python3 "$T/a11y.py" >"$O/a11y-turn-menu.txt"
grep -q "Open Picture" "$O/a11y-turn-menu.txt" || fail "the viewer's ☰ has no Open Picture…"
k -k Escape; k -k Escape; sleep 1
k -k F10; sleep 0.8; shot 36-grid-menu 0.3
python3 "$T/a11y.py" >"$O/a11y-turn-grid-menu.txt"
grep -q "Open Folder" "$O/a11y-turn-grid-menu.txt" || fail "the grid's ☰ has no Open Folder…"
k -k Escape
grep -i 'critical\|panicked' "$O/apertiph.log" && fail "warnings in the log"
pkill -x apertiph; rm -rf "$H"
echo done
