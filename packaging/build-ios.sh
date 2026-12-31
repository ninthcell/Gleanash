#!/bin/bash
# The iPhone and iPad app: the web app, the Rust library and Gleanash.app with its share extension, through the Xcode project
# in mobile-tauri/ios (no Tauri CLI). For the devices of a development team, or for the simulator.
#
#   packaging/build-ios.sh --team TEAMID --relay wss://HOST [--web-origin https://HOST] [--id BUNDLE_ID]
#                          [--install UDID [--launch]] [--no-app-group] [--debug] [--out DIR]
#   packaging/build-ios.sh --simulator [--relay ws://127.0.0.1:PORT] [--web-origin http://127.0.0.1:PORT] [--debug] [--out DIR]
#
# --relay and --web-origin are the addresses built into the app, as in packaging/build-mac.sh. Without --relay the app adds no
# device and does not sync until someone types an address into its settings.
#
# --team: the 10-character id of the team that signs, whose Apple account Xcode knows (Settings > Accounts); the free Personal
# Team of an account does too. Xcode makes the certificate, the App IDs and the profiles itself.
# --id: the app's id; the share extension is `<id>.share` and their App Group `group.<id>`. An App ID belongs to the team that
# registers it first, for good. So it is `app.gleanash.dev.TEAMID` unless it is given here; only the team that publishes the app
# gives the store's own, `app.gleanash`.
# --install: put the app on this device (`xcrun devicectl list devices`): paired with this Mac, awake, in Developer Mode. An app
# of the same id there is replaced and keeps its data.
# --no-app-group: sign without the App Group, where the team has not registered it yet (below). The app works, but nothing can be
# shared to it.
#
# With a free team the app stops after 7 days (install it again: the data stays), and Xcode has to be told once by hand to make
# the App Group: mobile-tauri/README.md.
# Signing needs the login keychain unlocked: run it in Terminal, not over ssh.
#
# IOS_BUILD_NUMBER: CFBundleVersion (default 1). Prints the app's path as the last line.
set -euo pipefail
fail() { echo "build-ios.sh: $*" >&2; exit 2; }

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
[ "$(uname)" = Darwin ] || fail "runs on macOS only"

OUT="target/ios-build"; CONFIG=Release; SIM=0; RELAY=""; WEB=""; TEAM=""; ID=""; DEVICE=""; LAUNCH=0; GROUP=1
while [ $# -gt 0 ]; do
  case "$1" in --relay|--web-origin|--team|--id|--install|--out) [ $# -ge 2 ] || fail "$1 needs a value" ;; esac
  case "$1" in
    --relay) RELAY="${2%/}"; shift ;;
    --web-origin) WEB="${2%/}"; shift ;;
    --team) TEAM="$2"; shift ;;
    --id) ID="$2"; shift ;;
    --install) DEVICE="$2"; shift ;;
    --out) OUT="$2"; shift ;;
    --launch) LAUNCH=1 ;;
    --no-app-group) GROUP=0 ;;
    --simulator) SIM=1 ;;
    --debug) CONFIG=Debug ;;
    -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) fail "unknown option $1" ;;
  esac
  shift
done
if [ "$SIM" = 1 ]; then
  [ -z "$TEAM$DEVICE" ] || fail "--simulator takes no --team and no --install"
  SDK=iphonesimulator; TRIPLE=aarch64-apple-ios-sim; DEST="generic/platform=iOS Simulator"
else
  [[ "$TEAM" =~ ^[A-Z0-9]{10}$ ]] || fail "--team TEAMID (ten letters and digits; Xcode > Settings > Accounts), or --simulator"
  SDK=iphoneos; TRIPLE=aarch64-apple-ios; DEST="generic/platform=iOS"
  [ -z "$DEVICE" ] || DEST="id=$DEVICE"
fi
[ "$LAUNCH" = 0 ] || [ -n "$DEVICE" ] || fail "--launch goes with --install"
ID="${ID:-app.gleanash.dev${TEAM:+.$TEAM}}"
[[ "$ID" =~ ^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$ ]] || fail "--id is '$ID'"

for t in xcodebuild xcrun plutil codesign nm otool node cargo rustup; do command -v "$t" >/dev/null || fail "missing tool: $t (Xcode, node, rustup)"; done
xcrun --sdk "$SDK" --show-sdk-path >/dev/null 2>&1 || fail "Xcode has no iOS platform (xcodebuild -downloadPlatform iOS)"

# --- the addresses and the version that go into the app -------------------------------------------------------------------
[ -n "$WEB" ] || WEB=$(sed -n 's/^pub const WEB_ORIGIN_PLACEHOLDER: &str = "\([^"]*\)";.*/\1/p' src/sync.rs)
[[ -z "$RELAY" || "$RELAY" =~ ^(wss://[A-Za-z0-9.-]+|ws://(127\.0\.0\.1|localhost))(:[0-9]+)?$ ]] || fail "--relay is '$RELAY', expected wss://host without a path"
[[ "$WEB" =~ ^(https://[A-Za-z0-9.-]+|http://(127\.0\.0\.1|localhost))(:[0-9]+)?$ ]] || fail "--web-origin is '$WEB', expected https://host without a path"
# (the release version is the root Cargo.toml's, as in packaging/build-mac.sh)
VER=$(sed -n '/^\[package\]/,/^\[[^p]/s/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml | head -1); BUILDNO="${IOS_BUILD_NUMBER:-1}"
for v in "$VER" "$BUILDNO"; do [[ "$v" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]] || fail "version $VER ($BUILDNO): one to three numbers each"; done

# --- build ----------------------------------------------------------------------------------------------------------------
rustup target list --installed | grep -qx "$TRIPLE" || rustup target add "$TRIPLE"
export GLEANASH_RELAY="$RELAY" GLEANASH_WEB_ORIGIN="$WEB"   # (read by web/build.mjs; Xcode passes them on to cargo)
node web/build.mjs --locked   # the page is embedded in the app: never a stale web/dist
mkdir -p "$OUT"
LOG="$OUT/xcodebuild.log"
set -- -project mobile-tauri/ios/Gleanash.xcodeproj -scheme Gleanash -configuration "$CONFIG" -destination "$DEST" -derivedDataPath "$OUT/xcode" \
  GLEANASH_APP_ID="$ID" MARKETING_VERSION="$VER" CURRENT_PROJECT_VERSION="$BUILDNO" GLEANASH_RELAY="$RELAY" GLEANASH_WEB_ORIGIN="$WEB" CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
[ "$SIM" = 1 ] || set -- "$@" -allowProvisioningUpdates -allowProvisioningDeviceRegistration DEVELOPMENT_TEAM="$TEAM"
[ "$GROUP" = 1 ] || set -- "$@" CODE_SIGN_ENTITLEMENTS=
echo "== xcodebuild $CONFIG $SDK (log: $LOG)"
xcodebuild build "$@" > "$LOG" 2>&1 || {
  grep -E "error:|error\[|\*\* BUILD FAILED" "$LOG" | sort -u | head -20 >&2 || true
  if grep -qE "application-groups|App Group" "$LOG"; then
    echo "The App Group group.$ID is not registered for the team $TEAM yet. mobile-tauri/README.md says how to do that, once, in Xcode; --no-app-group builds without it." >&2
  fi
  fail "the build failed"
}
APP="$OUT/xcode/Build/Products/$CONFIG-$SDK/Gleanash.app"; EXT="$APP/PlugIns/GleanashShare.appex"
[ -d "$EXT" ] || fail "no $EXT"

# --- what is in it ----------------------------------------------------------------------------------------------------------
# (a debug build keeps the code in a library of its own beside a small executable)
BIN="$APP/Gleanash"; [ ! -f "$BIN.debug.dylib" ] || BIN="$BIN.debug.dylib"
MINOS=$(sed -n 's/^IPHONEOS_DEPLOYMENT_TARGET = //p' mobile-tauri/ios/Gleanash.xcconfig)
min=$(otool -l "$BIN" | awk '/LC_BUILD_VERSION/ { f = 1 } f && $1 == "minos" { print $2; exit }')
[ "$min" = "$MINOS" ] || fail "the app is for iOS $min, Gleanash.xcconfig says $MINOS"
own=$(otool -L "$BIN" | sed 1d | awk '{print $1}' | grep -vE '^(/System/Library/|/usr/lib/|@rpath/)' || true)
[ -z "$own" ] || fail "the app needs a library that is not the system's: $own"
for address in "$RELAY" "$WEB"; do [ -z "$address" ] || grep -qaF -- "$address" "$BIN" || fail "$BIN was not built with $address"; done
# The way in for the tests is compiled out of a release (mobile-tauri/src/app.rs, `test_channel`).
if [ "$CONFIG" = Release ] && grep -qaF GLEANASH_TEST_ "$BIN"; then fail "$BIN reads the variables of the test runs (GLEANASH_TEST_*)"; fi
# Every kind of required reason API that is called is declared: App Store Connect refuses the upload otherwise.
declared() { # declared <bundle> <executable> <category> <name of an import, regex>
  local used; used=$(nm -u "$2" | awk '{print $NF}' | sort -u | grep -xE "$4" || true)
  [ -z "$used" ] || grep -qs "NSPrivacyAccessedAPICategory$3<" "$1/PrivacyInfo.xcprivacy" || fail "$1 has no privacy manifest that declares $3, used:" $used
}
for b in "$APP|$BIN" "$EXT|$EXT/GleanashShare"; do
  dir="${b%%|*}"; exe="${b#*|}"; [ ! -f "$exe.debug.dylib" ] || exe="$exe.debug.dylib"
  [ -f "$dir/PrivacyInfo.xcprivacy" ] && plutil -convert xml1 "$dir/PrivacyInfo.xcprivacy" -o "$OUT/privacy.xml" || : > "$OUT/privacy.xml"
  mkdir -p "$OUT/privacy" && mv "$OUT/privacy.xml" "$OUT/privacy/PrivacyInfo.xcprivacy"
  declared "$OUT/privacy" "$exe" FileTimestamp '_(stat|fstat|fstatat|lstat|f?getattrlist|getattrlistat|getattrlistbulk)'
  declared "$OUT/privacy" "$exe" DiskSpace '_f?stat(v)?fs|_kCFURLVolumeAvailableCapacity.*|_NSURLVolumeAvailableCapacity.*'
  declared "$OUT/privacy" "$exe" SystemBootTime '_mach_absolute_time'
  declared "$OUT/privacy" "$exe" UserDefaults '_OBJC_CLASS_\$_NSUserDefaults'
done
rm -rf "$OUT/privacy"

echo "version: $VER ($BUILDNO), $CONFIG, source $(git rev-parse --short HEAD 2>/dev/null || echo '?')$(git diff --quiet HEAD 2>/dev/null || echo ' with local changes')"
echo "id: $ID"
echo "relay: ${RELAY:-none (no --relay): the app adds no device and does not sync until an address is set in its settings}"
echo "web app: $WEB"
echo "size: $(du -sh "$APP" | cut -f1)"
if [ "$SIM" = 0 ]; then
  codesign --verify --deep --strict "$APP"
  if [ "$GROUP" = 0 ]; then echo "no App Group (--no-app-group): nothing can be shared to this app"; else for b in "$APP" "$EXT"; do
    codesign -d --entitlements - --xml "$b" 2>/dev/null | plutil -p - | grep -q "group.$ID" || fail "$b is signed without the App Group group.$ID"
  done; fi
  echo "signed by team $TEAM until $(security cms -D -i "$APP/embedded.mobileprovision" 2>/dev/null | plutil -extract ExpirationDate raw -o - -)"
fi

# --- onto the device --------------------------------------------------------------------------------------------------------
if [ -n "$DEVICE" ]; then
  xcrun devicectl device install app --device "$DEVICE" "$APP"
  if [ "$LAUNCH" = 1 ]; then
    xcrun devicectl device process launch --device "$DEVICE" --terminate-existing "$ID" ||
      fail "installed, but it did not start: unlock the device; the first time, trust the developer there in Settings > General > VPN & Device Management"
  fi
fi
echo "$APP"