#!/usr/bin/env bash
set -euo pipefail

# Draws the icons of the application from the mark of the project. Needs rsvg-convert and python3, and
# iconutil of macOS.
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

draw() {
  rsvg-convert --width "$1" --height "$1" "$2" --output "$3"
}

# macOS wants air around the shape.
sed -e 's/viewBox="0 0 512 512"/viewBox="-62 -62 636 636"/' ../.github/logo.svg > "$work/air.svg"
mkdir "$work/icon.iconset"
for size in 16 32 128 256 512; do
  draw "$size" "$work/air.svg" "$work/icon.iconset/icon_${size}x$size.png"
  draw "$((size * 2))" "$work/air.svg" "$work/icon.iconset/icon_${size}x$size@2x.png"
done
iconutil --convert icns --output icons/icon.icns "$work/icon.iconset"
draw 512 ../.github/logo.svg icons/icon.png
for size in 16 24 32 48 64 256; do draw "$size" ../.github/logo.svg "$work/$size.png"; done
python3 -I - "$work" icons/icon.ico <<'PYTHON'
import pathlib
import struct
import sys

pictures = [(size, pathlib.Path(sys.argv[1], f"{size}.png").read_bytes()) for size in (16, 24, 32, 48, 64, 256)]
place = 6 + 16 * len(pictures)
head = struct.pack("<HHH", 0, 1, len(pictures))
for size, data in pictures:
    head += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), place)
    place += len(data)
pathlib.Path(sys.argv[2]).write_bytes(head + b"".join(data for _, data in pictures))
PYTHON
