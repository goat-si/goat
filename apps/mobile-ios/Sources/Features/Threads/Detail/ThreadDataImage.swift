import CryptoKit
import Foundation

/// Bytes the media viewer asks for when it needs them: a `data:` image, a kept screenshot or a remote SVG. They land in a
/// temporary file the loader owns, so zoom, copy and share work as for any other item.
struct ThreadDeferredMediaSource: Equatable, Sendable {
    let key: String
    let fileName: String
    /// Where the bytes come from when that is a link the person can copy.
    var remoteURL: URL? = nil
    let load: @Sendable () async throws -> Data

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.key == rhs.key && lhs.fileName == rhs.fileName && lhs.remoteURL == rhs.remoteURL
    }
}

/// Downloads an SVG behind a link so `ThreadSafeSVG` can draw it. A web view opened on the URL would run its scripts.
enum ThreadRemoteSVG {
    private static let session: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpShouldSetCookies = false
        configuration.httpCookieAcceptPolicy = .never
        configuration.urlCache = nil
        configuration.timeoutIntervalForRequest = 20
        // A byte limit alone would let a slow answer run for days.
        configuration.timeoutIntervalForResource = 60
        return URLSession(configuration: configuration)
    }()

    static func matches(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https" else { return false }
        return ThreadMediaKind.fileExtension(url.path) == "svg"
    }

    static func source(for url: URL) -> ThreadDeferredMediaSource {
        ThreadDeferredMediaSource(key: "svg:" + url.absoluteString, fileName: fileName(url), remoteURL: url) {
            try await download(url, session: session)
        }
    }

    /// The link's own file name, short and without separators, so it can name a file.
    private static func fileName(_ url: URL) -> String {
        let unsafe = CharacterSet(charactersIn: "/\\:").union(.controlCharacters)
        return String(url.lastPathComponent.components(separatedBy: unsafe).joined(separator: "_").suffix(100))
    }

    /// Stops at the first byte over the limit, whatever length the server declares.
    static func download(_ url: URL, session: URLSession, limit: Int = ThreadDataImage.maxSVGBytes) async throws -> Data {
        var request = URLRequest(url: url)
        request.setValue("image/svg+xml", forHTTPHeaderField: "Accept")
        let (bytes, response) = try await session.bytes(for: request)
        defer { bytes.task.cancel() }
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else { throw URLError(.badServerResponse) }
        guard response.expectedContentLength <= Int64(limit) else { throw URLError(.dataLengthExceedsMaximum) }
        var data = Data()
        for try await byte in bytes {
            guard data.count < limit else { throw URLError(.dataLengthExceedsMaximum) }
            data.append(byte)
        }
        guard ThreadSafeSVG.looksLikeSVG(data) else { throw URLError(.cannotDecodeContentData) }
        return data
    }
}

/// Content hashes of `data:` images. The feed builds its image values again on every pass over a message, and a source can be
/// megabytes long, so each one is hashed once and remembered while memory allows.
final class ThreadDataImageDigests: @unchecked Sendable {
    static let shared = ThreadDataImageDigests()

    /// `NSCache` is safe to use from any thread.
    private let digests = NSCache<NSString, NSString>()
    private let lock = NSLock()
    private var hashes = 0

    init() {
        digests.countLimit = 64
        digests.totalCostLimit = 16 * 1024 * 1024
    }

    /// How many sources were hashed, for tests.
    var hashCount: Int { lock.withLock { hashes } }

    func digest(of source: String) -> String {
        let key = source as NSString
        if let known = digests.object(forKey: key) { return known as String }
        let digest = SHA256.hash(data: Data(source.utf8)).map { String(format: "%02x", $0) }.joined()
        lock.withLock { hashes += 1 }
        digests.setObject(digest as NSString, forKey: key, cost: source.utf8.count)
        return digest
    }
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

    /// What tells an image apart from others: the content hash of a drawable `data:` URL, else the source itself. A refused
    /// URL can have any length and is never hashed.
    static func contentID(_ source: String) -> String {
        header(source) == nil ? source : "data:" + ThreadDataImageDigests.shared.digest(of: source)
    }

    /// The viewer item's source under the image's `contentID`, or nil when the URL is not a drawable image.
    static func mediaSource(_ source: String, contentID: String) -> ThreadDeferredMediaSource? {
        guard let header = header(source) else { return nil }
        return ThreadDeferredMediaSource(key: contentID, fileName: header.fileName) {
            try await Task.detached(priority: .userInitiated) { try decode(source).data }.value
        }
    }
}
