import CoreGraphics
import Foundation
import ImageIO

/// A plain stand-in phone screen for the preview client's demo streams (a dark home screen with a grid of rounded
/// squares and a dock), encoded as PNG. Used only by PreviewDevicePreviewClient when demoStreams is on.
enum DevicePreviewDemoFrames {
    static func frame(seq: UInt64, width: Int = 590, height: Int = 1278) -> DevicePreviewFrame {
        DevicePreviewFrame(seq: seq, width: width, height: height, imageData: png(width: width, height: height))
    }

    static func png(width: Int, height: Int) -> Data {
        let space = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return Data() }
        context.setFillColor(CGColor(srgbRed: 0.16, green: 0.18, blue: 0.22, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let landscape = width > height
        let columns = landscape ? 6 : 4
        let rows = landscape ? 3 : 6
        let side = CGFloat(min(width, height)) * (landscape ? 0.16 : 0.15)
        let gap = (CGFloat(width) - CGFloat(columns) * side) / CGFloat(columns + 1)
        let top = CGFloat(height) * 0.12
        for row in 0..<rows {
            for column in 0..<columns {
                let shade = 0.42 + 0.06 * CGFloat((row + column) % 5)
                context.setFillColor(CGColor(srgbRed: shade, green: shade + 0.02, blue: shade + 0.05, alpha: 1))
                let x = gap + CGFloat(column) * (side + gap)
                let y = CGFloat(height) - top - CGFloat(row + 1) * (side * 1.35)
                context.addPath(CGPath(
                    roundedRect: CGRect(x: x, y: y, width: side, height: side),
                    cornerWidth: side * 0.22, cornerHeight: side * 0.22, transform: nil
                ))
                context.fillPath()
            }
        }
        context.setFillColor(CGColor(srgbRed: 0.30, green: 0.32, blue: 0.36, alpha: 1))
        let dock = CGRect(x: CGFloat(width) * 0.05, y: CGFloat(height) * 0.02, width: CGFloat(width) * 0.9, height: side * 1.25)
        context.addPath(CGPath(roundedRect: dock, cornerWidth: side * 0.3, cornerHeight: side * 0.3, transform: nil))
        context.fillPath()
        guard let image = context.makeImage() else { return Data() }
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data as CFMutableData, "public.png" as CFString, 1, nil) else {
            return Data()
        }
        CGImageDestinationAddImage(destination, image, nil)
        CGImageDestinationFinalize(destination)
        return data as Data
    }
}
