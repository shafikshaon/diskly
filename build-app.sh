#!/bin/zsh
# Builds and signs dist/Diskly.app.
# Local signature by default. For sharing: SIGN_ID="Developer ID Application: …" ./build-app.sh, then notarize.
set -euo pipefail
cd "${0:A:h}"
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release --locked
APP=dist/Diskly.app
rm -rf "$APP"; mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/diskly "$APP/Contents/MacOS/diskly"
SET=$(mktemp -d)/icon.iconset; mkdir "$SET"
for s in 16 32 128 256; do
  sips -z $s $s icons/icon.png --out "$SET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s*2)) $((s*2)) icons/icon.png --out "$SET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o "$APP/Contents/Resources/icon.icns"
cat > "$APP/Contents/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>app.diskly.mac</string>
<key>CFBundleName</key><string>Diskly</string>
<key>CFBundleExecutable</key><string>diskly</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.5.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>LSMinimumSystemVersion</key><string>12.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSDesktopFolderUsageDescription</key><string>Diskly measures how much space your Desktop uses.</string>
<key>NSDocumentsFolderUsageDescription</key><string>Diskly measures how much space your Documents use.</string>
<key>NSDownloadsFolderUsageDescription</key><string>Diskly measures how much space your Downloads use.</string>
</dict></plist>
P
ID=${SIGN_ID:--}
STAMP=(--timestamp); [[ $ID == - ]] && STAMP=(--timestamp=none)
codesign --force --options runtime $STAMP --sign "$ID" "$APP"
codesign --verify --strict --deep --verbose=2 "$APP"
