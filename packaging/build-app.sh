#!/usr/bin/env bash
# Build a locally runnable dist/Desk Scanner.app (macOS 13+) for Desk Scanner.
# Repeatable: safe to re-run. Ad hoc signing only (local distribution).
# Does not launch the app, install anything, or touch system config.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT"

APP_NAME="Desk Scanner"
BUNDLE_ID="com.deskscanner.app"
EXEC_NAME="desk-scanner"
MIN_OS="13.0"
DIST_DIR="$ROOT/dist"
APP_DIR="$DIST_DIR/$APP_NAME.app"
CONTENTS="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS/MacOS"
RESOURCES_DIR="$CONTENTS/Resources"

export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-$MIN_OS}"

echo "==> cargo build --release --locked"
cargo build --release --locked

BIN="$ROOT/target/release/$EXEC_NAME"
if [ ! -x "$BIN" ]; then
  echo "error: release binary not found at $BIN" >&2
  exit 1
fi

echo "==> assembling $APP_DIR"
# Remove any stale bundle so the result is deterministic.
rm -rf "$APP_DIR"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"

install -m 0755 "$BIN" "$MACOS_DIR/$EXEC_NAME"
install -m 0644 "$SCRIPT_DIR/Info.plist" "$CONTENTS/Info.plist"
install -m 0644 "$SCRIPT_DIR/AppIcon.icns" "$RESOURCES_DIR/AppIcon.icns"
install -m 0644 "$SCRIPT_DIR/DeskScanner.entitlements" "$RESOURCES_DIR/DeskScanner.entitlements"

# Stamp bundle version from Cargo.toml (single source of truth for version).
VERSION="$(grep -E '^version[[:space:]]*=' Cargo.toml | head -1 | sed -E 's/.*\"([^\"]+)\".*/\1/')"
if [ -n "$VERSION" ]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$CONTENTS/Info.plist" || true
fi

echo "==> ad hoc signing ($BUNDLE_ID, macOS $MIN_OS+)"
codesign --force --sign - --identifier "$BUNDLE_ID" \
  --options runtime \
  --entitlements "$SCRIPT_DIR/DeskScanner.entitlements" \
  --timestamp=none \
  "$APP_DIR"

echo "==> verifying"
plutil -lint "$CONTENTS/Info.plist"
plutil -lint "$SCRIPT_DIR/DeskScanner.entitlements"
test -x "$MACOS_DIR/$EXEC_NAME"
codesign --verify --strict --verbose=2 "$APP_DIR"
codesign -d --entitlements - --xml "$APP_DIR" 2>/dev/null | \
  python3 -c 'import plistlib, sys; sys.exit(plistlib.loads(sys.stdin.buffer.read()).get("com.apple.security.device.camera") is not True)'
codesign -dvv "$APP_DIR" 2>&1 | grep -E "Identifier|Authority|TeamIdentifier|Runtime" || true
echo "    CFBundleIdentifier: $(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$CONTENTS/Info.plist")"
echo "    LSMinimumSystemVersion: $(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' "$CONTENTS/Info.plist")"
echo "    NSCameraUsageDescription: $(/usr/libexec/PlistBuddy -c 'Print :NSCameraUsageDescription' "$CONTENTS/Info.plist")"
echo "    NSCameraUseContinuityCameraDeviceType: $(/usr/libexec/PlistBuddy -c 'Print :NSCameraUseContinuityCameraDeviceType' "$CONTENTS/Info.plist")"
file "$MACOS_DIR/$EXEC_NAME"
xcrun vtool -show-build "$MACOS_DIR/$EXEC_NAME" | grep -E "minos|sdk|platform" | head -5 || true

echo "Done: $APP_DIR"
du -sh "$APP_DIR" | awk '{print "    size: " $1}'
