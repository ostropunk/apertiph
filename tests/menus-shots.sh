#!/bin/sh
# The picture menu with quick keys and clicks on a busy machine, the albums' questions in Swedish, and
# going back to a backup with the window open, in a running Wayland session with its own empty home:
#   menus-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. Busy: a program on every processor, and Apertiph stopped while
# the keys and clicks are sent, so that it gets them all at once. Checks what a screen reader hears, and
# the library. Needs grim, wtype, ydotool, python-gobject, gsettings, Hyprland; types into the session and
# changes its text size for a while, so run it in a test machine. Lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(dirname "$0")
mkdir -p "$O"; rm -f "$O"/apertiph-m*.png; : >"$O/apertiph.log"
H=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$H/data/apertiph" "$H/cache/viewer" "$H/config" "$H/Pictures" "$H/Elsewhere"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
for i in 1 2 3 4 5 6; do cp "$P"/04-* "$H/Pictures/p$i.jpg"; printf %s $i >>"$H/Pictures/p$i.jpg"; done
cp "$P"/05-* "$H/Elsewhere/boat.jpg"; cp "$P"/02-* "$H/cache/viewer/temporary.jpg"
DB="$H/data/apertiph/library.db"
export XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" G_MESSAGES_DEBUG=apertiph
export YDOTOOL_SOCKET=/tmp/ydotool.sock
BUSY=
trap 'pkill -CONT -x apertiph; [ -n "$BUSY" ] && kill $BUSY 2>/dev/null; gsettings set org.gnome.desktop.interface text-scaling-factor 1.0' EXIT
pkill -x apertiph; sleep 0.5
start() { setsid -f "$B" "$@" >>"$O/apertiph.log" 2>&1; }
shot() { sleep "${2:-1}"; grim "$O/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
want() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
sql() { python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in c.execute(sys.argv[2])))" "$DB" "$1"; }
k() { wtype "$@"; sleep 0.4; }
tree() { python3 "$T/a11y.py" 2>/dev/null; }
hears() { tree >"$O/a11y-$3.txt"; grep -qF -- "$1" "$O/a11y-$3.txt" || fail "$2: a screen reader doesn't hear '$1'"; }
where() { python3 "$T/a11y.py" --where "$1" 2>/dev/null | tail -1; }
focus() { python3 "$T/a11y.py" --focus | tail -1; }
go_to() {
    for _ in $(seq 40); do focus | grep -q "$2" && return; k -k "$1"; done
    fail "$1 doesn't reach '$2' (the focus: $(focus))"
}
to() {
    hyprctl dispatch "hl.dsp.cursor.move({x = $1, y = $2})" >/dev/null
    ydotool mousemove -x 1 -y 0 >/dev/null; ydotool mousemove -x -1 -y 0 >/dev/null; sleep "${3:-0.3}"
}
ratings() { sql "SELECT group_concat(rating, '') FROM (SELECT rating FROM pictures WHERE path LIKE '%/p_.jpg' ORDER BY path)"; }
float() { hyprctl dispatch 'hl.dsp.window.float({ action = "toggle" })' >/dev/null; sleep 0.6; }
large_and_narrow() {
    gsettings set org.gnome.desktop.interface text-scaling-factor 2.0
    float; hyprctl dispatch 'hl.dsp.window.resize({ x = 440, y = 740 })' >/dev/null; sleep 1.5
}
as_before() { gsettings set org.gnome.desktop.interface text-scaling-factor 1.0; float; sleep 1; }
# What is sent while Apertiph is stopped comes to it all at once.
at_once() { pkill -STOP -x apertiph; sleep 0.2; "$@"; sleep 0.3; pkill -CONT -x apertiph; sleep 1.5; }

python3 -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.execute('CREATE TABLE roots (path TEXT PRIMARY KEY)'); c.execute('INSERT INTO roots VALUES (?)', (sys.argv[2],)); c.commit()" "$DB" "$H/Pictures"
export LANGUAGE=en
"$B" add-to-album Trip "$H"/Pictures/* "$H/Elsewhere/boat.jpg" >/dev/null || fail "add-to-album"
start --album Trip; sleep 4
for _ in $(seq "$(nproc)"); do nice yes >/dev/null & BUSY="$BUSY $!"; done
sleep 1
go_to Tab "table cell"; k -k Home
first=$(focus | grep -o 'p[0-9].jpg\|boat.jpg'); echo "the first: $first"
keys() { wtype -k Menu -k Right -k Down; }
for how in keys "at_once keys" keys "at_once keys"; do
    $how; sleep 0.6
    tree | grep -q "Move File to Trash" || fail "$how: no menu"
    focus | grep -q "table cell" && fail "$how: the focus is in the grid: $(focus)"
    k -k Escape; sleep 0.4
    focus | grep -q "$first" || fail "$how: after the menu the focus is on $(focus)"
    want "$(python3 "$T/a11y.py" --selected)" "selected: 1" "$how: what is chosen"
done
# A right click, and an item of the menu with keys at once: the picture under the pointer.
k -k Home; k -k Right; second=$(focus | grep -o 'p[0-9].jpg\|boat.jpg'); k -k Home
click_and_keys() { ydotool click 0xC1 >/dev/null; wtype -k Down; }
cell() { where "$(tree | grep -o "table cell: '$1[^']*'" | head -1 | cut -d"'" -f2)"; }
xy=$(cell "$second")
[ -n "$xy" ] || fail "no place for $second"
for how in click_and_keys "at_once click_and_keys"; do
    to $xy; $how; sleep 0.8
    tree | grep -q "Move File to Trash" || fail "$how: no menu"
    shot "m0-menu-by-click-$(echo "$how" | tr ' ' '-')" 0.2
    k -k Escape; sleep 0.4
    focus | grep -q "$second" || fail "$how: after the menu the focus is on $(focus), want $second"
done
# Two right clicks, on one and then another: the second closes the menu of the first, which stays chosen.
other=p5.jpg; xy1=$(cell $other)
two_clicks() { to $xy1 0.05; ydotool click 0xC1 >/dev/null; to $xy 0.05; ydotool click 0xC1 >/dev/null; }
at_once two_clicks; shot m1-two-clicks 0.2
if tree | grep -q "Move File to Trash"; then k -k Escape; sleep 0.4; other=$second; fi
focus | grep -q "$other" || fail "two right clicks: the focus is on $(focus), want $other"
want "$(python3 "$T/a11y.py" --selected)" "selected: 1" "two right clicks: what is chosen"
kill $BUSY; BUSY=; pkill -x apertiph; sleep 1

# The questions in Swedish: as they are, and in a narrow window with large text.
export LANGUAGE=sv
start --album Trip; sleep 4
go_to Tab "table cell"; k -k Home; k -k Menu; sleep 0.6
hears "Flytta filen till papperskorgen" "the menu, in Swedish" menu-sv; shot m2-menu-sv 0.2; k -k Escape
question() { # NAME HEARD: the question on screen, then narrow and large
    sleep 0.8; hears "$2" "$1, in Swedish" "$1-sv"; shot "$1-sv" 0.2
    large_and_narrow; shot "$1-sv-narrow-large" 0.3; k -k Escape; sleep 1; as_before
}
go_to Tab "table cell"; k -k Home; k -k Delete; question m3-trash "1 album"
k -M ctrl l -m ctrl; question m4-album-dialog "Trip"
go_to Tab "table cell"; k -k Home; k -k F2; question m5-rename "Avbryt"
( "$B" add-to-album Trip "$H/cache/viewer/temporary.jpg" >/dev/null 2>&1 ) & sleep 1.5
question m6-temporary "temporary.jpg"
mv "$H/Elsewhere/boat.jpg" "$H/away.jpg"; sleep 3
go_to Tab "table cell"; k -k Home; go_to Right "boat.jpg"
hears "filen saknas" "a missing picture, in Swedish" missing-sv
k -k Menu; sleep 0.6; hears "Hitta fil" "its menu, in Swedish" missing-menu-sv; shot m7-missing-menu-sv 0.2; k -k Escape
# Pointed to another, and that undone just after its own file is back.
k -k Menu; sleep 0.6; k -k Return; sleep 2
cp "$P"/07-* "$H/Elsewhere/other.png"
k -M ctrl l -m ctrl; k "$H/Elsewhere/other.png"; sleep 0.4; ydotool key 28:1 28:0; sleep 2.5
focus | grep -q "table cell" || fail "after Find File, the focus is on $(focus)"
mv "$H/away.jpg" "$H/Elsewhere/boat.jpg"; k -M ctrl z -m ctrl; sleep 3
want "$(sql "SELECT p.path LIKE '%/boat.jpg', p.missing_since IS NULL FROM album_pictures ap JOIN pictures p ON p.id = ap.picture WHERE p.path NOT LIKE '%/p_.jpg'")" "1|1" "Find File undone as the file is back"
tree | grep "boat.jpg" | grep -q "saknas" && fail "the file is back, and shows as missing"
tree | grep -q "boat.jpg" || fail "the file is back, and doesn't show"
pkill -x apertiph; sleep 1

# Going back to a backup and forth, with the window open.
export LANGUAGE=en
start; sleep 3
day=$("$B" backups | awk 'NR == 1 { print $1 }'); echo "backups:"; "$B" backups
"$B" add-to-album "Made Later" "$H/Pictures/p1.jpg" >/dev/null; sleep 1.5
hears "Made Later" "a new album" album-later
"$B" restore "$day" || fail "restore"; sleep 2; shot m8-gone-back 0.3
tree | grep -q "Made Later" && fail "gone back: the album made later still shows"
later=$("$B" backups | awk '/before-restore/ { print $1; exit }')
"$B" restore "$later" || fail "restore, forth"; sleep 2
hears "Made Later" "gone forth" gone-forth
n=$("$B" backups | wc -l); "$B" restore "$day" >/dev/null; "$B" restore "$later" >/dev/null; sleep 1
echo "backups: $n, after back and forth again: $("$B" backups | wc -l)"
"$B" add-to-album "Made Last" "$H/Pictures/p2.jpg" >/dev/null || fail "writing after going back"
sleep 1; hears "Made Last" "an album made after going back" album-last
pkill -x apertiph
grep -i 'critical\|panicked' "$O/apertiph.log" | grep -v gtk_at_context_set_accessible_role && fail "warnings in the log"
rm -rf "$H"
echo done
