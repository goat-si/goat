import CoreGraphics
import Foundation
import ImageIO

/// Demo workspace media: any image path resolves to a generated PNG so the feed can show and preview it.
extension PreviewGoatCoreClient {
    public var canLoadWorkspaceMedia: Bool { true }

    public func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL {
        try checkForcedError()
        guard ThreadMediaKind(path: path) == .image else {
            throw GoatCoreError.rpcFailure(message: "No demo media for \(path).")
        }
        let name = "goat-demo-media-\(UInt(bitPattern: path.hashValue)).png"
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(name)
        if FileManager.default.fileExists(atPath: url.path) { return url }
        let width = 600, height = 360
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { throw GoatCoreError.rpcFailure(message: "Could not draw demo media.") }
        context.setFillColor(CGColor(red: 0.20, green: 0.35, blue: 0.78, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.85))
        context.fill(CGRect(x: 40, y: 40, width: 220, height: 140))
        guard let image = context.makeImage(),
              let destination = CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil) else {
            throw GoatCoreError.rpcFailure(message: "Could not write demo media.")
        }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else { throw GoatCoreError.rpcFailure(message: "Could not write demo media.") }
        return url
    }
}
