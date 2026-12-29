#!/bin/sh
# The commands where there is no screen: each with a home and a D-Bus of its own, and then without a
# D-Bus. Nothing of the user's is touched. Needs dbus-run-session. With an argument, that program is tested
# instead of target/debug/apertiph (built first).
set -e
cd "$(dirname "$0")/.."
if [ -n "$1" ]; then
    PROGRAM=$(readlink -f "$1")
else
    cargo build
    PROGRAM=$PWD/target/debug/apertiph
fi
TEST_HOME=$(mktemp -d)
LASTING_FOLDER=$(mktemp -d "$PWD/target/commands-test.XXXXXX")
trap 'rm -rf "$TEST_HOME" "$LASTING_FOLDER"' EXIT
mkdir -m 700 "$TEST_HOME/run"
mkdir "$TEST_HOME/pictures"
HAS_FAILED=0

# A picture of one pixel.
printf 'P6 1 1 255\nabc' >"$TEST_HOME/pictures/a.ppm"
printf 'P6 1 1 255\nxyz' >"$TEST_HOME/pictures/b.ppm"
cp "$TEST_HOME"/pictures/* "$LASTING_FOLDER"

# run_in_clean_session COMMAND…: runs it without anything of the user's session, so without a screen too.
run_in_clean_session() {
    env -i PATH="$PATH" HOME="$TEST_HOME" XDG_RUNTIME_DIR="$TEST_HOME/run" LANG=C.UTF-8 LANGUAGE="$TEST_LANGUAGE" GIO_USE_VFS=local \
        timeout -k 5 30 "$@"
}

# expect_result NAME STATUS TEXT ARGUMENTS…: runs Apertiph, and checks that it ends with STATUS and that its output matches
# TEXT (a basic regular expression).
expect_result() {
    test_name=$1 wanted_status=$2 wanted_text=$3
    shift 3
    got=0
    if [ -n "$NO_BUS" ]; then
        run_in_clean_session "$PROGRAM" "$@" >"$TEST_HOME/said" 2>&1 || got=$?
    else
        run_in_clean_session dbus-run-session -- "$PROGRAM" "$@" >"$TEST_HOME/said" 2>&1 || got=$?
    fi
    if [ "$got" = "$wanted_status" ] && grep -q -- "$wanted_text" "$TEST_HOME/said" && ! grep -qi 'gtk\|failed to open display' "$TEST_HOME/said"; then
        echo "ok   $test_name"
    else
        echo "FAIL $test_name: status $got"
        cat "$TEST_HOME/said"
        HAS_FAILED=1
    fi
}

for NO_BUS in '' 1; do
    bus_note=${NO_BUS:+", no D-Bus"}
    rm -rf "$TEST_HOME/.local" "$TEST_HOME/marks.toml"
    expect_result "no backups yet$bus_note" 0 . backups
    TEST_LANGUAGE=sv expect_result "no backups yet, in Swedish$bus_note" 0 'Inga s' backups
    # (The temporary folder isn't a lasting place for pictures, so they are refused there.)
    expect_result "a picture that won't last$bus_note" 1 'has to ask' add-to-album Trip "$TEST_HOME/pictures/a.ppm"
    expect_result "into an album$bus_note" 0 Trip add-to-album Trip "$LASTING_FOLDER/a.ppm" "$LASTING_FOLDER/b.ppm"
    expect_result "export$bus_note" 0 marks.toml export "$TEST_HOME/marks.toml"
    grep -q 'name = "Trip"' "$TEST_HOME/marks.toml" && grep -q 'a\.ppm' "$TEST_HOME/marks.toml" || { echo "FAIL the export's contents$bus_note"; HAS_FAILED=1; }
    rm -rf "$TEST_HOME/.local"
    expect_result "import into an empty library$bus_note" 0 . import "$TEST_HOME/marks.toml"
    expect_result "export again$bus_note" 0 again.toml export "$TEST_HOME/again.toml"
    grep -q 'name = "Trip"' "$TEST_HOME/again.toml" || { echo "FAIL the import's contents$bus_note"; HAS_FAILED=1; }
    expect_result "no such backup$bus_note" 1 nothing restore nothing
    expect_result "no such file$bus_note" 1 . import "$TEST_HOME/nothing.toml"
    expect_result "which album: needs a window$bus_note" 1 'no screen' add-to-album --choose "$LASTING_FOLDER/a.ppm"
    TEST_LANGUAGE=sv expect_result "in Swedish$bus_note" 1 'finns ingen sk' add-to-album --choose "$LASTING_FOLDER/a.ppm"
done

# Apertiph is open on a (hidden) screen, and a command comes from a terminal that has none: the open one
# carries it out.
if command -v gtk4-broadwayd >/dev/null; then
    rm -rf "$TEST_HOME/.local"
    cat >"$TEST_HOME/open.sh" <<'END'
gtk4-broadwayd --unixsocket="$XDG_RUNTIME_DIR/web" :9 >/dev/null 2>&1 & screen_pid=$!
sleep 1
GDK_BACKEND=broadway BROADWAY_DISPLAY=:9 GSK_RENDERER=cairo GDK_DEBUG=no-portals "$1" >/dev/null 2>&1 & apertiph_pid=$!
trap 'kill $apertiph_pid $screen_pid' EXIT
owner() {
    gdbus call --session -d org.freedesktop.DBus -o /org/freedesktop/DBus \
        -m org.freedesktop.DBus.GetConnectionUnixProcessID io.github.ostropunk.Apertiph 2>/dev/null
}
for _ in $(seq 100); do [ -z "$(owner)" ] || break; sleep 0.1; done
echo "open: $(owner), started: $apertiph_pid"
[ "$(owner)" = "(uint32 $apertiph_pid,)" ] || exit 7
"$1" export "$2" || exit 8
"$1" restore nothing && exit 9
kill -0 $apertiph_pid && echo "both answered"
END
    TEST_NAME="a command for the open Apertiph"
    if run_in_clean_session dbus-run-session -- sh "$TEST_HOME/open.sh" "$PROGRAM" "$TEST_HOME/open.toml" >"$TEST_HOME/said" 2>&1 &&
        grep -q 'both answered' "$TEST_HOME/said" && [ -s "$TEST_HOME/open.toml" ]; then
        echo "ok   $TEST_NAME"
    else
        echo "FAIL $TEST_NAME"
        cat "$TEST_HOME/said"
        HAS_FAILED=1
    fi
fi
[ "$HAS_FAILED" = 0 ]
