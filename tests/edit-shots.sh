#!/bin/sh
# The edit page in a running Wayland session, with its own empty home:
#   edit-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# Hides parts by keys and by dragging, keeps, undoes, discards, rotates and saves a copy, from the
# grid and the viewer, and checks the library, the files and what a screen reader hears. Needs
# grim, wtype, ydotool, magick, python-gobject, Hyprland; types and points into the session, so run
# it in a test machine. Lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; rm -f "$O"/apertiph-8*.png; : >"$O/apertiph.log"
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data" "$H/cache" "$H/config" "$H/Pictures" "$H/Elsewhere"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
cp "$P"/04-* "$P"/07-* "$P"/08-* "$H/Pictures/"; cp "$P"/05-* "$H/Elsewhere/"
n=1; for f in "$H"/Pictures/*; do touch -d "2024-06-$((20 - n)) 12:00" "$f"; n=$((n + 1)); done
J=$(ls "$H"/Pictures/04-*); DB="$H/data/apertiph/library.db"; before=$(md5sum <"$J")
mkdir -p "$H/config/apertiph"; echo "xmp-sidecars = true" >"$H/config/apertiph/settings.toml"
pkill -x apertiph; sleep 0.5
run() {
    LANGUAGE=en XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph \
        setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1
}
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
sql() { python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in c.execute(sys.argv[2])))" "$DB" "$1"; }
want() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
svg() { sql "SELECT svg FROM edits e JOIN pictures p ON p.id=e.picture WHERE p.path LIKE '%/$1-%'"; }
has() { svg "$1" | grep -qF "$2" || fail "$3: no '$2' in $(svg "$1")"; }
k() { wtype "$@"; sleep 0.4; }
hears() { python3 "$T/a11y.py" >"$O/a11y-edit.txt"; grep -qF -- "$1" "$O/a11y-edit.txt" || fail "$2: a screen reader doesn't hear '$1'"; }
hears_not() { python3 "$T/a11y.py" >"$O/a11y-edit.txt"; grep -qF -- "$1" "$O/a11y-edit.txt" && fail "$2: '$1' is there"; }
press() { python3 "$T/a11y.py" --press "$1" || fail "no '$1' to press"; sleep 0.6; }
pgrep -x ydotoold >/dev/null || { sudo setsid -f ydotoold --socket-path=/tmp/ydotool.sock --socket-perm=0666 >/dev/null 2>&1; sleep 1; }
export YDOTOOL_SOCKET=/tmp/ydotool.sock
ret() { ydotool key 28:1 28:0; sleep 1; }
to() { hyprctl dispatch "hl.dsp.cursor.move({x = $1, y = $2})" >/dev/null; ydotool mousemove -x 1 -y 0; sleep 0.2; }

run; sleep 2
k -k Return; sleep 3; k -k Home                  # the grid: 04 (1200x800)
# From the grid: a cover by the keys. In the middle 300x200 at 450,300; two steps right: 12 each.
k e; sleep 1.5
hears "button: 'Done" "edit page"; hears_not "button: 'Undo" "nothing to undo"
k h; k -k Return; k -k Right; k -k Right; sleep 0.5
shot 80-edit-blur 0.5
hears "Blurred part, 1 of 1, 300 × 200 at 474, 300" "cover moved"; hears "button: 'Undo" "undo"
k -M ctrl z -m ctrl; sleep 0.4; hears_not "at 474" "one undo for the held key"
k -M ctrl y -m ctrl; k -M ctrl -k Return -m ctrl; sleep 1
has 04 'x="474"' "Done keeps the cover"
want "$(md5sum <"$J")" "$before" "the file is untouched"
python3 "$T/a11y.py" --focus | grep -q . || fail "no focus after Done"
hears "edited" "the grid"; shot 81-grid-after 0.5
tr -d '\n' <"$J.svg" >"$O/drawing.txt"; grep -q 'href="04-.*x="474"' "$O/drawing.txt" || fail "no drawing next to the picture"

# The viewer shows it; an unfinished change asks.
k -k Return; sleep 2; hears "Edited" "viewer"; shot 82-viewer-edited 0.3
k e; sleep 1.5; k -k space; k -k Delete; k -k Escape; sleep 0.6
hears "Keep your edits?" "Escape with changes"; shot 83-asks 0.3
press "Discard"; sleep 1; has 04 'x="474"' "Discard keeps what was kept"
hears "Edited" "back in the viewer"

# Rotating the file turns the cover: 300x200 at 474,300 in 1200x800 is 200x300 at 300,474.
k r; sleep 2.5; has 04 'x="300" y="474" width="200" height="300"' "rotated"
grep -q 'x="300" y="474"' "$J.svg" || fail "the drawing next to the picture didn't turn"
k e; sleep 1.5; hears_not "has changed" "edits follow the rotated file"; shot 84-rotated 0.3
k -k Escape; sleep 0.8
k -M ctrl z -m ctrl; sleep 2.5; has 04 'x="474" y="300"' "rotated back"

# At once after rotating: the edit page waits for the file.
k r; k e; sleep 2.5; hears_not "has changed" "edit right after rotating"; k -k Escape; sleep 0.6
k -M ctrl z -m ctrl; sleep 2.5

# Remove Edits, and Undo.
k e; sleep 1.5; k -k F10; sleep 0.6; shot 85-menu 0.2; k -k Down; k -k Return; sleep 0.5
k -M ctrl -k Return -m ctrl; sleep 1; want "$(svg 04)" "" "Remove Edits"; [ -e "$J.svg" ] && fail "the drawing is still next to the picture"
k -M ctrl z -m ctrl; sleep 1; has 04 'x="474"' "Undo brings the edits back"; [ -e "$J.svg" ] || fail "Undo brought no drawing back"
k -k Escape; sleep 0.8

# Dragging, on 07 (800x600), solid; the copy has nothing under it.
k -k Right; k e; sleep 1.5; press "Solid"
c=$(python3 "$T/a11y.py" --where "07-circle.png"); x=${c% *}; y=${c#* }
to $((x - 80)) $((y - 60)); ydotool click 0x40; sleep 0.2
to $((x)) $((y)); to $((x + 80)) $((y + 60)); ydotool click 0x80; sleep 1
hears "Covered part, 1 of 1" "dragged"; shot 86-solid 0.3
k -M ctrl s -m ctrl; sleep 2; shot 87-save 0.3; ret; sleep 2
C="$H/Pictures/07-circle edited.png"
if [ -f "$C" ]; then
    want "$(magick "$C" -format '%[pixel:p{400,300}]' info:)" "srgba(0,0,0,1)" "the copy's middle"
    want "$(magick identify -format '%wx%h' "$C")" 800x600 "the copy's size"
else fail "no copy saved"; fi

# Another request meanwhile asks first; so does closing.
run "$H/Elsewhere"/05-*; sleep 1.5; hears "Keep your edits?" "opened from outside"; press "Go On Editing"
hears "Covered part, 1 of 1" "still editing"
k q; sleep 0.8; pgrep -x apertiph >/dev/null || fail "q closed Apertiph with unfinished edits"
hears "Keep your edits?" "closing"; press "Go On Editing"
run "$H/Elsewhere"/05-*; sleep 1.5; press "Keep"; sleep 1.5
has 07 'fill="#000000"' "Keep"; hears "05-plasma" "then the other picture"
# Another program shows the picture with its cover by that file: librsvg's own.
S=$(ls "$H"/Pictures/07-*.svg); rsvg-convert "$S" -o "$O/drawn.png" || fail "rsvg-convert can't draw $S"
want "$(magick "$O/drawn.png" -depth 8 -alpha off -format '%[hex:p{400,300}]' info:)" 000000 "the drawing's cover"
want "$(magick "$O/drawn.png" -depth 8 -alpha off -format '%[hex:p{400,120}]' info:)" "$(magick "${S%.svg}" -depth 8 -alpha off -format '%[hex:p{400,120}]' info:)" "the drawing's picture"

# Outside the library: only a copy.
k e; sleep 1.5; hears_not "button: 'Done" "outside the library"; k h; k -k Return; sleep 0.5
hears "button: 'Save a Copy…" "outside the library"; shot 88-outside 0.3
k -k Escape; k -k Escape; sleep 0.6; hears "Leave without your edits?" "outside"; press "Discard"
k -k Escape; sleep 1

# No Edit for an animated picture.
k -k End; k e; sleep 0.6; hears "Animated pictures can't be edited" "GIF"
# GTK says the first about any page shown again after a screen reader read it (the viewer too).
grep -i 'critical\|panicked' "$O/apertiph.log" | grep -v gtk_at_context_set_accessible_role && fail "warnings in the log"
pkill -x apertiph; rm -rf "$H"
echo done
