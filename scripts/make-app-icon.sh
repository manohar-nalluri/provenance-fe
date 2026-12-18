#!/bin/sh
# Rebuilds packaging/macos/AppIcon.icns from packaging/macos/AppIcon.svg with stock macOS tools
# (Quick Look renders the SVG, sips resizes, iconutil packs). Run it after changing the logo.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
macos="$here/../packaging/macos"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

qlmanage -t -s 1024 -o "$work" "$macos/AppIcon.svg" >/dev/null 2>&1
master="$work/AppIcon.svg.png"
[ -f "$master" ] || { echo "error: Quick Look could not render AppIcon.svg" >&2; exit 1; }

set_dir="$work/AppIcon.iconset"
mkdir -p "$set_dir"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$master" --out "$set_dir/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$master" --out "$set_dir/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$set_dir" -o "$macos/AppIcon.icns"
echo "wrote $macos/AppIcon.icns"
