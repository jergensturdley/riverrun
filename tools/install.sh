#!/bin/sh
# Install the current build into /Applications/Riverrun.app, icon included.
# Keeps the previous binary as Riverrun.bak next to it.
set -e

APP="/Applications/Riverrun.app"
SRC="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$SRC/target/release/riverrun"
ICNS="$SRC/assets/Riverrun.icns"

[ -x "$BIN" ] || { echo "build first: cargo build --release"; exit 1; }
[ -f "$ICNS" ] || { echo "missing $ICNS"; exit 1; }
[ -d "$APP" ] || { echo "no app bundle at $APP"; exit 1; }

# 1. stop the running copy so the binary can be replaced
pkill -f "$APP/Contents/MacOS/Riverrun" 2>/dev/null || true
sleep 1

# 2. binary
cp "$APP/Contents/MacOS/Riverrun" "$APP/Contents/MacOS/Riverrun.bak" 2>/dev/null || true
cp "$BIN" "$APP/Contents/MacOS/Riverrun"
chmod +x "$APP/Contents/MacOS/Riverrun"

# 3. icon
mkdir -p "$APP/Contents/Resources"
cp "$ICNS" "$APP/Contents/Resources/Riverrun.icns"
/usr/libexec/PlistBuddy -c "Set :CFBundleIconFile Riverrun" "$APP/Contents/Info.plist" 2>/dev/null \
  || /usr/libexec/PlistBuddy -c "Add :CFBundleIconFile string Riverrun" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString 1.2.0" "$APP/Contents/Info.plist" 2>/dev/null || true
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion 1.2.0" "$APP/Contents/Info.plist" 2>/dev/null || true

# 4. nudge Launch Services / Finder to re-read the bundle
touch "$APP"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister \
  -f "$APP" 2>/dev/null || true

echo "installed $(shasum -a 256 "$APP/Contents/MacOS/Riverrun" | cut -c1-12) with icon"
echo "open it with: open -a $APP"