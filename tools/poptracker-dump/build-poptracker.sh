#!/usr/bin/env bash
# Builds PopTracker v0.35.4 with pins.patch (the AmethystPins() Lua global) under
# ~/.cache/amethyst-m3/PopTracker, per PopTracker's BUILD.md (Ubuntu / Debian, native).
# Installs nothing; prints the binary path. Dependencies: docs/m3-fixtures.md.
set -euo pipefail

TAG=v0.35.4
COMMIT=492845889f0a7cd6ec36496feffc20d7a5ed5f6c
PATCH="$(cd "$(dirname "$0")" && pwd)/pins.patch"
SRC="${AMETHYST_POPTRACKER_SRC:-$HOME/.cache/amethyst-m3/PopTracker}"

for p in sdl2 SDL2_image SDL2_ttf openssl; do
    pkg-config --exists "$p" || { echo "missing build dependency: $p (see docs/m3-fixtures.md)" >&2; exit 1; }
done

if [ ! -d "$SRC/.git" ]; then
    mkdir -p "$(dirname "$SRC")"
    git clone --quiet --depth 1 --branch "$TAG" --recurse-submodules --shallow-submodules \
        https://github.com/black-sliver/PopTracker.git "$SRC"
fi
cd "$SRC"
[ "$(git describe --tags --exact-match HEAD)" = "$TAG" ] || { echo "$SRC is not at $TAG" >&2; exit 1; }
[ "$(git rev-parse HEAD)" = "$COMMIT" ] || { echo "$SRC: $TAG is not $COMMIT" >&2; exit 1; }
if git apply --reverse --check "$PATCH" 2>/dev/null; then
    echo "pins.patch already applied"
else
    git apply "$PATCH"
fi

make native CONF=RELEASE -j"$(nproc)" >&2
BIN="$(ls -d "$SRC"/build/*/poptracker | head -n1)"
[ -x "$BIN" ] || { echo "no binary under $SRC/build" >&2; exit 1; }
echo "$BIN"
