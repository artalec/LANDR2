#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
app=LanRD.app
mkdir -p "$app/Contents/"{MacOS,Resources}
cp assets/Info.plist "$app/Contents/"
cp assets/icon.icns "$app/Contents/Resources/"
lipo -create target/{aarch64,x86_64}-apple-darwin/release/lanrd -output "$app/Contents/MacOS/lanrd"
chmod +x "$app/Contents/MacOS/lanrd"
lipo -verify_arch arm64 x86_64 "$app/Contents/MacOS/lanrd"
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ditto -c -k --keepParent "$app" LanRD-Mac.zip
