#!/bin/sh
# Xcode's "Build the Rust library" phase: makes the static library of `gleanash-mobile` for the platform and configuration
# Xcode builds, where the app target links it from ($BUILT_PRODUCTS_DIR). Cargo decides what is out of date.
#
# `GLEANASH_RELAY` and `GLEANASH_WEB_ORIGIN` (build settings, or the environment of xcodebuild) are compiled in: without them
# the app can neither add a device nor sync (packaging/build-ios.sh sets them).
set -eu

case "$PLATFORM_NAME" in
  iphoneos) target=aarch64-apple-ios ;;
  iphonesimulator) target=aarch64-apple-ios-sim ;;
  *) echo "error: no Rust target for $PLATFORM_NAME" >&2; exit 1 ;;
esac
root=$(cd "$SRCROOT/../.." && pwd)
[ -f "$root/web/dist/index.html" ] || { echo "error: no web build: run 'node web/build.mjs' in $root" >&2; exit 1; }

# Xcode's environment is for the app's platform; build scripts and proc macros are compiled for this Mac.
for v in GLEANASH_RELAY GLEANASH_WEB_ORIGIN; do eval "[ -n \"\${$v:-}\" ] || unset $v"; done
profile=debug
set -- rustc --lib -p gleanash-mobile --crate-type staticlib --target "$target"
if [ "$CONFIGURATION" = Release ]; then profile=release; set -- "$@" --release; fi
if [ -n "${GLEANASH_FEATURES:-}" ]; then set -- "$@" --features "$GLEANASH_FEATURES"; fi

cd "$root"
target_dir=${CARGO_TARGET_DIR:-$root/target}
PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
export PATH
env -u SDKROOT -u LD -u LDPLUSPLUS -u CC -u CXX -u LIBRARY_PATH -u MACOSX_DEPLOYMENT_TARGET -u SWIFT_DEBUG_INFORMATION_FORMAT \
  IPHONEOS_DEPLOYMENT_TARGET="$IPHONEOS_DEPLOYMENT_TARGET" CARGO_TARGET_DIR="$target_dir" cargo "$@"

mkdir -p "$BUILT_PRODUCTS_DIR"
cmp -s "$target_dir/$target/$profile/libglmobile.a" "$BUILT_PRODUCTS_DIR/libglmobile.a" || cp "$target_dir/$target/$profile/libglmobile.a" "$BUILT_PRODUCTS_DIR/libglmobile.a"
