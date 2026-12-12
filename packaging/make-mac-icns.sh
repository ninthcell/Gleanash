#!/bin/bash
# Builds packaging/icon/icon.icns from packaging/icon/icon-1024.png (the Windows icon art).
# The art is edge to edge; a Mac icon sits inside the 824 x 824 square of the 1024 x 1024 canvas (Apple's icon grid),
# so each size is the art scaled to 80.5 % and centred on a transparent canvas. Run it again when the art changes and
# commit the .icns (packaging/build-mac.sh only reads it). macOS only: swift (CoreGraphics) and iconutil.
set -euo pipefail
cd "$(dirname "$0")/.."
[ "$(uname)" = Darwin ] || { echo "make-mac-icns.sh runs on macOS only" >&2; exit 2; }
SRC=packaging/icon/icon-1024.png
OUT=packaging/icon/icon.icns
SET=$(mktemp -d)/Gleanash.iconset
mkdir -p "$SET"
SWIFT=$(mktemp -d)/pad.swift
cat > "$SWIFT" <<'SW'
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers
// pad <src.png> <size> <out.png>: the art scaled to 824/1024 of <size>, centred on a transparent <size> x <size> canvas.
let a = CommandLine.arguments
guard a.count == 4, let size = Int(a[2]),
      let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: a[1]) as CFURL, nil),
      let img = CGImageSourceCreateImageAtIndex(src, 0, nil),
      let ctx = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
                          space: CGColorSpace(name: CGColorSpace.sRGB)!,
                          bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
else { FileHandle.standardError.write("usage: pad src size out\n".data(using: .utf8)!); exit(2) }
ctx.interpolationQuality = .high
let inner = Double(size) * 824.0 / 1024.0
let off = (Double(size) - inner) / 2
ctx.draw(img, in: CGRect(x: off, y: off, width: inner, height: inner))
let dst = CGImageDestinationCreateWithURL(URL(fileURLWithPath: a[3]) as CFURL, UTType.png.identifier as CFString, 1, nil)!
CGImageDestinationAddImage(dst, ctx.makeImage()!, nil)
guard CGImageDestinationFinalize(dst) else { exit(1) }
SW
for spec in 16:icon_16x16 32:icon_16x16@2x 32:icon_32x32 64:icon_32x32@2x 128:icon_128x128 256:icon_128x128@2x 256:icon_256x256 512:icon_256x256@2x 512:icon_512x512 1024:icon_512x512@2x; do
  swift "$SWIFT" "$SRC" "${spec%%:*}" "$SET/${spec#*:}.png"
done
iconutil -c icns "$SET" -o "$OUT"
echo "$OUT"
