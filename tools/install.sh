#!/bin/sh
# Install the current build into /Applications/Riverrun.app, icon included.
# Keeps the previous binary as Riverrun.bak next to it.
#
# RIVERRUN_APP      install into another bundle (trial runs)
# RIVERRUN_SIGN_ID  codesigning identity. Without one the build is signed ad hoc, and macOS
#                   asks for folder access again after every install.
set -e

APP="${RIVERRUN_APP:-/Applications/Riverrun.app}"
SRC="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$SRC/target/release/riverrun"
ICNS="$SRC/assets/Riverrun.icns"
MACOS="$APP/Contents/MacOS"
PLIST="$APP/Contents/Info.plist"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$SRC/Cargo.toml" | head -1)"

[ -x "$BIN" ] || { echo "build first: cargo build --release"; exit 1; }
[ -f "$ICNS" ] || { echo "missing $ICNS"; exit 1; }
[ -d "$APP" ] || { echo "no app bundle at $APP"; exit 1; }

# 1. binary. Renamed into place: overwriting a signed binary makes macOS kill it on launch
cp "$MACOS/Riverrun" "$MACOS/Riverrun.bak" 2>/dev/null || true
cp "$BIN" "$MACOS/Riverrun.new"
chmod +x "$MACOS/Riverrun.new"
mv -f "$MACOS/Riverrun.new" "$MACOS/Riverrun"

# 2. icon and version
mkdir -p "$APP/Contents/Resources"
cp "$ICNS" "$APP/Contents/Resources/Riverrun.icns"
set_plist() {
  /usr/libexec/PlistBuddy -c "Set :$1 $2" "$PLIST" 2>/dev/null \
    || /usr/libexec/PlistBuddy -c "Add :$1 string $2" "$PLIST"
}
set_plist CFBundleIconFile Riverrun
set_plist CFBundleShortVersionString "$VERSION"
set_plist CFBundleVersion "$VERSION"
# A menu bar app. Its Dock icon is switched on at run time, while the window is open. Without
# this, tools that quit apps after their last window closes also quit Riverrun.
/usr/libexec/PlistBuddy -c "Delete :LSUIElement" "$PLIST" 2>/dev/null || true
/usr/libexec/PlistBuddy -c "Add :LSUIElement bool true" "$PLIST"

# 3. sign the bundle as a whole, so macOS ties permissions to the app and its Info.plist
codesign --force --sign "${RIVERRUN_SIGN_ID:--}" "$MACOS/Riverrun.bak" 2>/dev/null || true
codesign --force --sign "${RIVERRUN_SIGN_ID:--}" "$APP"
codesign --verify --strict "$APP"

# 4. stop the running copy; work in progress is picked up again by the next one
pkill -f "$MACOS/Riverrun" 2>/dev/null || true

# 5. nudge Launch Services / Finder to re-read the bundle
touch "$APP"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister \
  -f "$APP" 2>/dev/null || true

echo "installed $VERSION ($(shasum -a 256 "$MACOS/Riverrun" | cut -c1-12))"
echo "open it with: open -a $APP"
