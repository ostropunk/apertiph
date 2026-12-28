#!/bin/sh
# The Crop tool, and keys held down, in a running Wayland session, with its own empty home:
#   crop-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. Crops by the pointer and the keys, rotates and exports
# what is cropped, tiles the edit page with large text, and holds Return and Ctrl+Z down. Checks the
# size a screen reader hears, the library, and the pixels on the screen and in the exported files.
# Needs grim, wtype, ydotool, magick, python-gobject, gsettings, Hyprland (screen scale 1); types and
# points into the session and changes its text size for a while, so run it in a test machine. Lines
# starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; rm -f "$O"/apertiph-5[0-9]-*.png; : >"$O/apertiph.log"
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)        # on disk, not in /tmp: GIO couldn't trash there
mkdir -p "$H/data" "$H/cache" "$H/config/apertiph" "$H/Pictures" "$H/Out"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
echo 'export-size = 0' >"$H/config/apertiph/settings.toml"
# In the grid in this order, the newest first.
n=1; for nr in 07 04 03 05; do
    cp "$P/$nr"-* "$H/Pictures/"; touch -d "2024-06-$((20 - n)) 12:00" "$H/Pictures/$nr"-*; n=$((n + 1)); done
DB="$H/data/apertiph/library.db"
before=$(cd "$H/Pictures" && md5sum -- *)
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
text_size=$(gsettings get org.gnome.desktop.interface text-scaling-factor)
# Whatever happens: no key or button stays down, and the text is as large as it was.
clean_up() {
    ydotool key 28:0 44:0 106:0 29:0; ydotool click 0x80
    gsettings set org.gnome.desktop.interface text-scaling-factor "$text_size"
    pkill -x apertiph; rm -rf "$H"
}
trap clean_up EXIT; trap 'exit 1' INT TERM HUP
pkill -x apertiph; sleep 0.5

run() {
    LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1
}
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
want() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
# Numbers, each at most $1 from the one wanted: near 5 "GOT…" "WANT…" WHAT
near() {
    echo "$2 / $3" | awk -v most="$1" '{ n = (NF - 1) / 2; bad = n < 1 || $(n + 1) != "/"
        for (i = 1; i <= n; i++) { d = $i - $(n + 1 + i); if (d > most || d < -most) bad = 1 } exit bad }' \
        || fail "$4: got '$2', want '$3' (or $1 from it)"
}
sql() { python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in c.execute(sys.argv[2])))" "$DB" "$1"; }
svg() { sql "SELECT svg FROM edits e JOIN pictures p ON p.id=e.picture WHERE p.path LIKE '%/$1-%'"; }
kept() { svg "$1" | grep -o 'viewBox="[^"]*"' | head -1; }
rating() { sql "SELECT rating FROM pictures WHERE path LIKE '%/$1-%'"; }
k() { wtype "$@"; sleep 0.4; }
hears() { python3 "$T/a11y.py" >"$O/a11y-crop.txt"; grep -qF -- "$1" "$O/a11y-crop.txt" || fail "$2: a screen reader doesn't hear '$1'"; }
hears_not() { python3 "$T/a11y.py" >"$O/a11y-crop.txt"; grep -qF -- "$1" "$O/a11y-crop.txt" && fail "$2: a screen reader hears '$1'"; }
press() { python3 "$T/a11y.py" --press "$1" || fail "no '$1' to press"; sleep 0.6; }
focus() { python3 "$T/a11y.py" --focus | tail -1; }
# Presses key $1 until the focus is on what says $2 (a pattern).
go_to() {
    for _ in $(seq 30); do focus | grep -q "$2" && return; k -k "$1"; done
    fail "$1 doesn't reach '$2' (the focus: $(focus))"
}
to_grid() { go_to Tab "'0[0-9]-"; }
# A key held down on a real keyboard, for longer than it takes to repeat (Linux key codes).
hold() { ydotool key "$1:1"; sleep 1.5; ydotool key "$1:0"; sleep 0.8; }
# The crop a screen reader hears: width, height, x, y.
crop() { python3 "$T/a11y.py" | sed -n 's/.*Cropped to \([0-9]*\) × \([0-9]*\) at \([0-9]*\), \([0-9]*\).*/\1 \2 \3 \4/p' | head -1; }
# Apertiph's window: x, y, width, height, whether it floats.
window() {
    hyprctl clients -j | python3 -c 'import json, sys
for c in json.load(sys.stdin):
    if c["class"] == "io.github.ostropunk.Apertiph": print(*c["at"], *c["size"], c["floating"]); break'
}
# 07 is orange behind a dark circle: where its orange shows on the screen, as x y width height. What is
# cropped away is darker, so it doesn't count. (Not what is smaller than 3 pixels.)
orange() {
    # shellcheck disable=SC2046
    set -- $(window)
    grim -g "$1,$2 $3x$4" "$H/window.png"
    # shellcheck disable=SC2046
    set -- "$1" "$2" $(magick "$H/window.png" -alpha off -fuzz 3% -fill black +opaque '#e69875' \
        -fill white -opaque '#e69875' -fuzz 0 -morphology Open Square:3 -trim -format '%X %Y %w %h' info:)
    echo "$(($1 + ${3:-0})) $(($2 + ${4:-0})) ${5:-0} ${6:-0}"
}
to() { hyprctl dispatch "hl.dsp.cursor.move({x = $1, y = $2})" >/dev/null; ydotool mousemove -x 1 -y 0; sleep 0.2; }
# To pixel $1, $2 of 07 (800x600), which is at PX, PY on the screen and PW wide.
to_pixel() { to $((PX + $1 * PW / 800)) $((PY + $2 * PW / 800)); }
# Presses at the first of these pixels and drags through the others.
drag() { to_pixel "$1" "$2"; shift 2; ydotool click 0x40; sleep 0.2
    while [ $# -gt 1 ]; do to_pixel "$1" "$2"; shift 2; done; ydotool click 0x80; sleep 0.8; }

run; sleep 2
k -k Return; sleep 3                             # add Pictures; the grid takes the focus
k -k Home; k -k Return; sleep 1.5                # 07 in the viewer
# shellcheck disable=SC2046
set -- $(orange)
near 6 "$(($3 * 3))" "$(($4 * 4))" "the viewer shows all of 07 (4 to 3)"

# 1. By the pointer, then by Return.
k e; sleep 1.5; k c; sleep 0.5
hears "Not cropped, 800 × 600" "Crop in hand"
# shellcheck disable=SC2046
set -- $(orange); PX=$1; PY=$2; PW=$3
if [ "$PW" -lt 200 ]; then fail "07 isn't found on the screen ($*)"; exit 1; fi
drag 100 100 300 200 500 400
near 8 "$(crop)" "400 300 100 100" "dragged out"
drag 500 400 550 450 600 500
near 8 "$(crop)" "500 400 100 100" "a corner dragged"
drag 300 300 320 310 350 320
near 8 "$(crop)" "500 400 150 120" "the crop dragged"
k -k Delete; hears "Not cropped, 800 × 600" "Delete takes the crop away"
k -k Return; sleep 0.5; hears "Cropped to 400 × 300 at 200, 150" "Return"
near 12 "$(orange)" "$((PX + PW / 4)) $((PY + PW * 3 / 16)) $((PW / 2)) $((PW * 3 / 8))" "what is cropped away is dark"
shot 50-crop 0.3

# 2. By the keys: a step is 8 pixels, with Ctrl one. Then in a shape.
k -M shift -k Right -m shift; k -M shift -k Right -m shift; k -M shift -k Down -m shift; sleep 0.4
hears "Cropped to 416 × 308 at 200, 150" "sized by the keys"
k -k Left; k -k Left; k -k Left; k -k Down; sleep 0.4
hears "Cropped to 416 × 308 at 176, 158" "moved by the keys"
press "1 to 1"; hears "Cropped to 308 × 308 at 230, 158" "a square"
k c; k -M shift -k Right -m shift; sleep 0.4; hears "Cropped to 316 × 316 at 230, 158" "both sides go along"
k -M ctrl -k Left -m ctrl; sleep 0.4; hears "Cropped to 316 × 316 at 229, 158" "one pixel"
shot 51-square 0.3

# 3. Kept: the viewer shows only that, and rotating the file takes the crop along.
k -M ctrl -k Return -m ctrl; sleep 1.5
want "$(kept 07)" 'viewBox="229 158 316 316"' "the crop is kept"
want "$(cd "$H/Pictures" && md5sum -- *)" "$before" "the files are untouched"
# shellcheck disable=SC2046
set -- $(orange)
[ "$3" -gt 100 ] || fail "nothing of 07 in the viewer ($*)"
near 6 "$3" "$4" "the viewer shows only the square"
shot 52-viewer 0.3
k r; sleep 2.5; want "$(kept 07)" 'viewBox="126 229 316 316"' "rotated with its file"
want "$(magick identify -format '%wx%h' "$H"/Pictures/07-*)" 600x800 "07 is rotated"
k -M ctrl z -m ctrl; sleep 2.5; want "$(kept 07)" 'viewBox="229 158 316 316"' "rotated back"

# 4. The next picture has no crop, and the shape is Free: a square, or 3 to 2, wouldn't be 612 × 400.
k -k space; sleep 1.5; k e; sleep 1.5; k c
hears "Not cropped, 1200 × 800" "the next picture"
k -k Return; sleep 0.4; k -M shift -k Right -m shift; sleep 0.4
hears "Cropped to 612 × 400 at 300, 200" "the next picture's shape is Free"
shot 53-next 0.3
k -k Escape; sleep 0.6; press "Discard"; sleep 0.8; want "$(svg 04)" "" "Discard keeps nothing"
k -k Escape; sleep 1

# 5. Exported: only what is left, in full size and smaller.
to_grid; k -k Home; k -k Right; k -k Right; k e; sleep 3        # 03: 5000x3800
k c; k -k Return; sleep 0.5; hears "Cropped to 2500 × 1900 at 1250, 950" "03"
k -M ctrl -k Return -m ctrl; sleep 1.5; want "$(kept 03)" 'viewBox="1250 950 2500 1900"' "03's crop is kept"
to_grid; k -k Home; k -k Menu; sleep 0.5; press "Export…"; sleep 0.5
press "Choose…"; sleep 1
k -M ctrl l -m ctrl; sleep 0.8; k "$H/Out/"; sleep 0.6; ydotool key 28:1 28:0; sleep 1       # the portal's window
for _ in 1 2 3 4 5 6; do python3 "$T/a11y.py" | grep -q "label: '~/.*Out'" && break; sleep 0.5; done
shot 54-export 0.2; press "Export"; sleep 3
E="$H/Out/07-circle.png"
if [ -f "$E" ]; then
    want "$(magick identify -format '%wx%h' "$E")" 316x316 "07 exported: its size"
    # The circle's middle is at 400, 300 of the whole, and its edge 200 from there.
    dark=$(magick -size 316x316 xc:'#e69875' -fill '#2d353b' -draw 'circle 171,142 171,-58' "$H/want.png"
        magick compare -metric RMSE "$H/want.png" "$E" null: 2>&1 | sed 's/.*(\(.*\)).*/\1/')
    echo "$dark" | awk '!/^[0-9.e-]+$/ || $1 > 0.02 { exit 1 }' || fail "07 exported: not the part that was kept ($dark)"
else fail "07 isn't exported: '$(ls "$H/Out")'"; fi
sed -i 's/^export-size.*/export-size = 1280/' "$H/config/apertiph/settings.toml"
grep -q '^export-size = 1280' "$H/config/apertiph/settings.toml" || fail "the smaller size isn't set"
sleep 3; to_grid; k -k Home; k -k Right; k -k Right; k -k Menu; sleep 0.5; press "Export…"; sleep 0.5
press "Export"; sleep 5
E=$(ls "$H"/Out/03-*.jpg 2>/dev/null)
if [ -f "$E" ]; then
    size=$(magick identify -format '%wx%h' "$E")
    case $size in 1280x972|1280x973) ;; *) fail "03 exported: $size, not 1280 wide";; esac
    # How far it is from this part of the original, and (to show that it tells) from all of it.
    off() { magick "$H"/Pictures/03-* $1 +repage -resize "$size!" "$H/want.png"
        magick compare -metric RMSE "$H/want.png" "$E" null: 2>&1 | sed 's/.*(\(.*\)).*/\1/'; }
    part=$(off "-crop 2500x1900+1250+950"); whole=$(off "")
    echo "$part $whole" | awk '!/^[0-9.e-]+ [0-9.e-]+$/ || $1 > 0.025 || $2 < 0.05 { exit 1 }' \
        || fail "03 exported: not the part that was kept ($part from it, $whole from the whole picture)"
else fail "03 isn't exported: '$(ls "$H/Out")'"; fi
want "$(cd "$H/Pictures" && md5sum -- 03-*)" "$(echo "$before" | grep ' 03-')" "03's file is untouched"
sleep 3

# Keys held down. First that they repeat here at all: else the rest would show nothing.
to_grid; k -k Home; hold 106; focus | grep -q "'0[35]-" || fail "Right held goes only to $(focus): do keys repeat here?"
k -k Home; for stars in 1 2 3 4; do k -M ctrl $stars -m ctrl; done; want "$(rating 07)" 4 "rated"
ydotool key 29:1; hold 44; ydotool key 29:0; sleep 0.5
want "$(rating 07)" 3 "Ctrl+Z held takes one step back"
k -M ctrl z -m ctrl; sleep 0.5; want "$(rating 07)" 2 "Ctrl+Z again"
# Return held on Move File to Trash: the question comes up, and stays.
F=$(ls "$H"/Pictures/05-*)
k -k End; k -k Menu; sleep 0.5; go_to Down "'Move File to Trash'"; hold 28
[ -f "$F" ] || fail "Return held answered the question: 05 is in the trash"
hears "to the trash?" "the question stays"; shot 55-question 0.2
ydotool key 28:1 28:0; sleep 1.5
[ -f "$F" ] && fail "Return pressed again doesn't answer the question"
hears_not "to the trash?" "the question is answered"
want "$(ls "$H"/Pictures/0[347]-* | wc -l)" 3 "only 05 is in the trash"

# 6. Text twice as large, in a narrow window and a wide one: Cancel and Done have a line of their own
# in the narrow one, and the focus stays on Cancel.
cancel_line() { # how far below ☰ Cancel is
    c=$(python3 "$T/a11y.py" --where "Cancel"); m=$(python3 "$T/a11y.py" --where "Menu")
    [ -n "$c" ] && [ -n "$m" ] || { fail "$1: no Cancel or no ☰"; return; }
    below=$((${c#* } - ${m#* }))
    if [ "$1" = narrow ]; then [ "$below" -gt 20 ]; else [ "$below" -gt -15 ] && [ "$below" -lt 15 ]; fi \
        || fail "$1: Cancel is $below pixels below ☰"
}
toggle_floating() { hyprctl dispatch 'hl.dsp.window.float({ action = "toggle" })' >/dev/null; sleep 0.5; }
narrow() {
    toggle_floating; hyprctl dispatch 'hl.dsp.window.resize({ x = 440, y = 700 })' >/dev/null; sleep 1.5
    # shellcheck disable=SC2046
    set -- $(window); want "$3 $5" "440 True" "the narrow window"
}
tiled() {
    toggle_floating; sleep 1
    # shellcheck disable=SC2046
    set -- $(window)
    [ "$5" = False ] && [ "$3" -gt 860 ] || fail "the tiled window isn't wide: $*"
}
gsettings set org.gnome.desktop.interface text-scaling-factor 2.0; sleep 1
to_grid; k -k Home; k e; sleep 1.5; k c
cancel_line wide
narrow; cancel_line narrow; hears "button: 'Done'" "narrow"; shot 56-narrow 0.3
go_to Tab "'Cancel'"
tiled; cancel_line wide; focus | grep -q "'Cancel'" || fail "tiled: the focus is on $(focus)"
shot 57-tiled 0.3
narrow; cancel_line narrow; focus | grep -q "'Cancel'" || fail "narrow again: the focus is on $(focus)"
k -k Return; sleep 1; hears_not "button: 'Done'" "Cancel leaves"
want "$(kept 07)" 'viewBox="229 158 316 316"' "Cancel changes nothing"

# GTK says this about any page shown again after a screen reader read it.
grep -i 'critical\|panicked' "$O/apertiph.log" | grep -v gtk_at_context_set_accessible_role && fail "warnings in the log"
echo done
