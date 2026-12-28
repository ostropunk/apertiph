#!/bin/sh
# Builds Apertiph's package from the committed main branch of this checkout (APERTIPH_REPO for another)
# and puts it in a local pacman repository, so `sudo pacman -Syu` (or yay) installs and
# updates Apertiph like any other package. The repository (APERTIPH_PACMAN_REPO, default
# /srv/pacman/apertiph) is set up once, see the README. Builds in ~/.cache/apertiph-pkg, so the next
# build only compiles what changed.
set -e
REPO=${APERTIPH_PACMAN_REPO:-/srv/pacman/apertiph}
NAME=$(basename "$REPO")
HERE=$(dirname "$(readlink -f "$0")")
export APERTIPH_REPO=${APERTIPH_REPO:-$(cd "$HERE/../.." && pwd)}
BUILD=${XDG_CACHE_HOME:-$HOME/.cache}/apertiph-pkg
[ -d "$REPO" ] && [ -w "$REPO" ] || {
    echo "$REPO is missing or not yours: set it up once (README, \"On Arch\")" >&2
    exit 1
}
mkdir -p "$BUILD"
cp "$HERE/PKGBUILD" "$BUILD/"
cd "$BUILD"
PKGDEST="$REPO" makepkg -f --noconfirm
pkg=$(ls -t "$REPO"/apertiph-*.pkg.tar.zst | head -1)
repo-add -q -R "$REPO/$NAME.db.tar.zst" "$pkg"
echo "In the repository: $(basename "$pkg"). Install or update: sudo pacman -Syu apertiph"
