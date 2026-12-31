#!/bin/bash
# Wraps the `cargo build -p gleanash-desktop` binary into a development .app, App Sandbox on,
# ad-hoc signed, so the sandbox rules (bookmarks, the container, the helper/inherit rules) can be tried on this Mac
# without a developer account. NOT the App Store packaging: bundle id `app.gleanash.dev` (container
# ~/Library/Containers/app.gleanash.dev), no icon, no privacy manifest, no team identifier.
#
#   packaging/mac-dev-sandbox.sh [--release] [--no-build] [--out DIR] [--features test-hooks]
#
# Prints the path of the bundle (default target/mac-dev/Gleanash Dev.app) as the last line.
#
# The entitlements are desktop-tauri/macos/Gleanash.entitlements without the two MAS-only keys (`application-identifier`,
# `team-identifier`: an ad-hoc signature cannot carry them).
#
# Giving the sandboxed app a folder without a dialog (what a test needs): LaunchServices grants it when the folder is
# opened *with* the app, `open -a "<bundle>" <folder>`. Test data goes in the
# container (`GLEANASH_APPDATA=~/Library/Containers/app.gleanash.dev/Data/<dir>`), never the real profile.
# Clean up: remove the bundle and `~/Library/Containers/app.gleanash.dev`.
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
[ "$(uname)" = Darwin ] || { echo "mac-dev-sandbox.sh runs on macOS only" >&2; exit 2; }

PROFILE=debug; BUILD=1; OUT="target/mac-dev"; FEATURES=""
while [ $# -gt 0 ]; do
  case "$1" in
    --release) PROFILE=release ;;
    --no-build) BUILD=0 ;;
    --out) OUT="$2"; shift ;;
    --features) FEATURES="$2"; shift ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
  shift
done

ID=app.gleanash.dev
EXE=gleanash-desktop
APP="$OUT/Gleanash Dev.app"
VER=$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml | head -1)

if [ "$BUILD" = 1 ]; then
  # The build script of gleanash-desktop watches ../web/dist.
  [ -d web/dist ] || node web/build.mjs
  args=(build -p gleanash-desktop)
  [ "$PROFILE" = release ] && args+=(--release)
  [ -n "$FEATURES" ] && args+=(--features "$FEATURES")
  cargo "${args[@]}"
fi
BIN="target/$PROFILE/$EXE"
[ -x "$BIN" ] || { echo "no $BIN (build it, or run without --no-build)" >&2; exit 1; }

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp "$BIN" "$APP/Contents/MacOS/$EXE"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleName</key><string>Gleanash Dev</string>
  <key>CFBundleExecutable</key><string>$EXE</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleShortVersionString</key><string>$VER</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>Gleanash (dev): direct connection to your other devices.</string>
  <!-- A folder or file opened with the app (\`open -a\`) reaches the app with its sandbox extension. -->
  <key>CFBundleDocumentTypes</key><array>
    <dict><key>CFBundleTypeName</key><string>Folder</string><key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSItemContentTypes</key><array><string>public.folder</string></array></dict>
    <dict><key>CFBundleTypeName</key><string>Any</string><key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSItemContentTypes</key><array><string>public.item</string><string>public.data</string></array></dict>
  </array>
</dict></plist>
PLIST

ENT="$OUT/dev.entitlements"
cat > "$ENT" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <!-- desktop-tauri/macos/Gleanash.entitlements without the MAS-only application-identifier / team-identifier -->
  <key>com.apple.security.app-sandbox</key><true/>
  <key>com.apple.security.network.client</key><true/>
  <key>com.apple.security.network.server</key><true/>
  <key>com.apple.security.files.user-selected.read-write</key><true/>
  <key>com.apple.security.files.bookmarks.app-scope</key><true/>
</dict></plist>
PLIST

codesign -f -s - --options runtime --entitlements "$ENT" "$APP"
codesign --verify --strict "$APP"
echo "entitlements:"
codesign -d --entitlements - "$APP" 2>/dev/null | grep -E "com\.apple\." || true
echo "$APP"
