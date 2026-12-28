#!/bin/bash
# Builds the iPhone app on a Mac with Xcode, without an Xcode project.
#   ios/build.sh           -> dist/AVPN.ipa (unsigned; the installer on your PC signs it)
#   ios/build.sh simulator -> dist/sim/AVPN.app
set -euo pipefail
cd "$(dirname "$0")/.."
if [ "${1:-}" = simulator ]; then sdk=iphonesimulator target="$(uname -m)-apple-ios16.0-simulator" out=dist/sim extra="-D DEBUG"
else sdk=iphoneos target=arm64-apple-ios16.0 out=dist/Payload extra="-O"; fi
app=$out/AVPN.app
rm -rf "$out"; mkdir -p "$app"
xcrun -sdk $sdk swiftc -swift-version 5 -parse-as-library -target "$target" $extra -file-prefix-map "$PWD=avpn" ios/AVPN.swift -o "$app/AVPN"
cp ios/Info.plist ios/icons/*.png "$app/"
cp -R ui "$app/ui"
cp phone/lib/gate.js ios/native.js "$app/ui/"
sed -i '' 's|<script type="module" src="app.js">|<script type="module" src="native.js"></script>&|' "$app/ui/index.html"
grep -q native.js "$app/ui/index.html"
plutil -convert binary1 "$app/Info.plist"
if [ "$sdk" = iphoneos ]; then
  strip -x "$app/AVPN"
  (cd dist && rm -f AVPN.ipa && zip -qry AVPN.ipa Payload && rm -rf Payload)
  ls -la dist/AVPN.ipa
fi
