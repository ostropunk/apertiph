#!/bin/sh
# Walks Apertiph through its screens in a running Wayland session and takes a screenshot of each:
#   screenshots.sh APERTIPH-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. Needs grim and wtype; it types into the session,
# so run it in a test machine, not on a desktop someone is using. Log: OUT-FOLDER/apertiph.log.
PROGRAM=${1:?binary}; PICTURE_FOLDER=${2:?pictures}; OUT_FOLDER=${3:?out}
mkdir -p "$OUT_FOLDER"; rm -f "$OUT_FOLDER"/apertiph-*.png; : >"$OUT_FOLDER/apertiph.log"
pkill -x apertiph; sleep 0.5
start_apertiph() { LANGUAGE=en G_MESSAGES_DEBUG=apertiph setsid -f "$PROGRAM" "$@" >>"$OUT_FOLDER/apertiph.log" 2>&1; }
take_screenshot() { sleep "${2:-1}"; grim "$OUT_FOLDER/apertiph-$1.png"; echo "shot $1"; }
start_apertiph; take_screenshot 0-empty 2
pkill -x apertiph; sleep 0.5
start_apertiph "$PICTURE_FOLDER/03-plasma-5000x3800.jpg"; take_screenshot 1-viewer 2
wtype i; take_screenshot 2-info
wtype i; wtype 1; take_screenshot 3-zoom-100
wtype 0; wtype -k End; wtype -k BackSpace
for frame_number in 1 2 3 4; do take_screenshot 4-gif-$frame_number 0.15; done
wtype -k End; take_screenshot 5-broken
wtype '?'; take_screenshot 6-shortcuts 2
wtype -k Escape; wtype -k Home; wtype f; take_screenshot 7-fullscreen 3
wtype -k Escape
pgrep -x apertiph >/dev/null && echo "still running" || echo "FAIL: apertiph stopped"
grep -i -e critical -e warning "$OUT_FOLDER/apertiph.log" | grep -v -i -e vulkan -e vkEnum -e mesa -e radv
pkill -x apertiph
