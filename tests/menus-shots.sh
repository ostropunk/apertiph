#!/bin/sh
# The picture menu with quick keys and clicks on a busy machine, the albums' questions in Swedish, and
# going back to a backup with the window open, in a running Wayland session with its own empty home:
#   menus-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. Busy: a program on every processor, and Apertiph stopped while
# the keys and clicks are sent, so that it gets them all at once. Checks what a screen reader hears, and
# the library. Needs grim, wtype, ydotool, python-gobject, gsettings, Hyprland; types into the session and
# changes its text size for a while, so run it in a test machine. Lines starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(dirname "$0")
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-m*.png; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d ~/.cache/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data/apertiph" "$TEST_HOME/cache/viewer" "$TEST_HOME/config" "$TEST_HOME/Pictures" "$TEST_HOME/Elsewhere"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
for picture_number in 1 2 3 4 5 6; do cp "$PICTURE_FOLDER"/04-* "$TEST_HOME/Pictures/p$picture_number.jpg"; printf %s $picture_number >>"$TEST_HOME/Pictures/p$picture_number.jpg"; done
cp "$PICTURE_FOLDER"/05-* "$TEST_HOME/Elsewhere/boat.jpg"; cp "$PICTURE_FOLDER"/02-* "$TEST_HOME/cache/viewer/temporary.jpg"
LIBRARY_FILE="$TEST_HOME/data/apertiph/library.db"
export XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" G_MESSAGES_DEBUG=apertiph
export YDOTOOL_SOCKET=/tmp/ydotool.sock
BUSY_PIDS=
trap 'pkill -CONT -x apertiph; [ -n "$BUSY_PIDS" ] && kill $BUSY_PIDS 2>/dev/null; gsettings set org.gnome.desktop.interface text-scaling-factor 1.0' EXIT
pkill -x apertiph; sleep 0.5
start_apertiph() { setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1; }
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
expect_equal() { [ "$1" = "$2" ] || fail "$3: got '$1', want '$2'"; }
query_library() { python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); print('\n'.join('|'.join(map(str,r)) for r in conn.execute(sys.argv[2])))" "$LIBRARY_FILE" "$1"; }
press_keys() { wtype "$@"; sleep 0.4; }
accessibility_tree() { python3 "$TESTS_FOLDER/a11y.py" 2>/dev/null; }
expect_heard() { accessibility_tree >"$OUT_FOLDER/a11y-$3.txt"; grep -qF -- "$1" "$OUT_FOLDER/a11y-$3.txt" || fail "$2: a screen reader doesn't hear '$1'"; }
middle_of() { python3 "$TESTS_FOLDER/a11y.py" --where "$1" 2>/dev/null | tail -1; }
focused_part() { python3 "$TESTS_FOLDER/a11y.py" --focus | tail -1; }
press_until_focus_on() {
    for _ in $(seq 40); do focused_part | grep -q "$2" && return; press_keys -k "$1"; done
    fail "$1 doesn't reach '$2' (the focus: $(focused_part))"
}
move_pointer_to() {
    hyprctl dispatch "hl.dsp.cursor.move({x = $1, y = $2})" >/dev/null
    ydotool mousemove -x 1 -y 0 >/dev/null; ydotool mousemove -x -1 -y 0 >/dev/null; sleep "${3:-0.3}"
}
all_ratings() { query_library "SELECT group_concat(rating, '') FROM (SELECT rating FROM pictures WHERE path LIKE '%/p_.jpg' ORDER BY path)"; }
toggle_floating() { hyprctl dispatch 'hl.dsp.window.float({ action = "toggle" })' >/dev/null; sleep 0.6; }
make_narrow_with_large_text() {
    gsettings set org.gnome.desktop.interface text-scaling-factor 2.0
    toggle_floating; hyprctl dispatch 'hl.dsp.window.resize({ x = 440, y = 740 })' >/dev/null; sleep 1.5
}
restore_window() { gsettings set org.gnome.desktop.interface text-scaling-factor 1.0; toggle_floating; sleep 1; }
# What is sent while Apertiph is stopped comes to it all at once.
send_all_at_once() { pkill -STOP -x apertiph; sleep 0.2; "$@"; sleep 0.3; pkill -CONT -x apertiph; sleep 1.5; }

python3 -c "import sqlite3,sys; conn=sqlite3.connect(sys.argv[1]); conn.execute('CREATE TABLE roots (path TEXT PRIMARY KEY)'); conn.execute('INSERT INTO roots VALUES (?)', (sys.argv[2],)); conn.commit()" "$LIBRARY_FILE" "$TEST_HOME/Pictures"
export LANGUAGE=en
"$PROGRAM" add-to-album Trip "$TEST_HOME"/Pictures/* "$TEST_HOME/Elsewhere/boat.jpg" >/dev/null || fail "add-to-album"
start_apertiph --album Trip; sleep 4
for _ in $(seq "$(nproc)"); do nice yes >/dev/null & BUSY_PIDS="$BUSY_PIDS $!"; done
sleep 1
press_until_focus_on Tab "table cell"; press_keys -k Home
first_picture=$(focused_part | grep -o 'p[0-9].jpg\|boat.jpg'); echo "the first: $first_picture"
press_menu_keys() { wtype -k Menu -k Right -k Down; }
for way_to_press in press_menu_keys "send_all_at_once press_menu_keys" press_menu_keys "send_all_at_once press_menu_keys"; do
    $way_to_press; sleep 0.6
    accessibility_tree | grep -q "Move File to Trash" || fail "$way_to_press: no menu"
    focused_part | grep -q "table cell" && fail "$way_to_press: the focus is in the grid: $(focused_part)"
    press_keys -k Escape; sleep 0.4
    focused_part | grep -q "$first_picture" || fail "$way_to_press: after the menu the focus is on $(focused_part)"
    expect_equal "$(python3 "$TESTS_FOLDER/a11y.py" --selected)" "selected: 1" "$way_to_press: what is chosen"
done
# A right click, and an item of the menu with keys at once: the picture under the pointer.
press_keys -k Home; press_keys -k Right; second_picture=$(focused_part | grep -o 'p[0-9].jpg\|boat.jpg'); press_keys -k Home
right_click_and_press_down() { ydotool click 0xC1 >/dev/null; wtype -k Down; }
middle_of_cell() { middle_of "$(accessibility_tree | grep -o "table cell: '$1[^']*'" | head -1 | cut -d"'" -f2)"; }
point=$(middle_of_cell "$second_picture")
[ -n "$point" ] || fail "no place for $second_picture"
for way_to_press in right_click_and_press_down "send_all_at_once right_click_and_press_down"; do
    move_pointer_to $point; $way_to_press; sleep 0.8
    accessibility_tree | grep -q "Move File to Trash" || fail "$way_to_press: no menu"
    take_screenshot "m0-menu-by-click-$(echo "$way_to_press" | tr ' ' '-')" 0.2
    press_keys -k Escape; sleep 0.4
    focused_part | grep -q "$second_picture" || fail "$way_to_press: after the menu the focus is on $(focused_part), want $second_picture"
done
# Two right clicks, on one and then another: the second closes the menu of the first, which stays chosen.
other_picture=p5.jpg; other_point=$(middle_of_cell $other_picture)
right_click_twice() { move_pointer_to $other_point 0.05; ydotool click 0xC1 >/dev/null; move_pointer_to $point 0.05; ydotool click 0xC1 >/dev/null; }
send_all_at_once right_click_twice; take_screenshot m1-two-clicks 0.2
if accessibility_tree | grep -q "Move File to Trash"; then press_keys -k Escape; sleep 0.4; other_picture=$second_picture; fi
focused_part | grep -q "$other_picture" || fail "two right clicks: the focus is on $(focused_part), want $other_picture"
expect_equal "$(python3 "$TESTS_FOLDER/a11y.py" --selected)" "selected: 1" "two right clicks: what is chosen"
kill $BUSY_PIDS; BUSY_PIDS=; pkill -x apertiph; sleep 1

# The questions in Swedish: as they are, and in a narrow window with large text.
export LANGUAGE=sv
start_apertiph --album Trip; sleep 4
press_until_focus_on Tab "table cell"; press_keys -k Home; press_keys -k Menu; sleep 0.6
expect_heard "Flytta filen till papperskorgen" "the menu, in Swedish" menu-sv; take_screenshot m2-menu-sv 0.2; press_keys -k Escape
check_question() { # NAME HEARD: the question on screen, then narrow and large
    sleep 0.8; expect_heard "$2" "$1, in Swedish" "$1-sv"; take_screenshot "$1-sv" 0.2
    make_narrow_with_large_text; take_screenshot "$1-sv-narrow-large" 0.3; press_keys -k Escape; sleep 1; restore_window
}
press_until_focus_on Tab "table cell"; press_keys -k Home; press_keys -k Delete; check_question m3-trash "1 album"
press_keys -M ctrl l -m ctrl; check_question m4-album-dialog "Trip"
press_until_focus_on Tab "table cell"; press_keys -k Home; press_keys -k F2; check_question m5-rename "Avbryt"
( "$PROGRAM" add-to-album Trip "$TEST_HOME/cache/viewer/temporary.jpg" >/dev/null 2>&1 ) & sleep 1.5
check_question m6-temporary "temporary.jpg"
mv "$TEST_HOME/Elsewhere/boat.jpg" "$TEST_HOME/away.jpg"; sleep 3
press_until_focus_on Tab "table cell"; press_keys -k Home; press_until_focus_on Right "boat.jpg"
expect_heard "filen saknas" "a missing picture, in Swedish" missing-sv
press_keys -k Menu; sleep 0.6; expect_heard "Hitta fil" "its menu, in Swedish" missing-menu-sv; take_screenshot m7-missing-menu-sv 0.2; press_keys -k Escape
# Pointed to another, and that undone just after its own file is back.
press_keys -k Menu; sleep 0.6; press_keys -k Return; sleep 2
cp "$PICTURE_FOLDER"/07-* "$TEST_HOME/Elsewhere/other.png"
press_keys -M ctrl l -m ctrl; press_keys "$TEST_HOME/Elsewhere/other.png"; sleep 0.4; ydotool key 28:1 28:0; sleep 2.5
focused_part | grep -q "table cell" || fail "after Find File, the focus is on $(focused_part)"
mv "$TEST_HOME/away.jpg" "$TEST_HOME/Elsewhere/boat.jpg"; press_keys -M ctrl z -m ctrl; sleep 3
expect_equal "$(query_library "SELECT p.path LIKE '%/boat.jpg', p.missing_since IS NULL FROM album_pictures ap JOIN pictures p ON p.id = ap.picture WHERE p.path NOT LIKE '%/p_.jpg'")" "1|1" "Find File undone as the file is back"
accessibility_tree | grep "boat.jpg" | grep -q "saknas" && fail "the file is back, and shows as missing"
accessibility_tree | grep -q "boat.jpg" || fail "the file is back, and doesn't show"
pkill -x apertiph; sleep 1

# Going back to a backup and forth, with the window open.
export LANGUAGE=en
start_apertiph; sleep 3
days_backup=$("$PROGRAM" backups | awk 'NR == 1 { print $1 }'); echo "backups:"; "$PROGRAM" backups
"$PROGRAM" add-to-album "Made Later" "$TEST_HOME/Pictures/p1.jpg" >/dev/null; sleep 1.5
expect_heard "Made Later" "a new album" album-later
"$PROGRAM" restore "$days_backup" || fail "restore"; sleep 2; take_screenshot m8-gone-back 0.3
accessibility_tree | grep -q "Made Later" && fail "gone back: the album made later still shows"
later_backup=$("$PROGRAM" backups | awk '/before-restore/ { print $1; exit }')
"$PROGRAM" restore "$later_backup" || fail "restore, forth"; sleep 2
expect_heard "Made Later" "gone forth" gone-forth
backup_count=$("$PROGRAM" backups | wc -l); "$PROGRAM" restore "$days_backup" >/dev/null; "$PROGRAM" restore "$later_backup" >/dev/null; sleep 1
echo "backups: $backup_count, after back and forth again: $("$PROGRAM" backups | wc -l)"
"$PROGRAM" add-to-album "Made Last" "$TEST_HOME/Pictures/p2.jpg" >/dev/null || fail "writing after going back"
sleep 1; expect_heard "Made Last" "an album made after going back" album-last
pkill -x apertiph
grep -i 'critical\|panicked' "$OUT_FOLDER/apertiph.log" | grep -v gtk_at_context_set_accessible_role && fail "warnings in the log"
rm -rf "$TEST_HOME"
echo done
