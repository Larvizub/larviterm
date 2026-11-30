// Dibuja el icono de Larviterm: `swift scripts/icon.swift <salida.iconset>`
import AppKit

let out = CommandLine.arguments[1]
try! FileManager.default.createDirectory(atPath: out, withIntermediateDirectories: true)

func color(_ hex: UInt32, _ a: CGFloat = 1) -> CGColor {
    CGColor(srgbRed: CGFloat(hex >> 16 & 255) / 255, green: CGFloat(hex >> 8 & 255) / 255,
            blue: CGFloat(hex & 255) / 255, alpha: a)
}

func draw(_ px: Int) -> CGImage {
    let c = CGContext(data: nil, width: px, height: px, bitsPerComponent: 8, bytesPerRow: 0,
                      space: CGColorSpace(name: CGColorSpace.sRGB)!,
                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    c.scaleBy(x: CGFloat(px) / 1024, y: CGFloat(px) / 1024)
    // Rejilla de iconos de macOS: 824 px de lado dentro de 1024.
    let box = CGRect(x: 100, y: 100, width: 824, height: 824)
    let shape = CGPath(roundedRect: box, cornerWidth: 186, cornerHeight: 186, transform: nil)
    c.saveGState()
    c.setShadow(offset: CGSize(width: 0, height: -10), blur: 24, color: color(0x000000, 0.35))
    c.addPath(shape); c.setFillColor(color(0x0e1416)); c.fillPath()
    c.restoreGState()
    c.saveGState()
    c.addPath(shape); c.clip()
    let bg = CGGradient(colorsSpace: nil, colors: [color(0x1d2b2c), color(0x0a1011)] as CFArray, locations: [0, 1])!
    c.drawLinearGradient(bg, start: CGPoint(x: 512, y: 924), end: CGPoint(x: 512, y: 100), options: [])
    c.restoreGState()
    c.addPath(shape); c.setStrokeColor(color(0xffffff, 0.10)); c.setLineWidth(4); c.strokePath()

    // Prompt
    c.setLineCap(.round); c.setLineJoin(.round); c.setLineWidth(74)
    c.setStrokeColor(color(0xb5ee6d))
    c.move(to: CGPoint(x: 268, y: 660)); c.addLine(to: CGPoint(x: 420, y: 512)); c.addLine(to: CGPoint(x: 268, y: 364))
    c.strokePath()

    // Larva: segmentos en arco; la cabeza, más clara, mira al prompt.
    let body: [(CGFloat, CGFloat, CGFloat, UInt32)] = [
        (770, 400, 58, 0x4f8a2f), (712, 470, 64, 0x6cab42), (636, 500, 70, 0x8fcd56), (556, 440, 80, 0xd3f7a0),
    ]
    for (x, y, r, hex) in body {
        c.setFillColor(color(hex))
        c.fillEllipse(in: CGRect(x: x - r, y: y - r, width: r * 2, height: r * 2))
    }
    c.setFillColor(color(0x0e1416))
    c.fillEllipse(in: CGRect(x: 520, y: 440, width: 34, height: 34))
    return c.makeImage()!
}

for (name, px) in [("16x16", 16), ("16x16@2x", 32), ("32x32", 32), ("32x32@2x", 64), ("128x128", 128),
                   ("128x128@2x", 256), ("256x256", 256), ("256x256@2x", 512), ("512x512", 512), ("512x512@2x", 1024)] {
    let rep = NSBitmapImageRep(cgImage: draw(px))
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: "\(out)/icon_\(name).png"))
}
