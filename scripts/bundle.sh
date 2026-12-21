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
codesign --force --sign - "$APP"
echo "Built: $APP"
