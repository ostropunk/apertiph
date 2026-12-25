#!/bin/sh
# The tests that need a real window, named `window_…`: the grid (src/grid/window_tests.rs: what an
# action is for while a menu is open and the list changes, Delete and Undo, the layout in little room),
# the viewer and the messages. Nothing shows on the desktop: the windows are on GTK's broadway backend
# (gtk4-broadwayd, on 127.0.0.1), with a home, a runtime folder and a D-Bus of their own, and all of it
# ends with the script. Needs dbus-run-session.
# Those named `keys_…` (src/grid/key_tests.rs) need real keys: with cage installed they run in a Wayland
# session without a screen, where tests/keyboard.py presses them.
# With an argument, only the tests whose name it matches (a regular expression).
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
gtk4-broadwayd -a 127.0.0.1 -p "${PORT:-18087}" :9 >"$H/broadway.log" 2>&1 & BROADWAY=$!
sleep 1
export GDK_BACKEND=broadway BROADWAY_DISPLAY=:9 GSK_RENDERER=cairo GIO_USE_VFS=local \
    GDK_DEBUG=no-portals SNAPS_TEST_WINDOW=1
tests=$(cargo test --offline -- --list 2>/dev/null | sed -n 's/: test$//p' | grep -E "${1:-.}" || true)

# run TEST [COMMAND…]: the test, in a session that COMMAND starts.
run() {
    t=$1
    shift
    timeout 180 dbus-run-session --config-file="$H/bus.conf" -- \
        "$@" cargo test --offline -- --exact "$t" --nocapture
    # The next has a library of its own.
    rm -rf "$H/data" "$H/cache" "$H/config" "$H/state"
}
for t in $(echo "$tests" | grep '::window_'); do
    run "$t"
done
if ! command -v cage >/dev/null; then
    echo "cage isn't installed: the tests of real keys are skipped"
    exit
fi
export GDK_BACKEND=wayland WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
    SNAPS_TEST_KEYS="$PWD/tests/keyboard.py"
for t in $(echo "$tests" | grep '::keys_'); do
    # (cage doesn't tell how its program ended.)
    run "$t" cage -- 2>&1 | tee "$H/keys.log"
    grep -q '^test result: ok' "$H/keys.log"
done
