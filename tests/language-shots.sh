#!/bin/sh
# Snaps in Swedish (LANGUAGE=sv), in a running Wayland session with its own home:
#   language-shots.sh SNAPS-BINARY PICTURE-FOLDER OUT-FOLDER
# The library and the viewer show the Swedish texts (found by tests/a11y.py), a user's own
# language file goes over the built-in one, and settings.toml's language wins over the system's.
# Needs grim, wtype, python-gobject. Lines starting with FAIL are failed checks.
B=$(realpath "${1:?binary}"); P=$(realpath "${2:?pictures}"); O=${3:?out}; T=$(realpath "$(dirname "$0")")
mkdir -p "$O"; : >"$O/snaps.log"
H=$(mktemp -d /tmp/snaps-home.XXXXXX)
mkdir -p "$H/data/snaps/languages" "$H/cache" "$H/config/snaps" "$H/Pictures"
[ -d ~/.config/gtk-4.0 ] && ln -s ~/.config/gtk-4.0 "$H/config/gtk-4.0"
echo "XDG_PICTURES_DIR=\"$H/Pictures\"" >"$H/config/user-dirs.dirs"
cp "$P"/01-* "$P"/02-* "$H/Pictures/"
pkill -x snaps; sleep 0.5
start() {
    LANGUAGE=${LANG_:-sv} XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" XDG_CONFIG_HOME="$H/config" \
        G_MESSAGES_DEBUG=snaps setsid -f "$B" "$@" >>"$O/snaps.log" 2>&1
}
shot() { sleep "${2:-1}"; grim "$O/snaps-$1.png"; echo "shot $1"; }
fail() { echo "FAIL: $*"; }
has() { python3 "$T/a11y.py" | grep -q "$1" || fail "$2: no “$1”"; }

# A user's own file: one key changed, the rest built in.
printf '[place]\nrecent = "Nyss tillagda"\n' >"$H/data/snaps/languages/sv.toml"
start; sleep 2
has "Dina bilder" "welcome page"
wtype -k Return; shot 90-library-sv 4
has "Alla bilder, 2 bilder" "sidebar"
has "Nyss tillagda" "the user's own file"
has "page tab: 'Mappar'" "tabs"
wtype -k Return; shot 91-viewer-sv 2
has "1 av 2" "viewer"
has "Nästa bild" "viewer bar"
pkill -x snaps; sleep 0.5

# settings.toml's language wins over the system's.
echo 'language = "en"' >"$H/config/snaps/settings.toml"
start; sleep 3
has "All Pictures, 2 pictures" "language = \"en\" in settings.toml"
pkill -x snaps
rm -rf "$H"
echo done
