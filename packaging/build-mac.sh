#!/bin/bash
# The Mac App Store build. Universal (arm64 + x86_64) release binary -> Gleanash.app -> codesign
# -> productbuild -> .pkg, all of it without Xcode projects and without the Tauri CLI (the app is built with plain
# `cargo build`, like packaging/mac-dev-sandbox.sh does for the development bundle).
#
#   packaging/build-mac.sh [--out DIR] [--arch universal|arm64|x86_64] [--no-build] [--no-pkg]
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
#   MAC_USES_NON_EXEMPT_ENCRYPTION   `true` or `false`: overrides ITSAppUsesNonExemptEncryption. Unset: desktop-tauri/Info.plist's value
#                          (true: the app's encryption is not exempt)
#   MAC_ENCRYPTION_COMPLIANCE_CODE   writes ITSEncryptionExportComplianceCode (after Apple approved the documents)
# MAC_SIGN_IDENTITY, MAC_PROVISION_PROFILE and MAC_TEAM_ID go together: all three or none.
#
# Prints the bundle and the package path as the last two lines. Heavy: two release builds of the whole workspace
# (10+ minutes cold). Not for the laptop while a person is using it.
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
[ "$(uname)" = Darwin ] || { echo "build-mac.sh runs on macOS only" >&2; exit 2; }

OUT="target/mac-release"; ARCH=universal; BUILD=1; PKG=1
while [ $# -gt 0 ]; do
  case "$1" in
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
for t in lipo codesign productbuild plutil pkgutil xcrun node cargo; do
  command -v "$t" >/dev/null || { echo "missing tool: $t (Xcode command line tools, node, rustup)" >&2; exit 2; }
done
PB=/usr/libexec/PlistBuddy
[ -x "$PB" ] || { echo "missing $PB" >&2; exit 2; }

SIGN_ID="${MAC_SIGN_IDENTITY:-}"; PROFILE="${MAC_PROVISION_PROFILE:-}"; TEAM="${MAC_TEAM_ID:-}"
INSTALLER_ID="${MAC_INSTALLER_IDENTITY:-}"; BUILDNO="${MAC_BUILD_NUMBER:-1}"
# The three app-signing values go together: a half-set environment is a mistake, not "ad-hoc".
nset=0; [ -n "$SIGN_ID" ] && nset=$((nset + 1)); [ -n "$PROFILE" ] && nset=$((nset + 1)); [ -n "$TEAM" ] && nset=$((nset + 1))
if [ "$nset" != 0 ] && [ "$nset" != 3 ]; then
  echo "MAC_SIGN_IDENTITY, MAC_PROVISION_PROFILE and MAC_TEAM_ID go together (got $nset of 3)" >&2; exit 2
fi
[ -z "$PROFILE" ] || [ -f "$PROFILE" ] || { echo "MAC_PROVISION_PROFILE: no file $PROFILE" >&2; exit 2; }
case "$BUILDNO" in ''|*[!0-9.]*) echo "MAC_BUILD_NUMBER: digits and dots only (CFBundleVersion)" >&2; exit 2 ;; esac
case "${MAC_USES_NON_EXEMPT_ENCRYPTION:-}" in ''|true|false) ;; *) echo "MAC_USES_NON_EXEMPT_ENCRYPTION: true or false" >&2; exit 2 ;; esac

# --- the values come from the Tauri config (tauri.macos.conf.json over tauri.conf.json) ---------------------------------
conf() { # conf <dotted.path>: the merged value, "" when absent
  node -e '
    const fs = require("fs"), rd = (p) => JSON.parse(fs.readFileSync(p, "utf8"));
    const b = rd("desktop-tauri/tauri.conf.json"), m = rd("desktop-tauri/tauri.macos.conf.json");
    const merged = { ...b, ...m, bundle: { ...b.bundle, ...m.bundle } };
    let v = merged; for (const k of process.argv[1].split(".")) v = v == null ? v : v[k];
    console.log(v == null ? "" : typeof v === "object" ? JSON.stringify(v) : v);' "$1"
}
ID=$(conf identifier); NAME=$(conf productName); EXE=$(conf mainBinaryName); VER=$(conf version)
MINOS=$(conf bundle.macOS.minimumSystemVersion); ENT_SRC="desktop-tauri/$(conf bundle.macOS.entitlements)"
ICON=$(node -e 'const m=require("./desktop-tauri/tauri.macos.conf.json");console.log(m.bundle.icon.find(i=>i.endsWith(".icns")))')
ICON="desktop-tauri/$ICON"
for v in ID NAME EXE VER MINOS; do [ -n "${!v}" ] || { echo "config value $v is empty" >&2; exit 1; }; done
[ "$ID" = app.gleanash ] || { echo "identifier is $ID, expected app.gleanash (tauri.macos.conf.json)" >&2; exit 1; }
[ -f "$ENT_SRC" ] && [ -f "$ICON" ] || { echo "missing $ENT_SRC or $ICON (packaging/make-mac-icns.sh makes the icon)" >&2; exit 1; }

# --- the signing inputs agree with each other (a wrong profile is only found by the upload otherwise) -------------------
if [ -n "$PROFILE" ]; then
  PROFILE_PLIST=$(mktemp -t gleanash-profile)
  security cms -D -i "$PROFILE" > "$PROFILE_PLIST" 2>/dev/null || { echo "cannot read $PROFILE as a provisioning profile" >&2; exit 2; }
  ptm=$($PB -c "Print :Entitlements:com.apple.developer.team-identifier" "$PROFILE_PLIST" 2>/dev/null || true)
  pai=$($PB -c "Print :Entitlements:com.apple.application-identifier" "$PROFILE_PLIST" 2>/dev/null || true)
  rm -f "$PROFILE_PLIST"
  [ "$ptm" = "$TEAM" ] || { echo "MAC_TEAM_ID is $TEAM but the profile belongs to team '$ptm'" >&2; exit 2; }
  case "$pai" in "$TEAM.$ID"|"$TEAM.*") ;; *) echo "the profile's application identifier is '$pai', expected $TEAM.$ID" >&2; exit 2 ;; esac
fi

# --- build ----------------------------------------------------------------------------------------------------------
case "$ARCH" in
  universal) TRIPLES="aarch64-apple-darwin x86_64-apple-darwin" ;;
  arm64) TRIPLES="aarch64-apple-darwin" ;;
  x86_64) TRIPLES="x86_64-apple-darwin" ;;
esac
export MACOSX_DEPLOYMENT_TARGET="$MINOS"   # also in .cargo/config.toml; stated here so the two cannot drift apart unseen
if [ "$BUILD" = 1 ]; then
  have=$(rustup target list --installed)
  for t in $TRIPLES; do
    echo "$have" | grep -qx "$t" || rustup target add "$t"
  done
  node web/build.mjs        # the page is embedded in the executable (desktop-tauri/build.rs): never a stale web/dist
  for t in $TRIPLES; do
    echo "== cargo build --release --target $t"
    cargo build --release -p gleanash-desktop --target "$t"
  done
fi

mkdir -p "$OUT"
BIN="$OUT/$EXE"
rm -f "$BIN"
set -- $TRIPLES
for t in "$@"; do [ -x "target/$t/release/$EXE" ] || { echo "no target/$t/release/$EXE (run without --no-build)" >&2; exit 1; }; done
if [ $# = 2 ]; then
  lipo -create "target/$1/release/$EXE" "target/$2/release/$EXE" -output "$BIN"
else
  cp "target/$1/release/$EXE" "$BIN"
fi
lipo -info "$BIN"

# --- the bundle -------------------------------------------------------------------------------------------------------
APP="$OUT/$NAME.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/$EXE"
cp "$ICON" "$APP/Contents/Resources/icon.icns"
# Resources (the four InfoPlist.strings folders, PrivacyInfo.xcprivacy): the list in tauri.macos.conf.json.
node -e '
  const m = require("./desktop-tauri/tauri.macos.conf.json");
  for (const [s, d] of Object.entries(m.bundle.resources)) console.log(s + "\t" + d);' |
while IFS=$'\t' read -r src dst; do
  mkdir -p "$APP/Contents/Resources/$(dirname "$dst")"
  cp "desktop-tauri/$src" "$APP/Contents/Resources/$dst"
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
  <key>CFBundleVersion</key><string>$BUILDNO</string>
  <key>CFBundleShortVersionString</key><string>$VER</string>
  <key>LSMinimumSystemVersion</key><string>$MINOS</string>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
EOF
# The extra keys (desktop-tauri/Info.plist: category, copyright, local network text, languages, high resolution).
$PB -c "Merge desktop-tauri/Info.plist" "$PLIST"
if [ -n "${MAC_USES_NON_EXEMPT_ENCRYPTION:-}" ]; then
  $PB -c "Delete :ITSAppUsesNonExemptEncryption" "$PLIST" 2>/dev/null || true   # (desktop-tauri/Info.plist sets it)
  $PB -c "Add :ITSAppUsesNonExemptEncryption bool ${MAC_USES_NON_EXEMPT_ENCRYPTION}" "$PLIST"
fi
if [ -n "${MAC_ENCRYPTION_COMPLIANCE_CODE:-}" ]; then
  $PB -c "Add :ITSEncryptionExportComplianceCode string ${MAC_ENCRYPTION_COMPLIANCE_CODE}" "$PLIST"
fi
plutil -lint "$PLIST" "$APP/Contents/Resources/PrivacyInfo.xcprivacy" >/dev/null

# Clear extended attributes (quarantine, ...) before sealing. `com.apple.provenance` is the kernel's and cannot be removed; it shows up as `._*` entries in the .pkg bom.
xattr -cr "$APP"

# --- entitlements, signing ------------------------------------------------------------------------------------------
ENT="$OUT/$NAME.entitlements"
cp "$ENT_SRC" "$ENT"
if [ -n "$SIGN_ID" ]; then
  # The two MAS-only keys: an ad-hoc signature cannot carry them (the system would refuse to start such an app).
  $PB -c "Add :com.apple.application-identifier string $TEAM.$ID" "$ENT"
  $PB -c "Add :com.apple.developer.team-identifier string $TEAM" "$ENT"
  cp "$PROFILE" "$APP/Contents/embedded.provisionprofile"
  SIGNED="signed with '$SIGN_ID'"
  codesign --force --sign "$SIGN_ID" --options runtime --timestamp --entitlements "$ENT" "$APP"
else
  SIGNED="AD-HOC (no MAC_SIGN_IDENTITY): runs on this Mac only, App Store Connect rejects it"
  codesign --force --sign - --options runtime --entitlements "$ENT" "$APP"
fi
codesign --verify --deep --strict "$APP"
echo "signature: $SIGNED"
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
  echo "package size: $(du -sh "$PKGFILE" | cut -f1)"
fi

echo "$APP"
[ "$PKG" = 1 ] && echo "$PKGFILE"
exit 0
