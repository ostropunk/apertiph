#!/bin/sh
# Closing the window while there is work to finish: a picture just turned, pictures on their way
# from another disk, copies being made (`closing_waits_…` in src/window.rs). Nothing shows on the desktop:
# the window is on GTK's broadway backend (gtk4-broadwayd, on 127.0.0.1), with a home, a runtime
# folder and a D-Bus of its own, and all of it ends with the script. There is no
# accessibility bus, where GTK crashes if asked to announce something. Needs dbus-run-session.
set -e
cd "$(dirname "$0")/.."
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
cargo test --no-run
H=$(mktemp -d)
trap 'kill $BROADWAY 2>/dev/null; rm -rf "$H"' EXIT
mkdir -p -m 700 "$H/run"
cat >"$H/bus.conf" <<END
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=$H/run</listen><policy context="default">
<allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
END
export HOME="$H" XDG_RUNTIME_DIR="$H/run" XDG_DATA_HOME="$H/data" XDG_CACHE_HOME="$H/cache" \
    XDG_CONFIG_HOME="$H/config" XDG_STATE_HOME="$H/state"
unset WAYLAND_DISPLAY DISPLAY DBUS_SESSION_BUS_ADDRESS
gtk4-broadwayd -a 127.0.0.1 -p "${PORT:-18086}" :8 >"$H/broadway.log" 2>&1 & BROADWAY=$!
sleep 1
export GDK_BACKEND=broadway BROADWAY_DISPLAY=:8 GSK_RENDERER=cairo GIO_USE_VFS=local \
    GDK_DEBUG=no-portals SNAPS_TEST_WINDOW=1
# Each in a process of its own: GTK has one thread.
for t in closing_waits_for_the_work closing_waits_for_copies; do
    timeout 120 dbus-run-session --config-file="$H/bus.conf" -- cargo test --offline "$t" -- --nocapture
    rm -rf "$H/data" "$H/cache" "$H/config" "$H/state"
done
