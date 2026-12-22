import CryptoKit
import Foundation

/// Bytes the media viewer asks for when it needs them: a `data:` image or a kept screenshot. They land in a temporary file
/// the loader owns, so zoom, copy and share work as for any other item.
struct ThreadDeferredMediaSource: Equatable, Sendable {
    let key: String
    let fileName: String
    let load: @Sendable () async throws -> Data

    static func == (lhs: Self, rhs: Self) -> Bool { lhs.key == rhs.key && lhs.fileName == rhs.fileName }
}

/// A `data:image/...` source of a markdown image, within fixed bounds. Raster types must be base64 and start with their
/// file signature; SVG may be base64 or percent-encoded and is only ever drawn by `ThreadSafeSVG`.
struct ThreadDataImage: Equatable {
    static let maxRasterBytes = 5 * 1024 * 1024
    /// RN `MAX_SVG_XML_BYTES` (`components/markdown/MarkdownImage.tsx:46`).
    static let maxSVGBytes = 2 * 1024 * 1024
    /// The whole URL: the largest raster payload in base64 plus its header.
    static let maxSourceLength = (maxRasterBytes + 2) / 3 * 4 + 256
    private static let rasterTypes: Set<String> = ["image/png", "image/jpeg", "image/jpg", "image/gif", "image/webp"]

    let data: Data
    let fileName: String

    struct Header: Equatable {
        let isSVG: Bool
        let isBase64: Bool
        let payloadOffset: Int
        /// The name the viewer draws by; the decoded bytes give the raster file its real extension.
        let fileName: String
    }

    static func isDataURL(_ source: String) -> Bool {
        source.prefix(5).lowercased() == "data:"
    }

    /// Reads only the start of the URL, so it is safe while drawing. Nil for another type or an oversized URL.
    static func header(_ source: String) -> Header? {
        guard isDataURL(source), source.utf8.count <= maxSourceLength,
              let comma = source.utf8.prefix(256).firstIndex(of: UInt8(ascii: ",")) else { return nil }
        let offset = source.utf8.distance(from: source.utf8.startIndex, to: comma) + 1
        guard offset < source.utf8.count,
              let meta = String(source.utf8[source.utf8.index(source.utf8.startIndex, offsetBy: 5)..<comma]) else { return nil }
        let parts = meta.split(separator: ";").map { $0.lowercased() }
        guard let type = parts.first else { return nil }
        let isBase64 = parts.dropFirst().contains("base64")
        if type == "image/svg+xml" { return Header(isSVG: true, isBase64: isBase64, payloadOffset: offset, fileName: "image.svg") }
        guard rasterTypes.contains(type), isBase64 else { return nil }
        let ext = type == "image/jpeg" || type == "image/jpg" ? "jpg" : String(type.dropFirst("image/".count))
        return Header(isSVG: false, isBase64: true, payloadOffset: offset, fileName: "image." + ext)
    }

    static func decode(_ source: String) throws -> ThreadDataImage {
        let malformed = CocoaError(.fileReadCorruptFile)
        guard let header = header(source) else { throw malformed }
        var payload = String(decoding: source.utf8.dropFirst(header.payloadOffset), as: UTF8.self)
        if payload.contains("%") {
            guard let decoded = payload.removingPercentEncoding else { throw malformed }
            payload = decoded
        }
        let data: Data
        if header.isBase64 {
            payload += String(repeating: "=", count: (4 - payload.utf8.count % 4) % 4)
            guard let decoded = Data(base64Encoded: payload) else { throw malformed }
            data = decoded
        } else {
            data = Data(payload.utf8)
        }
        if header.isSVG {
            guard !data.isEmpty, data.count <= maxSVGBytes, ThreadSafeSVG.looksLikeSVG(data) else { throw malformed }
        } else {
            guard data.count <= maxRasterBytes, hasRasterSignature(data) else { throw malformed }
        }
        return ThreadDataImage(data: data, fileName: header.fileName)
    }

    private static func hasRasterSignature(_ data: Data) -> Bool {
        let head = [UInt8](data.prefix(12))
        return head.starts(with: [0x89, 0x50, 0x4E, 0x47]) || head.starts(with: [0xFF, 0xD8, 0xFF])
            || head.starts(with: Array("GIF8".utf8))
            || (head.count == 12 && head.starts(with: Array("RIFF".utf8)) && head[8...].elementsEqual("WEBP".utf8))
    }

    /// The viewer item's source, or nil when the URL is not a drawable image.
    static func mediaSource(_ source: String) -> ThreadDeferredMediaSource? {
        guard let header = header(source) else { return nil }
        let digest = SHA256.hash(data: Data(source.utf8)).map { String(format: "%02x", $0) }.joined()
        return ThreadDeferredMediaSource(key: "data:" + digest, fileName: header.fileName) {
            try await Task.detached(priority: .userInitiated) { try decode(source).data }.value
        }
    }
}
