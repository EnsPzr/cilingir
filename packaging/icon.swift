// assets/icon.svg -> PNG: swift icon.swift <svg> <çıktı klasörü>
import AppKit
let svg = NSImage(contentsOfFile: CommandLine.arguments[1])!, out = CommandLine.arguments[2]
for px in [16, 32, 64, 128, 256, 512, 1024] {
    let r = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: r)
    NSGraphicsContext.current!.imageInterpolation = .high
    svg.draw(in: NSRect(x: 0, y: 0, width: px, height: px))
    NSGraphicsContext.current!.flushGraphics()
    try! r.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: "\(out)/\(px).png"))
}
