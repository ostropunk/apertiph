#!/bin/sh
# Walks Snaps through its screens in a running Wayland session and takes a screenshot of each:
#   screenshots.sh SNAPS-BINARY PICTURE-FOLDER OUT-FOLDER
# PICTURE-FOLDER as made by make-pictures.sh. Needs grim and wtype; it types into the session,
# so run it in a test machine, not on a desktop someone is using. Log: OUT-FOLDER/snaps.log.
B=${1:?binary}; P=${2:?pictures}; O=${3:?out}
mkdir -p "$O"; rm -f "$O"/snaps-*.png; : >"$O/snaps.log"
pkill -x snaps; sleep 0.5
start() { LANGUAGE=en G_MESSAGES_DEBUG=snaps setsid -f "$B" "$@" >>"$O/snaps.log" 2>&1; }
shot() { sleep "${2:-1}"; grim "$O/snaps-$1.png"; echo "shot $1"; }
start; shot 0-empty 2
pkill -x snaps; sleep 0.5
start "$P/03-plasma-5000x3800.jpg"; shot 1-viewer 2
wtype i; shot 2-info
wtype i; wtype 1; shot 3-zoom-100
wtype 0; wtype -k End; wtype -k BackSpace
for n in 1 2 3 4; do shot 4-gif-$n 0.15; done
wtype -k End; shot 5-broken
wtype '?'; shot 6-shortcuts 2
wtype -k Escape; wtype -k Home; wtype f; shot 7-fullscreen 3
wtype -k Escape
pgrep -x snaps >/dev/null && echo "still running" || echo "FAIL: snaps stopped"
grep -i -e critical -e warning "$O/snaps.log" | grep -v -i -e vulkan -e vkEnum -e mesa -e radv
pkill -x snaps
