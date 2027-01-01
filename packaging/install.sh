#!/bin/bash
# Root olarak çalışır: servisi root'a ait bir yere kopyalar ve launchd'ye ekler.
set -euo pipefail
ID=com.enes.cilingir.daemon
DIR="/Library/Application Support/Cilingir"
APP="$DIR/Cilingir Service.app"
PLIST=/Library/LaunchDaemons/$ID.plist
SRC="$(cd "$(dirname "$0")" && pwd)/Cilingir Service.app"
[ "$(id -u)" = 0 ] || { echo "root gerekli" >&2; exit 1; }
# Servis kapanırken bağlı diskleri temiz ayırır; bitmesini bekle.
launchctl bootout system/$ID 2>/dev/null || true
for _ in $(seq 60); do launchctl print system/$ID >/dev/null 2>&1 || break; sleep 1; done
# Uygulamanın eski adıyla (NTFS Yaz) kurulmuş servis varsa kaldır; iki servis aynı diski paylaşmamalı.
OLD=com.enes.ntfsyaz.daemon
if [ -f /Library/LaunchDaemons/$OLD.plist ]; then
  launchctl bootout system/$OLD 2>/dev/null || true
  for _ in $(seq 60); do launchctl print system/$OLD >/dev/null 2>&1 || break; sleep 1; done
  rm -f /Library/LaunchDaemons/$OLD.plist /var/run/ntfsyaz.sock /var/log/ntfsyaz.log
  rm -rf "/Library/Application Support/NTFSYaz"
fi
if [ "${1:-}" = uninstall ]; then
  rm -f "$PLIST" /var/run/cilingir.sock /var/log/cilingir.log
  rm -rf "$DIR"
  exit 0
fi
mkdir -p "$DIR"
rm -rf "$APP"
ditto "$SRC" "$APP"
chown -R root:wheel "$DIR"
chmod -R go-w "$DIR"
xattr -dr com.apple.quarantine "$APP" 2>/dev/null || true
cat > "$PLIST" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>$ID</string>
<key>ProgramArguments</key><array><string>$APP/Contents/MacOS/cilingir</string><string>daemon</string></array>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><true/>
<key>ExitTimeOut</key><integer>60</integer>
<key>ProcessType</key><string>Interactive</string>
<key>StandardErrorPath</key><string>/var/log/cilingir.log</string>
</dict></plist>
P
chown root:wheel "$PLIST"; chmod 644 "$PLIST"
launchctl bootstrap system "$PLIST"
