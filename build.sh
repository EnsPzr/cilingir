#!/bin/bash
# "dist/Çilingir.app" üretir. UNIVERSAL=1: Apple Silicon ve Intel için tek paket. Gerekenler: Rust ve Xcode komut satırı araçları.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1); OUT="dist/Çilingir.app"; SVC="$OUT/Contents/Resources/Cilingir Service.app"
ARCHS=$(uname -m); [ -z "${UNIVERSAL:-}" ] || ARCHS="arm64 x86_64"
export MACOSX_DEPLOYMENT_TARGET=14.0
BINS=()
for a in $ARCHS; do
  t=${a/arm64/aarch64}-apple-darwin
  cargo build --release --locked --target "$t"
  BINS+=("target/$t/release/ntfsbridge")
done
mkdir -p target/release; lipo -create "${BINS[@]}" -output target/release/ntfsbridge
rm -rf "$OUT"; mkdir -p "$OUT/Contents/MacOS" "$SVC/Contents/MacOS"
plist() { # dosya kimlik ad çalıştırılabilir
  cat > "$1" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>$2</string><key>CFBundleName</key><string>$3</string>
<key>CFBundleExecutable</key><string>$4</string><key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$V</string><key>CFBundleVersion</key><string>1</string>
<key>CFBundleDevelopmentRegion</key><string>en</string><key>CFBundleIconFile</key><string>AppIcon</string>
<key>LSMinimumSystemVersion</key><string>14.0</string><key>LSUIElement</key><true/>
</dict></plist>
P
}
plist "$OUT/Contents/Info.plist" com.enes.cilingir "Çilingir" Cilingir
plist "$SVC/Contents/Info.plist" com.enes.cilingir.daemon "Cilingir Service" cilingir
strip -o "$SVC/Contents/MacOS/cilingir" target/release/ntfsbridge
cp packaging/install.sh "$OUT/Contents/Resources/"
cp -R locales "$OUT/Contents/Resources/"
if [ -f assets/AppIcon.icns ]; then mkdir -p "$SVC/Contents/Resources"; cp assets/AppIcon.icns "$OUT/Contents/Resources/"; cp assets/AppIcon.icns "$SVC/Contents/Resources/"; fi
BINS=()
for a in $ARCHS; do
  swiftc -O -parse-as-library -swift-version 5 -target "$a-apple-macos14.0" app/*.swift -o "target/Cilingir-$a"
  BINS+=("target/Cilingir-$a")
done
lipo -create "${BINS[@]}" -output "$OUT/Contents/MacOS/Cilingir"
codesign --force --sign - "$SVC"
codesign --force --sign - "$OUT"
codesign --verify --deep --strict "$OUT"
echo "Hazır: $OUT"
