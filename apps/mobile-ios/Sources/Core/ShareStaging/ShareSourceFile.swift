import Foundation
import UniformTypeIdentifiers

/// A file another app shares. The share extension ends when it uses about 120 MB, so the file is measured and copied, and never read into
/// memory. The extension and the app both compile this folder.
struct ShareSourceFile: Sendable {
    enum Problem: Error, Equatable { case tooLarge, unreadable }

    struct ImageFormat: Equatable, Sendable {
        let fileExtension: String
        let mimeType: String
    }

    let url: URL
    let byteCount: Int64
    let mimeType: String

    init(_ url: URL, maxBytes: Int64) throws(Problem) {
        guard url.isFileURL,
              let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey, .contentTypeKey]),
              values.isRegularFile == true, values.isSymbolicLink != true,
              let size = values.fileSize, size > 0 else { throw .unreadable }
        guard Int64(size) <= maxBytes else { throw .tooLarge }
        self.url = url
        byteCount = Int64(size)
        mimeType = values.contentType?.preferredMIMEType ?? "application/octet-stream"
    }

    /// What the first bytes say, whatever the file is called. Nil for anything but a picture the app can show.
    func imageFormat() -> ImageFormat? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        return (try? handle.read(upToCount: 12)).flatMap(Self.imageFormat)
    }

    func copy(to destination: URL) throws(Problem) {
        do { try FileManager.default.copyItem(at: url, to: destination) } catch { throw .unreadable }
    }

    static func imageFormat(of header: Data) -> ImageFormat? {
        let bytes = [UInt8](header.prefix(12))
        func has(_ expected: [UInt8], at start: Int = 0) -> Bool { bytes.dropFirst(start).starts(with: expected) }
        if has([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) { return ImageFormat(fileExtension: "png", mimeType: "image/png") }
        if has([0xFF, 0xD8, 0xFF]) { return ImageFormat(fileExtension: "jpg", mimeType: "image/jpeg") }
        if has(Array("GIF87a".utf8)) || has(Array("GIF89a".utf8)) { return ImageFormat(fileExtension: "gif", mimeType: "image/gif") }
        if has(Array("RIFF".utf8)), has(Array("WEBP".utf8), at: 8) { return ImageFormat(fileExtension: "webp", mimeType: "image/webp") }
        guard bytes.count == 12, has(Array("ftyp".utf8), at: 4) else { return nil }
        let brand = String(decoding: bytes[8...], as: UTF8.self).lowercased()
        if brand.hasPrefix("hei") || brand.hasPrefix("hev") || brand == "mif1" || brand == "msf1" {
            return ImageFormat(fileExtension: "heic", mimeType: "image/heic")
        }
        return brand == "avif" || brand == "avis" ? ImageFormat(fileExtension: "avif", mimeType: "image/avif") : nil
    }
}
