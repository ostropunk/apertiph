#!/bin/sh
# Apertiph in Swedish (LANGUAGE=sv), in a running Wayland session with its own home:
#   language-shots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# The library and the viewer show the Swedish texts (found by tests/a11y.py), a user's own
# language file goes over the built-in one, and settings.toml's language wins over the system's.
# Needs grim, wtype, python-gobject. Lines starting with FAIL are failed checks.
PROGRAM=$(realpath "${1:?binary}"); PICTURE_FOLDER=$(realpath "${2:?pictures}"); OUT_FOLDER=${3:?out}; TESTS_FOLDER=$(realpath "$(dirname "$0")")
mkdir -p "$OUT_FOLDER"; : >"$OUT_FOLDER/apertiph.log"
TEST_HOME=$(mktemp -d /tmp/apertiph-home.XXXXXX)
mkdir -p "$TEST_HOME/data/apertiph/languages" "$TEST_HOME/cache" "$TEST_HOME/config/apertiph" "$TEST_HOME/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$TEST_HOME/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$TEST_HOME/Pictures\"" >"$TEST_HOME/config/user-dirs.dirs"
cp "$PICTURE_FOLDER"/01-* "$PICTURE_FOLDER"/02-* "$TEST_HOME/Pictures/"
pkill -x apertiph; sleep 0.5
start_apertiph() {
    LANGUAGE=${LANG_:-sv} XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" XDG_CONFIG_HOME="$TEST_HOME/config" \
        G_MESSAGES_DEBUG=apertiph setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1
}
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
expect_heard() { python3 "$TESTS_FOLDER/a11y.py" | grep -q "$1" || fail "$2: no “$1”"; }

# A user's own file: one key changed, the rest built in.
printf '[place]\nrecent = "Nyss tillagda"\n' >"$TEST_HOME/data/apertiph/languages/sv.toml"
start_apertiph; sleep 2
expect_heard "Dina bilder" "welcome page"
wtype -k Return; take_screenshot 90-library-sv 4
expect_heard "Alla bilder, 2 bilder" "sidebar"
expect_heard "Nyss tillagda" "the user's own file"
expect_heard "page tab: 'Mappar'" "tabs"
wtype -k Return; take_screenshot 91-viewer-sv 2
expect_heard "1 av 2" "viewer"
expect_heard "Nästa bild" "viewer bar"
pkill -x apertiph; sleep 0.5

# settings.toml's language wins over the system's.
echo 'language = "en"' >"$TEST_HOME/config/apertiph/settings.toml"
start_apertiph; sleep 3
expect_heard "All Pictures, 2 pictures" "language = \"en\" in settings.toml"
pkill -x apertiph
rm -rf "$TEST_HOME"
echo done
