#!/usr/bin/env bash
# Writes a PopTracker user override that is a pack's own script plus the Amethyst dump block.
#   make-override.sh <pack.zip|pack dir> <pack uid> <pack file> <out dir>
# Output: <out dir>/<uid>/<pack file> = the pack file, byte for byte, then dump.lua.
# A .lua target also gets the same content as <name>.LUA: PopTracker's `require` tries .LUA
# first (src/luasandbox/require.h) and zip lookups ignore case (src/core/zip.cpp, miniz
# flags 0), so without it the pack's own zipped file wins over the override's .lua.
# Pick the last script the pack's init loads, so LOCATION_MAPPING and Tracker exist.
# Nothing is written outside <out dir>. See docs/m2-fixtures.md.
set -euo pipefail

if [ $# -ne 4 ]; then
    echo "usage: $0 <pack.zip|pack dir> <pack uid> <pack file> <out dir>" >&2
    exit 2
fi
src=$1 uid=$2 file=$3 out=$4
dump_lua="$(dirname "$0")/dump.lua"

case "$file" in /* | *..*) echo "pack file must be a relative path inside the pack: $file" >&2; exit 2 ;; esac
case "$uid" in */* | *..* | '') echo "bad pack uid: $uid" >&2; exit 2 ;; esac

# The pack root is the source itself or its single top-level folder (like PopTracker).
if [ -d "$src" ]; then
    mapfile -t hits < <(cd "$src" && ls -d -- "$file" */"$file" 2>/dev/null)
elif [ -f "$src" ]; then
    mapfile -t hits < <(unzip -Z1 "$src" | awk -v f="$file" '$0 == f || substr($0, index($0, "/") + 1) == f && index($0, "/")')
else
    echo "no such pack: $src" >&2
    exit 1
fi
if [ ${#hits[@]} -ne 1 ]; then
    echo "expected one '$file' in $src, found ${#hits[@]}: ${hits[*]:-}" >&2
    exit 1
fi

dest="$out/$uid/$file"
mkdir -p "$(dirname "$dest")"
if [ -d "$src" ]; then
    cat -- "$src/${hits[0]}" "$dump_lua" >"$dest"
else
    { unzip -p "$src" "${hits[0]}"; cat -- "$dump_lua"; } >"$dest"
fi
echo "$dest"
case "$dest" in *.lua)
    cp -- "$dest" "${dest%.lua}.LUA"
    echo "${dest%.lua}.LUA" ;;
esac
