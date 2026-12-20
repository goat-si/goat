import CoreGraphics
import Foundation
import ImageIO

/// Demo workspace media: an image path resolves to a generated PNG, a PDF to the Files lane's demo PDF and an audio path to a
/// short silent WAV, so the feed's viewers work in demo mode.
extension PreviewGoatCoreClient {
    public var canLoadWorkspaceMedia: Bool { true }

    public func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL {
        try checkForcedError()
        switch ThreadMediaKind(path: path) {
        case .pdf:
            guard let data = PreviewFileFixtures.pdfData() else { throw GoatCoreError.rpcFailure(message: "Could not draw demo PDF.") }
            return try Self.writeDemoMedia(data, name: "goat-demo-media-\(UInt(bitPattern: path.hashValue)).pdf")
        case .audio:
            return try Self.writeDemoMedia(Self.silentWAV(), name: "goat-demo-media-\(UInt(bitPattern: path.hashValue)).wav")
        default:
            break
        }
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

extension PreviewGoatCoreClient {
    static func writeDemoMedia(_ data: Data, name: String) throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(name)
        if !FileManager.default.fileExists(atPath: url.path) { try data.write(to: url) }
        return url
    }

    /// One second of silence, 8 kHz mono 16-bit PCM.
    static func silentWAV() -> Data {
        let sampleRate: UInt32 = 8_000, samples: UInt32 = 8_000, bytesPerSample: UInt16 = 2
        let dataSize = samples * UInt32(bytesPerSample)
        var data = Data()
        func append<T: FixedWidthInteger>(_ value: T) { withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) } }
        data.append(contentsOf: Array("RIFF".utf8)); append(UInt32(36) + dataSize)
        data.append(contentsOf: Array("WAVEfmt ".utf8)); append(UInt32(16)); append(UInt16(1)); append(UInt16(1))
        append(sampleRate); append(sampleRate * UInt32(bytesPerSample)); append(bytesPerSample); append(UInt16(16))
        data.append(contentsOf: Array("data".utf8)); append(dataSize)
        data.append(Data(count: Int(dataSize)))
        return data
    }
}
