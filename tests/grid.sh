#!/bin/sh
# The tests that need a real window, named `window_…`: the grid (src/grid/window_tests.rs: what an
# action is for while a menu is open and the list changes, Delete and Undo, the layout in little room),
# the viewer, the messages, and closing the window while there is work to finish. Nothing shows on the desktop:
# the windows are on GTK's broadway backend. Each test has a home, a runtime folder, a D-Bus and a
# hidden screen of its own, and several run at a time (JOBS says how many). Needs dbus-run-session.
# Those named `keys_…` (src/grid/key_tests.rs) need real keys: with cage installed they run in a Wayland
# session without a screen, where tests/keyboard.py presses them, one at a time.
# With an argument, only the tests whose name it matches (a regular expression).
set -e
cd "$(dirname "$0")/.."

# run_in_own_session TEST [COMMAND…]: runs one test in a session of its own. COMMAND starts its screen; without it, GTK's
# broadway backend is used. If the test fails, its output is printed.
run_in_own_session() {
    test_name=$1
    shift
    TEST_HOME=$(mktemp -d) BROADWAY_PID=
    trap '[ -z "$BROADWAY_PID" ] || kill "$BROADWAY_PID"; rm -rf "$TEST_HOME"' EXIT
    mkdir -m 700 "$TEST_HOME/run"
    # There is no accessibility bus, where GTK crashes if asked to announce something.
    cat >"$TEST_HOME/bus.conf" <<END
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=$TEST_HOME/run</listen><policy context="default">
<allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
END
    export HOME="$TEST_HOME" XDG_RUNTIME_DIR="$TEST_HOME/run" XDG_DATA_HOME="$TEST_HOME/data" XDG_CACHE_HOME="$TEST_HOME/cache" \
        XDG_CONFIG_HOME="$TEST_HOME/config" XDG_STATE_HOME="$TEST_HOME/state"
    unset WAYLAND_DISPLAY DISPLAY DBUS_SESSION_BUS_ADDRESS
    if [ $# = 0 ]; then
        gtk4-broadwayd --unixsocket="$TEST_HOME/run/web" :8 >"$TEST_HOME/broadway.log" 2>&1 & BROADWAY_PID=$!
        sleep 1
        export GDK_BACKEND=broadway BROADWAY_DISPLAY=:8
    fi
    # (cage doesn't tell how its program ended.)
    timeout 180 dbus-run-session --config-file="$TEST_HOME/bus.conf" -- \
        "$@" "$APERTIPH_TESTS" --exact "$test_name" --nocapture >"$TEST_HOME/log" 2>&1 || true
    if grep -q '^test result: ok. 1 passed' "$TEST_HOME/log"; then
        echo "ok   $test_name"
    else
        echo "FAIL $test_name"
        cat "$TEST_HOME/log"
        return 1
    fi
}

export GSK_RENDERER=cairo GIO_USE_VFS=local GDK_DEBUG=no-portals APERTIPH_TEST_WINDOW=1
if [ "$1" = --one ]; then
    run_in_own_session "$2"
    exit
fi

APERTIPH_TESTS=$PWD/$(cargo test -p apertiph --no-run 2>&1 | tee /dev/stderr | sed -n 's/^ *Executable .*(\(.*\))$/\1/p' | head -1)
[ -x "$APERTIPH_TESTS" ]
export APERTIPH_TESTS
test_names=$("$APERTIPH_TESTS" --list | sed -n 's/: test$//p' | grep -E "${1:-.}" || true)
# How many tests run at a time. They mostly wait, so half as many as there are processors is enough.
JOBS=${JOBS:-$(($(nproc) / 2 + 1))}
echo "$test_names" | grep '::window_' | xargs -r -P "$JOBS" -n 1 sh tests/grid.sh --one
if ! command -v cage >/dev/null; then
    echo "cage isn't installed: the tests of real keys are skipped"
    exit
fi
export GDK_BACKEND=wayland WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
    APERTIPH_TEST_KEYS="$PWD/tests/keyboard.py"
for test_name in $(echo "$test_names" | grep '::keys_'); do
    (run_in_own_session "$test_name" cage --)
done
