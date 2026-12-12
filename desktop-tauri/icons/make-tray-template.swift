// Renders tray-template.png: the logo's glyph (packaging/icon/icon.svg, the black path without the orange tile and the
// bottom bar) as a black-on-transparent image for the macOS menu bar. The system colours a template image itself (dark mode,
// highlighted state). `swift make-tray-template.swift tray-template.png`
import AppKit

let d = "M499.731 143.682 L356.049 0 L456.568 0 L948.619 492.051 L898.359 542.31 L524.216 168.167 C385.642 193.035 280.457 314.668 280.457 460.97 C280.457 625.248 413.079 758.422 576.677 758.422 C640.953 758.422 700.447 737.865 748.995 702.942 C720.272 641.874 658.192 599.599 586.238 599.599 C534.086 599.599 487.121 621.807 454.285 657.283 C458.989 546.171 550.556 457.535 662.826 457.535 C778.105 457.535 871.557 550.987 871.557 666.266 C871.557 750.972 821.099 823.894 748.601 856.615 C759.756 833.211 766.001 807.015 766.001 779.361 C766.001 761.747 763.467 744.725 758.745 728.639 C693.329 806.86 595.004 856.615 485.058 856.615 C288.105 856.615 128.443 696.953 128.443 500 C128.443 303.047 288.105 143.385 485.058 143.385 C489.973 143.385 494.864 143.485 499.731 143.682 Z"
// (the svg writes a command letter right before its first number: "M499.731")
var t: [String] = []
for w in d.split(separator: " ") { if let c = w.first, c.isLetter { t.append(String(c)); if w.count > 1 { t.append(String(w.dropFirst())) } } else { t.append(String(w)) } }
let N = 72, pad = 5.0
// the glyph's box in svg units: x 128.4…948.6, y 0…856.6
let (x0, y0, w, h) = (128.443, 0.0, 948.619 - 128.443, 856.615)
let s = (Double(N) - 2 * pad) / max(w, h)
let ox = (Double(N) - w * s) / 2, oy = (Double(N) - h * s) / 2
func pt(_ a: String, _ b: String) -> CGPoint { CGPoint(x: ox + (Double(a)! - x0) * s, y: Double(N) - (oy + (Double(b)! - y0) * s)) }
let path = CGMutablePath()
var i = 0
while i < t.count {
    switch t[i] {
    case "M": path.move(to: pt(t[i + 1], t[i + 2])); i += 3
    case "L": path.addLine(to: pt(t[i + 1], t[i + 2])); i += 3
    case "C": path.addCurve(to: pt(t[i + 5], t[i + 6]), control1: pt(t[i + 1], t[i + 2]), control2: pt(t[i + 3], t[i + 4])); i += 7
    case "Z": path.closeSubpath(); i += 1
    default: fatalError(t[i])
    }
}
let ctx = CGContext(data: nil, width: N, height: N, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
ctx.setFillColor(CGColor(red: 0, green: 0, blue: 0, alpha: 1))
ctx.addPath(path)
ctx.fillPath(using: .winding)
let rep = NSBitmapImageRep(cgImage: ctx.makeImage()!)
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: CommandLine.arguments[1]))
