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
H=$(mktemp -d)
LASTING=$(mktemp -d "$PWD/target/commands-test.XXXXXX")
trap 'rm -rf "$H" "$LASTING"' EXIT
mkdir -m 700 "$H/run"
mkdir "$H/pictures"
FAILED=0

# A picture of one pixel.
printf 'P6 1 1 255\nabc' >"$H/pictures/a.ppm"
printf 'P6 1 1 255\nxyz' >"$H/pictures/b.ppm"
cp "$H"/pictures/* "$LASTING"

# clean COMMAND…: with nothing of the user's session, so no screen either.
clean() {
    env -i PATH="$PATH" HOME="$H" XDG_RUNTIME_DIR="$H/run" LANG=C.UTF-8 LANGUAGE="$L" GIO_USE_VFS=local \
        timeout -k 5 30 "$@"
}

# expect NAME STATUS TEXT ARGUMENTS…: runs Apertiph, which ends so and says this (a basic regular expression).
expect() {
    name=$1 status=$2 text=$3
    shift 3
    got=0
    if [ -n "$NO_BUS" ]; then
        clean "$PROGRAM" "$@" >"$H/said" 2>&1 || got=$?
    else
        clean dbus-run-session -- "$PROGRAM" "$@" >"$H/said" 2>&1 || got=$?
    fi
    if [ "$got" = "$status" ] && grep -q -- "$text" "$H/said" && ! grep -qi 'gtk\|failed to open display' "$H/said"; then
        echo "ok   $name"
    else
        echo "FAIL $name: status $got"
        cat "$H/said"
        FAILED=1
    fi
}

for NO_BUS in '' 1; do
    with=${NO_BUS:+", no D-Bus"}
    rm -rf "$H/.local" "$H/marks.toml"
    expect "no backups yet$with" 0 . backups
    L=sv expect "no backups yet, in Swedish$with" 0 'Inga s' backups
    # (The temporary folder isn't a lasting place for pictures, so they are refused there.)
    expect "a picture that won't last$with" 1 'has to ask' add-to-album Trip "$H/pictures/a.ppm"
    expect "into an album$with" 0 Trip add-to-album Trip "$LASTING/a.ppm" "$LASTING/b.ppm"
    expect "export$with" 0 marks.toml export "$H/marks.toml"
    grep -q 'name = "Trip"' "$H/marks.toml" && grep -q 'a\.ppm' "$H/marks.toml" || { echo "FAIL the export's contents$with"; FAILED=1; }
    rm -rf "$H/.local"
    expect "import into an empty library$with" 0 . import "$H/marks.toml"
    expect "export again$with" 0 again.toml export "$H/again.toml"
    grep -q 'name = "Trip"' "$H/again.toml" || { echo "FAIL the import's contents$with"; FAILED=1; }
    expect "no such backup$with" 1 nothing restore nothing
    expect "no such file$with" 1 . import "$H/nothing.toml"
    expect "which album: needs a window$with" 1 'no screen' add-to-album --choose "$LASTING/a.ppm"
    L=sv expect "in Swedish$with" 1 'finns ingen sk' add-to-album --choose "$LASTING/a.ppm"
done

# Apertiph is open on a (hidden) screen, and a command comes from a terminal that has none: the open one
# carries it out.
if command -v gtk4-broadwayd >/dev/null; then
    rm -rf "$H/.local"
    cat >"$H/open.sh" <<'END'
gtk4-broadwayd --unixsocket="$XDG_RUNTIME_DIR/web" :9 >/dev/null 2>&1 & screen=$!
sleep 1
GDK_BACKEND=broadway BROADWAY_DISPLAY=:9 GSK_RENDERER=cairo GDK_DEBUG=no-portals "$1" >/dev/null 2>&1 & open=$!
trap 'kill $open $screen' EXIT
owner() {
    gdbus call --session -d org.freedesktop.DBus -o /org/freedesktop/DBus \
        -m org.freedesktop.DBus.GetConnectionUnixProcessID io.github.ostropunk.Apertiph 2>/dev/null
}
for _ in $(seq 100); do [ -z "$(owner)" ] || break; sleep 0.1; done
echo "open: $(owner), started: $open"
[ "$(owner)" = "(uint32 $open,)" ] || exit 7
"$1" export "$2" || exit 8
"$1" restore nothing && exit 9
kill -0 $open && echo "both answered"
END
    NAME="a command for the open Apertiph"
    if clean dbus-run-session -- sh "$H/open.sh" "$PROGRAM" "$H/open.toml" >"$H/said" 2>&1 &&
        grep -q 'both answered' "$H/said" && [ -s "$H/open.toml" ]; then
        echo "ok   $NAME"
    else
        echo "FAIL $NAME"
        cat "$H/said"
        FAILED=1
    fi
fi
[ "$FAILED" = 0 ]
