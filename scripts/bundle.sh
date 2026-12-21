#!/usr/bin/env bash
# Builds a release binary and wraps it in "CapLive.app" with an ad-hoc signature.
# A bundle gives macOS a stable identity for the Screen Recording / Speech permissions
# (a bare `cargo run` binary is attributed to your terminal app instead).
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release
APP="target/release/CapLive.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp target/release/caplive "$APP/Contents/MacOS/caplive"
cp resources/Info.plist "$APP/Contents/Info.plist"

# App icon: build AppIcon.icns from the 1024px PNG using macOS's own sips + iconutil.
ICONSET="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$ICONSET" "$APP/Contents/Resources"
for size in 16 32 128 256 512; do
  sips -z $size $size resources/AppIcon.png --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) resources/AppIcon.png --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
codesign --force --sign - "$APP"
echo "Built: $APP"
