#!/bin/sh
# The edit page's tools in a running Wayland session, with its own empty home:
#   edit-tools-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Puts, drags, writes and draws one of each, changes how they look, and checks the library and what
# a screen reader hears. Needs grim, wtype, ydotool, python-gobject, Hyprland; types and points into
# the session, so run it in a test machine. Lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; rm -f "$O"/apertiph-9*.png; : >"$O/apertiph.log"
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config" "$H/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
cp "$P"/07-* "$H/Pictures/"
DB="$H/data/apertiph/library.db"
pkill -x apertiph; sleep 0.5
run() {
    LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1
}
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
sql() { python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in c.execute(sys.argv[2])))" "$DB" "$1"; }
svg() { sql "SELECT svg FROM edits e JOIN pictures p ON p.id=e.picture WHERE p.path LIKE '%/$1-%'"; }
has() { svg "$1" | grep -qF "$2" || fail "$3: no '$2' in $(svg "$1")"; }
k() { wtype "$@"; sleep 0.4; }
hears() { python3 "$T/a11y.py" >"$O/a11y-edit.txt"; grep -qF -- "$1" "$O/a11y-edit.txt" || fail "$2: a screen reader doesn't hear '$1'"; }
press() { python3 "$T/a11y.py" --press "$1" || fail "no '$1' to press"; sleep 0.6; }
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
to() { hyprctl dispatch "hl.dsp.cursor.move({x = $1, y = $2})" >/dev/null; ydotool mousemove -x 1 -y 0; sleep 0.2; }

# Presses at $1, $2 and drags through the points after it, counted from the picture's middle.
drag() { to $((X + $1)) $((Y + $2)); shift 2; ydotool click 0x40; sleep 0.1
    while [ $# -gt 1 ]; do to $((X + $1)) $((Y + $2)); shift 2; done; ydotool click 0x80; sleep 0.6; }
click() { to $((X + $1)) $((Y + $2)); ydotool click 0xC0; sleep 0.6; }
save() { k -M ctrl -k Return -m ctrl; sleep 0.8; }
edit() { k e; sleep 1.2; }

run; sleep 2
k -k Return; sleep 2.5; k -k Home; edit            # 07: 800x600
# By the keys: an arrow in the middle, sized by one step (8 pixels), blue and thick.
k a; k -k Return; k -M shift -k Right -m shift
hears "Arrow, 1 of 1, 208 × 150 at 300, 225" "arrow by the keys"
press "Blue"; press "Large"; shot 90-arrow 0.3
# A text, changed again; one step for each.
k t; k -k Return; sleep 0.4; k "Hej du"; shot 91-writing 0.5; k -k Return; sleep 0.4
hears "Text “Hej du”, 2 of 2" "text by the keys"
k -k Return; sleep 0.4; k "Tack"; k -k Return; sleep 0.4; hears "Text “Tack”, 2 of 2" "text changed"
k -M ctrl z -m ctrl; k -k space; k -k space; hears "Text “Hej du”, 2 of 2" "one undo for a text"
k -M ctrl y -m ctrl
# Nothing written is no text; Escape in the field keeps what is written, and the page.
k -k Return; sleep 0.4; k -k Return; sleep 0.4; hears "Nothing chosen" "an empty text"
c=$(python3 "$T/a11y.py" --where "07-circle.png"); X=${c% *}; Y=${c#* }
click -200 -150; k "Klick"; k -k Escape; sleep 0.5; hears "Text “Klick”, 3 of 3" "text by a click"
# By the pointer: a white ellipse, then freehand twice, the second across the first.
k b; press "Ellipse"; press "White"; drag 60 -160 150 -120 220 -60; hears "Ellipse, 4 of 4" "ellipse"
shot 92-ellipse 0.3
k d; press "Amber"; drag -250 60 -220 100 -180 60 -140 110 -100 60; drag -200 40 -190 90 -180 140
hears "Nothing chosen" "after a freehand line"
# Select: the arrow by its line, moved; then the other way to a square box.
k s; click -58 -45; hears "Arrow, 1 of 6" "a click chooses"
# A key pressed meanwhile waits: else another item would be replaced by this one.
x=$((X - 58)); y=$((Y - 45))
to $x $y; ydotool click 0x40; sleep 0.1; to $x $((y + 20)); k -k space; to $x $((y + 40)); ydotool click 0x80; sleep 0.6
hears "Arrow, 1 of 6" "Space during a drag"; shot 93-moved 0.3
k b; press "Box"; k -k Return; hears "Box, 7 of 7, 200 × 150 at 300, 225" "box by the keys"
k -k Delete; k h; drag -60 150 0 180 60 210; hears "Blurred part, 7 of 7" "a cover among them"
save
has 07 'stroke="#1f5fd0" stroke-width="8"' "blue and large"
has 07 '>Tack</tspan>' "the text"; has 07 '<ellipse class="shape"' "the ellipse"
[ "$(svg 07 | grep -c '<polyline')" = 2 ] || fail "two freehand lines"
[ "$(svg 07 | grep '<polyline' | head -1 | grep -o '[0-9.]* [0-9.]* ' | wc -l)" -ge 3 ] || fail "a line of several points"
svg 07 | grep 'class="arrow"' | grep -q 'M 300 225' && fail "the arrow didn't move"
k -k Return; sleep 1.5; shot 94-viewer 0.3; k -k Escape; sleep 0.5
# Closing while a text is written asks, and keeps it.
edit; k t; k -k Return; sleep 0.4; k "Sist"; hyprctl dispatch 'hl.dsp.window.close()' >/dev/null; sleep 0.8
hears "Keep your edits?" "closing while writing"; press "Keep"; sleep 1
has 07 '>Sist</tspan>' "the last text"
grep -i 'critical\|panicked\|warning' "$O/apertiph.log" | grep -v 'gtk_at_context_set_accessible_role\|gdk_frame_timings' && fail "warnings in the log"
pkill -x apertiph; rm -rf "$H"
echo done
