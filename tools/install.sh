#!/bin/sh
# Install the current release build into /Applications/Riverrun.app, creating the
# app bundle on first install and keeping the previous binary as Riverrun.bak.
#
# RIVERRUN_APP        install into another bundle path (for trial runs)
# RIVERRUN_BUNDLE_ID  CFBundleIdentifier on first install (default: com.lab421.riverrun)
# RIVERRUN_SIGN_ID    codesigning identity. Without one the build is signed ad hoc, and macOS
#                     asks for folder access again after every install.
set -eu

APP="${RIVERRUN_APP:-/Applications/Riverrun.app}"
BUNDLE_ID="${RIVERRUN_BUNDLE_ID:-com.lab421.riverrun}"
SRC="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$SRC/target/release/riverrun"
ICNS="$SRC/assets/Riverrun.icns"
MACOS="$APP/Contents/MacOS"
PLIST="$APP/Contents/Info.plist"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$SRC/Cargo.toml" | head -1)"

[ -x "$BIN" ] || { echo "build first: cargo build --release" >&2; exit 1; }
[ -f "$ICNS" ] || { echo "missing $ICNS" >&2; exit 1; }
[ -n "$VERSION" ] || { echo "could not read version from Cargo.toml" >&2; exit 1; }

# 1. scaffold the bundle on first install
mkdir -p "$MACOS" "$APP/Contents/Resources"
if [ ! -f "$PLIST" ]; then
  cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>Riverrun</string>
	<key>CFBundleExecutable</key>
	<string>Riverrun</string>
	<key>CFBundleIconFile</key>
	<string>Riverrun</string>
	<key>CFBundleIdentifier</key>
	<string>${BUNDLE_ID}</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>Riverrun</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>${VERSION}</string>
	<key>CFBundleVersion</key>
	<string>${VERSION}</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.productivity</string>
	<key>LSMinimumSystemVersion</key>
	<string>14.0</string>
	<key>LSUIElement</key>
	<true/>
	<key>NSAppleEventsUsageDescription</key>
	<string>Riverrun uses automation to add files to the Music and TV libraries as part of automated rules.</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPhotoLibraryUsageDescription</key>
	<string>Riverrun can import images and videos into your Photos library as part of automated rules.</string>
</dict>
</plist>
EOF
fi

# 2. binary. Renamed into place: overwriting a signed binary makes macOS kill it on launch
if [ -f "$MACOS/Riverrun" ]; then
  cp "$MACOS/Riverrun" "$MACOS/Riverrun.bak"
fi
cp "$BIN" "$MACOS/Riverrun.new"
chmod +x "$MACOS/Riverrun.new"
mv -f "$MACOS/Riverrun.new" "$MACOS/Riverrun"

# 3. icon and version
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

# 4. sign the bundle as a whole, so macOS ties permissions to the app and its Info.plist
if [ -f "$MACOS/Riverrun.bak" ]; then
  codesign --force --sign "${RIVERRUN_SIGN_ID:--}" "$MACOS/Riverrun.bak" 2>/dev/null || true
fi
codesign --force --sign "${RIVERRUN_SIGN_ID:--}" "$APP"
codesign --verify --strict "$APP"

# 5. stop the running copy; work in progress is picked up again by the next one
pkill -f "^$MACOS/Riverrun([[:space:]]|\$)" 2>/dev/null || true

# 6. nudge Launch Services / Finder to re-read the bundle
touch "$APP"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister \
  -f "$APP" 2>/dev/null || true

echo "installed $VERSION ($(shasum -a 256 "$MACOS/Riverrun" | cut -c1-12))"
echo "open it with: open -a \"$APP\""
