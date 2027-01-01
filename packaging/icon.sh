#!/bin/bash
# assets/icon.svg değişince çalıştır: PNG'leri ve AppIcon.icns dosyasını yeniden üretir.
set -euo pipefail
cd "$(dirname "$0")/.."
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
swift packaging/icon.swift assets/icon.svg "$T"
I="$T/AppIcon.iconset"; mkdir "$I"
for n in 16 32 128 256 512; do cp "$T/$n.png" "$I/icon_${n}x$n.png"; cp "$T/$((n*2)).png" "$I/icon_${n}x$n@2x.png"; done
iconutil -c icns "$I" -o assets/AppIcon.icns
cp "$T/256.png" assets/icon-256.png; cp "$T/1024.png" assets/icon-1024.png; cp "$T/32.png" "${1:-$T}/icon-32.png"
