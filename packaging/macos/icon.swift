// Makes the app icon from the logo, in this folder:
//   swift icon.swift ../../assets/logo.svg AppIcon.iconset && iconutil -c icns AppIcon.iconset && rm -r AppIcon.iconset
import AppKit
let logo = NSImage(contentsOfFile: CommandLine.arguments[1])!, out = CommandLine.arguments[2]
try! FileManager.default.createDirectory(atPath: out, withIntermediateDirectories: true)
for (points, scale) in [(16, 1), (16, 2), (32, 1), (32, 2), (128, 1), (128, 2), (256, 1), (256, 2), (512, 1), (512, 2)] {
    let px = points * scale
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let margin = CGFloat(px) * 100 / 1024 // Apple's icon grid
    logo.draw(in: NSRect(x: 0, y: 0, width: px, height: px).insetBy(dx: margin, dy: margin))
    let name = "icon_\(points)x\(points)" + (scale == 2 ? "@2x" : "") + ".png"
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out + "/" + name))
}
