#!/bin/sh
# Builds Snaps' package from the committed main branch of ~/src/snaps (SNAPS_REPO for another
# checkout) and puts it in a local pacman repository, so `sudo pacman -Syu` (or yay) installs and
# updates Snaps like any other package. The repository (SNAPS_PACMAN_REPO, default
# /srv/pacman/snaps) is set up once, see the README. Builds in ~/.cache/snaps-pkg, so the next
# build only compiles what changed.
set -e
REPO=${SNAPS_PACMAN_REPO:-/srv/pacman/snaps}
HERE=$(dirname "$(readlink -f "$0")")
BUILD=${XDG_CACHE_HOME:-$HOME/.cache}/snaps-pkg
[ -d "$REPO" ] && [ -w "$REPO" ] || {
    echo "$REPO is missing or not yours: set it up once (README, \"On Arch\")" >&2
    exit 1
}
mkdir -p "$BUILD"
cp "$HERE/PKGBUILD" "$BUILD/"
cd "$BUILD"
PKGDEST="$REPO" makepkg -f --noconfirm
pkg=$(ls -t "$REPO"/snaps-*.pkg.tar.zst | head -1)
repo-add -q -R "$REPO/snaps.db.tar.zst" "$pkg"
echo "In the repository: $(basename "$pkg"). Install or update: sudo pacman -Syu snaps"
