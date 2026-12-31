#!/bin/bash
# The Mac App Store build. Universal (arm64 + x86_64) release binary -> Gleanash.app -> codesign
# -> productbuild -> .pkg, all of it without Xcode projects and without the Tauri CLI (the app is built with plain
# `cargo build`, like packaging/mac-dev-sandbox.sh does for the development bundle).
#
#   packaging/build-mac.sh --relay wss://HOST [--web-origin https://HOST] [--out DIR] [--arch universal|arm64|x86_64]
#                          [--no-build] [--no-pkg]
#
# --relay and --web-origin are the addresses built into the app, as in packaging/build-release.ps1: the default relay and
# the web app of the pairing links (left out: src/sync.rs WEB_ORIGIN_PLACEHOLDER). Without --relay the app adds no device
# and does not sync until someone types an address into its settings: for tests, never for the store.
#
# Without any signing variable the script still runs to the end: the bundle is signed AD-HOC and the .pkg is NOT signed.
# Both are marked in the output and in the file name (`-unsigned`); such a .pkg cannot be uploaded to App Store Connect.
# The upload and TestFlight steps are the maintainers' own and are not in this repository.
#
# Environment (all optional):
#   MAC_SIGN_IDENTITY      the app signing certificate, "Apple Distribution: Name (TEAMID)" (or its SHA-1) in the keychain
#   MAC_PROVISION_PROFILE  path of the "Mac App Store Connect" provisioning profile (.provisionprofile) for app.gleanash
#   MAC_TEAM_ID            the 10-character Team ID (entitlements `application-identifier` / `team-identifier`)
#   MAC_INSTALLER_IDENTITY the installer certificate, "3rd Party Mac Developer Installer: Name (TEAMID)" /
#                          "Mac Installer Distribution: ..." (productbuild --sign)
#   MAC_BUILD_NUMBER       CFBundleVersion: must be higher than the last upload of the same version (default 1)
#   MAC_ENCRYPTION_COMPLIANCE_CODE   the code App Store Connect gives with approved encryption documents: writes it as
#                          ITSEncryptionExportComplianceCode, with ITSAppUsesNonExemptEncryption true
#   MAC_USES_NON_EXEMPT_ENCRYPTION   `true` (only with the code: the upload is refused without it) or `false` (a declaration
#                          that the encryption is exempt). Neither variable: no key, App Store Connect asks about each build
# MAC_SIGN_IDENTITY, MAC_PROVISION_PROFILE and MAC_TEAM_ID go together: all three or none.
# Signing needs the login keychain unlocked: run it in Terminal, or `security unlock-keychain` first in an ssh session.
#
# What would only come out at the upload is checked here: the signing inputs before the long build, then the executable, the
# bundle and the finished package. A signed build also needs --relay and a clean work tree: it is the commit it names.
#
# Prints the bundle and the package path as the last two lines. Heavy: two release builds of the whole workspace,
# every core for some minutes (3.5 on an idle M2 Pro). Not for the laptop while a person is using it.
set -euo pipefail
fail() { echo "build-mac.sh: $*" >&2; exit 2; }

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
[ "$(uname)" = Darwin ] || { echo "build-mac.sh runs on macOS only" >&2; exit 2; }

OUT="target/mac-release"; ARCH=universal; BUILD=1; PKG=1; RELAY=""; WEB=""
while [ $# -gt 0 ]; do
  case "$1" in --relay|--web-origin|--out|--arch) [ $# -ge 2 ] || fail "$1 needs a value" ;; esac
  case "$1" in
    --relay) RELAY="${2%/}"; shift ;;
    --web-origin) WEB="${2%/}"; shift ;;
    --out) OUT="$2"; shift ;;
    --arch) ARCH="$2"; shift ;;
    --no-build) BUILD=0 ;;
    --no-pkg) PKG=0 ;;
    -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
  shift
done
case "$ARCH" in universal|arm64|x86_64) ;; *) echo "--arch: universal, arm64 or x86_64" >&2; exit 2 ;; esac
for t in lipo otool nm codesign productbuild plutil pkgutil xcrun node cargo; do
  command -v "$t" >/dev/null || { echo "missing tool: $t (Xcode command line tools, node, rustup)" >&2; exit 2; }
done
PB=/usr/libexec/PlistBuddy
[ -x "$PB" ] || { echo "missing $PB" >&2; exit 2; }
TMP=$(mktemp -d -t gleanash-mac); trap 'rm -rf "$TMP"' EXIT

SIGN_ID="${MAC_SIGN_IDENTITY:-}"; PROFILE="${MAC_PROVISION_PROFILE:-}"; TEAM="${MAC_TEAM_ID:-}"
INSTALLER_ID="${MAC_INSTALLER_IDENTITY:-}"; BUILDNO="${MAC_BUILD_NUMBER:-1}"
# The three app-signing values go together: a half-set environment is a mistake, not "ad-hoc".
nset=0; [ -n "$SIGN_ID" ] && nset=$((nset + 1)); [ -n "$PROFILE" ] && nset=$((nset + 1)); [ -n "$TEAM" ] && nset=$((nset + 1))
if [ "$nset" != 0 ] && [ "$nset" != 3 ]; then
  echo "MAC_SIGN_IDENTITY, MAC_PROVISION_PROFILE and MAC_TEAM_ID go together (got $nset of 3)" >&2; exit 2
fi
[ -z "$PROFILE" ] || [ -f "$PROFILE" ] || { echo "MAC_PROVISION_PROFILE: no file $PROFILE" >&2; exit 2; }
# CFBundleVersion and CFBundleShortVersionString: one to three numbers with dots between them.
numbers() { [[ "$1" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]]; }
numbers "$BUILDNO" || fail "MAC_BUILD_NUMBER is '$BUILDNO': one to three numbers with dots between them (CFBundleVersion)"
case "${MAC_USES_NON_EXEMPT_ENCRYPTION:-}" in ''|true|false) ;; *) echo "MAC_USES_NON_EXEMPT_ENCRYPTION: true or false" >&2; exit 2 ;; esac
NONEXEMPT="${MAC_USES_NON_EXEMPT_ENCRYPTION:-}"; CODE="${MAC_ENCRYPTION_COMPLIANCE_CODE:-}"
[ -z "$CODE" ] || [ "$NONEXEMPT" != false ] || fail "MAC_ENCRYPTION_COMPLIANCE_CODE goes with encryption that is not exempt, not with MAC_USES_NON_EXEMPT_ENCRYPTION=false"
[ "$NONEXEMPT" != true ] || [ -n "$CODE" ] || fail "MAC_USES_NON_EXEMPT_ENCRYPTION=true needs MAC_ENCRYPTION_COMPLIANCE_CODE: App Store Connect refuses the upload without it (90592). Without a code leave both out"
[ -z "$CODE" ] || NONEXEMPT=true

# --- the addresses that go into the app -----------------------------------------------------------------------------------
[ -n "$WEB" ] || WEB=$(sed -n 's/^pub const WEB_ORIGIN_PLACEHOLDER: &str = "\([^"]*\)";.*/\1/p' src/sync.rs)
[[ -z "$RELAY" || "$RELAY" =~ ^(wss://[A-Za-z0-9.-]+|ws://(127\.0\.0\.1|localhost))(:[0-9]+)?$ ]] || fail "--relay is '$RELAY', expected wss://host without a path"
[[ "$WEB" =~ ^(https://[A-Za-z0-9.-]+|http://(127\.0\.0\.1|localhost))(:[0-9]+)?$ ]] || fail "--web-origin is '$WEB', expected https://host without a path"
# What relay/wrangler.toml deploys: another address is a mistake in a build of ours (said in the summary, not refused).
deployed=$(sed -n 's/^ *routes *= *\[ *{ *pattern *= *"\([^"]*\)".*/wss:\/\/\1/p' relay/wrangler.toml)
allowed=$(sed -n 's/^ *ALLOWED_ORIGINS *= *"\([^"]*\)".*/\1/p' relay/wrangler.toml)
RELAY_NOTE=""; WEB_NOTE=""
[ -z "$RELAY" ] || [ "$RELAY" = "$deployed" ] || RELAY_NOTE=" (NOT the one relay/wrangler.toml deploys: $deployed)"
case ",${allowed// /}," in *",$WEB,"*) ;; *) WEB_NOTE=" (NOT in ALLOWED_ORIGINS of relay/wrangler.toml: browsers and phones cannot connect)" ;; esac
if [ -n "$SIGN_ID" ]; then
  [ -n "$RELAY" ] || fail "a build for the store needs --relay (relay/wrangler.toml deploys $deployed): without it no device can be added"
  case "$RELAY $WEB" in "wss://"*" https://"*) ;; *) fail "a build for the store cannot have the address of a local test server: $RELAY $WEB" ;; esac
  dirty=$(git status --porcelain --untracked-files=normal) || fail "a build for the store is made in a git checkout"
  [ -z "$dirty" ] || fail "a build for the store is made of committed sources only:"$'\n'"$dirty"
fi

# --- the values come from the Tauri config (tauri.macos.conf.json over tauri.conf.json) ---------------------------------
conf() { # conf <dotted.path>: the merged value, "" when absent
  node -e '
    const fs = require("fs"), rd = (p) => JSON.parse(fs.readFileSync(p, "utf8"));
    const b = rd("desktop-tauri/tauri.conf.json"), m = rd("desktop-tauri/tauri.macos.conf.json");
    const merged = { ...b, ...m, bundle: { ...b.bundle, ...m.bundle } };
    let v = merged; for (const k of process.argv[1].split(".")) v = v == null ? v : v[k];
    console.log(v == null ? "" : typeof v === "object" ? JSON.stringify(v) : v);' "$1"
}
ID=$(conf identifier); NAME=$(conf productName); EXE=$(conf mainBinaryName)
# The release version is the root Cargo.toml's: what the app's settings show, and what packaging/build-release.ps1 takes.
VER=$(sed -n '/^\[package\]/,/^\[[^p]/s/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml | head -1)
MINOS=$(conf bundle.macOS.minimumSystemVersion); ENT_SRC="desktop-tauri/$(conf bundle.macOS.entitlements)"
ICON=$(node -e 'const m=require("./desktop-tauri/tauri.macos.conf.json");console.log(m.bundle.icon.find(i=>i.endsWith(".icns")))')
ICON="desktop-tauri/$ICON"
for v in ID NAME EXE VER MINOS; do [ -n "${!v}" ] || { echo "config value $v is empty" >&2; exit 1; }; done
numbers "$VER" || fail "the version of Cargo.toml is '$VER': the App Store takes one to three numbers"
[ "$ID" = app.gleanash ] || { echo "identifier is $ID, expected app.gleanash (tauri.macos.conf.json)" >&2; exit 1; }
[ -f "$ENT_SRC" ] && [ -f "$ICON" ] || { echo "missing $ENT_SRC or $ICON (packaging/make-mac-icns.sh makes the icon)" >&2; exit 1; }

# --- the toolchain, as Xcode writes it into every app -----------------------------------------------------------------
# App Store Connect takes a build without DTXcode and DTXcodeBuild for one of a beta Xcode: no external TestFlight, no review.
XCODE=$(xcodebuild -version 2>/dev/null || true)
if [ -n "$XCODE" ]; then
  IFS=. read -r xa xb xc <<< "$(sed -n 's/^Xcode //p' <<< "$XCODE")"
  DTXCODE=$(printf '%02d%d%d' "$xa" "${xb:-0}" "${xc:-0}"); DTXCODEBUILD=$(sed -n 's/^Build version //p' <<< "$XCODE")
  SDK=$(xcrun --sdk macosx --show-sdk-version); SDKBUILD=$(xcrun --sdk macosx --show-sdk-build-version)
fi
if [ -n "$SIGN_ID" ]; then
  [ -n "$XCODE" ] || fail "a build for the store needs Xcode.app, not the command line tools alone (xcode-select -p: $(xcode-select -p 2>&1))"
  [ "$(plutil -extract licenseType raw -o - "$(xcode-select -p)/../Resources/LicenseInfo.plist" 2>/dev/null || true)" != Beta ] || fail "$XCODE is a beta: the store does not take its builds"
fi

# --- the signing inputs agree with each other (only the upload would tell otherwise) ------------------------------------
# "<SHA-1> "<name>"" of each valid identity in the keychains that matches $2 (a name or a SHA-1). $1: the policy.
identities() { security find-identity -v -p "$1" | sed -n 's/^ *[0-9]*) \([0-9A-F]\{40\} ".*"\).*/\1/p' | grep -iF -- "$2" || true; }
if [ -n "$PROFILE" ]; then
  P="$TMP/profile.plist"
  security cms -D -i "$PROFILE" > "$P" 2>/dev/null || fail "cannot read $PROFILE as a provisioning profile"
  has() { $PB -c "Print :$1" "$P" 2>/dev/null || true; }
  WANT="make one under Profiles > Distribution > Mac App Store Connect"
  ptm=$(has Entitlements:com.apple.developer.team-identifier); pai=$(has Entitlements:com.apple.application-identifier)
  [ "$ptm" = "$TEAM" ] || fail "MAC_TEAM_ID is $TEAM but the profile belongs to team '$ptm'"
  case "$pai" in "$TEAM.$ID"|"$TEAM.*") ;; *) fail "the profile's application identifier is '$pai', expected $TEAM.$ID" ;; esac
  has Platform | grep -q OSX || fail "the profile is not one for macOS: $WANT"
  [ -z "$(has ProvisionedDevices)" ] || fail "the profile names devices, so it is for development: $WANT"
  [ "$(has ProvisionsAllDevices)" != true ] || fail "the profile is a Developer ID one, for apps outside the store: $WANT"
  until=$(plutil -extract ExpirationDate raw -o - "$P")   # 2027-12-24T10:00:00Z
  [[ "$(date -u +%Y-%m-%dT%H:%M:%SZ)" < "$until" ]] || fail "the profile expired on $until: $WANT"
  # The certificate must be one the profile names (after a renewal two can have the same name).
  SIGN_SHA=""; found=$(identities codesigning "$SIGN_ID")
  [ -n "$found" ] || fail "no valid code signing identity '$SIGN_ID' in the keychains (security find-identity -v -p codesigning)"
  for ((i = 0; i < $(plutil -extract DeveloperCertificates raw -o - "$P"); i++)); do
    sha=$(plutil -extract "DeveloperCertificates.$i" raw -o - "$P" | base64 -D | shasum | cut -c1-40 | tr a-f A-F)
    grep -q "^$sha " <<< "$found" && SIGN_SHA=$sha
  done
  [ -n "$SIGN_SHA" ] || fail "the profile was not made with this certificate: make it again with it, or sign with another. In the keychains:"$'\n'"$found"
  echo "profile: $(has Name), until $until"
fi
if [ -n "$INSTALLER_ID" ]; then
  found=$(identities basic "$INSTALLER_ID")
  [ -n "$found" ] || fail "no valid identity '$INSTALLER_ID' in the keychains (security find-identity -v)"
  case "$found" in *'"Developer ID Installer'*) fail "'$INSTALLER_ID' is a Developer ID certificate, for packages outside the store: use Mac Installer Distribution" ;; esac
fi

# --- build ----------------------------------------------------------------------------------------------------------
case "$ARCH" in
  universal) TRIPLES="aarch64-apple-darwin x86_64-apple-darwin" ;;
  arm64) TRIPLES="aarch64-apple-darwin" ;;
  x86_64) TRIPLES="x86_64-apple-darwin" ;;
esac
export MACOSX_DEPLOYMENT_TARGET="$MINOS"   # also in .cargo/config.toml; stated here so the two cannot drift apart unseen
# Read by src/sync.rs and web/build.mjs. The other two make the Windows app update itself: here the store does that.
export GLEANASH_RELAY="$RELAY" GLEANASH_WEB_ORIGIN="$WEB"
unset GLEANASH_RELEASE_SEQ GLEANASH_UPDATE_URL
if [ "$BUILD" = 1 ]; then
  have=$(rustup target list --installed)
  for t in $TRIPLES; do
    echo "$have" | grep -qx "$t" || rustup target add "$t"
  done
  node web/build.mjs --locked   # the page is embedded in the executable (desktop-tauri/build.rs): never a stale web/dist
  for t in $TRIPLES; do
    echo "== cargo build --release --target $t"
    cargo build --locked --release -p gleanash-desktop --target "$t"
  done
fi

mkdir -p "$OUT"
BIN="$OUT/$EXE"
rm -f "$BIN"
set -- $TRIPLES
for t in "$@"; do
  made="target/$t/release/$EXE"
  [ -x "$made" ] || { echo "no $made (run without --no-build)" >&2; exit 1; }
  # Both addresses are plain strings in it (with --no-build it may be the executable of another run).
  for address in "$RELAY" "$WEB"; do
    [ -z "$address" ] || grep -qaF -- "$address" "$made" || fail "$made was not built with $address"
  done
  # The test hooks are compiled out of a release (gleanash::TEST_HOOKS).
  ! grep -qaF GLEANASH_TEST_ "$made" || fail "$made reads the variables of the test runs (GLEANASH_TEST_*)"
done
if [ $# = 2 ]; then
  lipo -create "target/$1/release/$EXE" "target/$2/release/$EXE" -output "$BIN"
else
  cp -X "target/$1/release/$EXE" "$BIN"
fi
lipo -info "$BIN"

# --- the executable: what the review or another Mac would trip over ------------------------------------------------------
for a in $(lipo -archs "$BIN"); do
  own=$(otool -arch "$a" -L "$BIN" | sed 1d | awk '{print $1}' | grep -vE '^(/System/Library/|/usr/lib/)' || true)
  [ -z "$own" ] || fail "the $a executable needs a library that is not the system's: $own"
  min=$(otool -arch "$a" -l "$BIN" | awk '/LC_BUILD_VERSION/ { f = 1 } f && $1 == "minos" { print $2; exit }')
  [ "$min" = "$MINOS" ] || fail "the $a executable is for macOS $min, the bundle says $MINOS"
done
# Every kind of required reason API it calls is declared in the privacy manifest.
nm -u "$BIN" | awk '{print $NF}' | sed 's/\$INODE64$//' | sort -u > "$TMP/imports"
declared() { # declared <category> <name of an import, regex>
  local used; used=$(grep -xE "$2" "$TMP/imports" || true)
  [ -z "$used" ] || grep -q "NSPrivacyAccessedAPICategory$1<" desktop-tauri/macos/PrivacyInfo.xcprivacy || fail "PrivacyInfo.xcprivacy does not declare $1, used:" $used
}
declared FileTimestamp '_(stat|fstat|fstatat|lstat|f?getattrlist|getattrlistat|getattrlistbulk)'
declared DiskSpace '_f?stat(v)?fs'
declared SystemBootTime '_mach_absolute_time'
if grep -qa NSUserDefaults "$BIN"; then echo _NSUserDefaults >> "$TMP/imports"; fi   # (a class: looked up by its name)
declared UserDefaults '_NSUserDefaults'

# --- the bundle -------------------------------------------------------------------------------------------------------
APP="$OUT/$NAME.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
# (`cp -X`: without the extended attributes of the source)
cp -X "$BIN" "$APP/Contents/MacOS/$EXE"
cp -X "$ICON" "$APP/Contents/Resources/icon.icns"
# Resources (the four InfoPlist.strings folders, PrivacyInfo.xcprivacy): the list in tauri.macos.conf.json.
node -e '
  const m = require("./desktop-tauri/tauri.macos.conf.json");
  for (const [s, d] of Object.entries(m.bundle.resources)) console.log(s + "\t" + d);' |
while IFS=$'\t' read -r src dst; do
  mkdir -p "$APP/Contents/Resources/$(dirname "$dst")"
  cp -X "desktop-tauri/$src" "$APP/Contents/Resources/$dst"
done

PLIST="$APP/Contents/Info.plist"
cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleExecutable</key><string>$EXE</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleSupportedPlatforms</key><array><string>MacOSX</string></array>
  <key>CFBundleVersion</key><string>$BUILDNO</string>
  <key>CFBundleShortVersionString</key><string>$VER</string>
  <key>LSMinimumSystemVersion</key><string>$MINOS</string>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
EOF
# The extra keys (desktop-tauri/Info.plist: category, copyright, local network text, languages, high resolution).
$PB -c "Merge desktop-tauri/Info.plist" "$PLIST"
if [ -n "$XCODE" ]; then
  for kv in "DTXcode $DTXCODE" "DTXcodeBuild $DTXCODEBUILD" "DTSDKName macosx$SDK" "DTSDKBuild $SDKBUILD" "DTPlatformName macosx" "DTPlatformVersion $SDK" \
    "DTPlatformBuild $SDKBUILD" "DTCompiler com.apple.compilers.llvm.clang.1_0" "BuildMachineOSBuild $(sw_vers -buildVersion)"; do
    $PB -c "Add :${kv%% *} string ${kv#* }" "$PLIST"
  done
fi
[ -z "$NONEXEMPT" ] || $PB -c "Add :ITSAppUsesNonExemptEncryption bool $NONEXEMPT" "$PLIST"
[ -z "$CODE" ] || $PB -c "Add :ITSEncryptionExportComplianceCode string $CODE" "$PLIST"
plutil -lint "$PLIST" "$APP/Contents/Resources/PrivacyInfo.xcprivacy" >/dev/null

# --- entitlements, signing ------------------------------------------------------------------------------------------
ENT="$OUT/$NAME.entitlements"
cp "$ENT_SRC" "$ENT"
if [ -n "$SIGN_ID" ]; then
  # The two MAS-only keys: an ad-hoc signature cannot carry them (the system would refuse to start such an app).
  $PB -c "Add :com.apple.application-identifier string $TEAM.$ID" "$ENT"
  $PB -c "Add :com.apple.developer.team-identifier string $TEAM" "$ENT"
  cat "$PROFILE" > "$APP/Contents/embedded.provisionprofile"   # (never `cp`: a downloaded file carries com.apple.quarantine)
fi
xattr -cr "$APP"
if [ -n "$SIGN_ID" ]; then
  SIGNED="signed with '$SIGN_ID'"
  codesign --force --sign "$SIGN_SHA" --options runtime --timestamp --entitlements "$ENT" "$APP"
else
  SIGNED="AD-HOC (no MAC_SIGN_IDENTITY): runs on this Mac only, App Store Connect rejects it"
  codesign --force --sign - --options runtime --entitlements "$ENT" "$APP"
fi
codesign --verify --deep --strict "$APP"
echo "version: $VER ($BUILDNO), source $(git rev-parse --short HEAD 2>/dev/null || echo '?')$(git diff --quiet HEAD 2>/dev/null || echo ' with local changes')"
echo "relay: ${RELAY:-none (no --relay): the app adds no device and does not sync until an address is set in its settings}$RELAY_NOTE"
echo "web app: $WEB$WEB_NOTE"
echo "signature: $SIGNED"
echo "export compliance: ${NONEXEMPT:-no key, App Store Connect asks about the build}${CODE:+ (code $CODE)}"
echo "entitlements:"
codesign -d --entitlements - --xml "$APP" 2>/dev/null | plutil -p - | sed 's/^/  /'
echo "bundle size: $(du -sh "$APP" | cut -f1)"

# --- the installer package ----------------------------------------------------------------------------------------------
if [ "$PKG" = 1 ]; then
  SUFFIX=""
  [ -n "$INSTALLER_ID" ] && [ -n "$SIGN_ID" ] || SUFFIX="-unsigned"
  PKGFILE="$OUT/$NAME-$VER-$BUILDNO$SUFFIX.pkg"
  rm -f "$PKGFILE"
  if [ -n "$INSTALLER_ID" ]; then
    productbuild --sign "$INSTALLER_ID" --component "$APP" /Applications "$PKGFILE"
  else
    productbuild --component "$APP" /Applications "$PKGFILE"
    echo "installer: NOT SIGNED (no MAC_INSTALLER_IDENTITY): App Store Connect rejects it"
  fi
  pkgutil --check-signature "$PKGFILE" || true
  # What comes out of the package is what was signed, with no attribute that App Store Connect refuses (com.apple.quarantine).
  pkgutil --expand-full "$PKGFILE" "$TMP/pkg"
  INNER=$(find "$TMP/pkg" -name "$NAME.app" -type d | head -1)
  codesign --verify --deep --strict "$INNER"
  diff -r "$APP" "$INNER" || fail "the package holds another app than $APP"
  left=$(xattr -r "$APP" "$INNER" | sed 's/.*: //' | sort -u | tr '\n' ' ')
  case "$left" in
    '') ;;
    "com.apple.provenance ") echo "note: the files carry com.apple.provenance (made under an app that is not Apple's): run this in Terminal or over ssh for a package without it" ;;
    *) fail "extended attributes in the bundle: $left" ;;
  esac
  echo "package size: $(du -sh "$PKGFILE" | cut -f1)"
fi

echo "$APP"
[ "$PKG" = 1 ] && echo "$PKGFILE"
exit 0
