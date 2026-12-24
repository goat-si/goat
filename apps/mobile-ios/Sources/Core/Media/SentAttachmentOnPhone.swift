import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

extension ThreadMessageAttachment {
    /// A picked file as its message shows it until the host has it.
    init(onPhone item: ComposerAttachmentItem) {
        let url = LiveGoatCoreClient.resolveLocalAttachmentFileURL(from: item.localURI)
        self.init(
            id: item.id, kind: item.mimeType.hasPrefix("image/") ? .image : .file, name: item.fileName, mimeType: item.mimeType,
            sizeBytes: Int((try? LiveGoatCoreClient.regularFileSizeBytes(at: url, name: item.fileName)) ?? 0),
            localPreviewData: PhonePhotoThumbnails.shared.ready(item)
        )
    }

    func showing(_ picture: Data?) -> ThreadMessageAttachment {
        guard let picture, kind == .image else { return self }
        return ThreadMessageAttachment(
            id: id, kind: kind, name: name, mimeType: mimeType, sizeBytes: sizeBytes, source: source, localPreviewData: picture
        )
    }
}

/// Reads a file still on this phone from the phone, since the host may not have it yet. Everything else comes from the host.
struct PhoneFirstAttachmentLoader: SentAttachmentLoading {
    /// Attachment ID to the picked file's address.
    let picked: [String: String]
    let host: (any SentAttachmentLoading)?

    init(picked: [String: String], host: (any SentAttachmentLoading)?) {
        self.picked = picked
        self.host = host
    }

    init(picked items: [ComposerAttachmentItem], host: (any SentAttachmentLoading)?) {
        self.init(picked: Dictionary(items.map { ($0.id, $0.localURI) }, uniquingKeysWith: { first, _ in first }), host: host)
    }

    func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
        if let uri = picked[attachment.id] {
            return try Data(contentsOf: LiveGoatCoreClient.resolveLocalAttachmentFileURL(from: uri), options: .mappedIfSafe)
        }
        guard let host else { throw GoatCoreError.coreBindingNotAttached(operation: "loadSentAttachment") }
        return try await host.loadSentAttachment(thread: thread, attachment: attachment)
    }
}

/// Small copies of picked photos, made off the main thread as soon as a photo is picked. A message being sent shows its
/// photo with them from the first frame, and keeps the same bytes afterwards, so neither the picture nor its height changes.
final class PhonePhotoThumbnails: @unchecked Sendable {
    static let shared = PhonePhotoThumbnails()
    static let limit = 32

    private let lock = NSLock()
    private var made: [String: Data] = [:]
    private var order: [String] = []
    private var running: [String: Task<Data?, Never>] = [:]

    private static func key(_ item: ComposerAttachmentItem) -> String { "\(item.id)|\(item.localURI)" }

    /// The copy, if it was made already.
    func ready(_ item: ComposerAttachmentItem) -> Data? { lock.withLock { made[Self.key(item)] } }

    func isMissing(anyOf items: [ComposerAttachmentItem]) -> Bool { items.contains { $0.mimeType.hasPrefix("image/") && ready($0) == nil } }

    /// Starts on every photo that has no copy yet. Returns whether there was any.
    @discardableResult
    func prepare(_ items: [ComposerAttachmentItem]) -> Bool {
        items.reduce(false) { started, item in task(for: item) != nil || started }
    }

    /// The copies of these files in order, nil for what is no readable photo.
    func pictures(of items: [ComposerAttachmentItem]) async -> [Data?] {
        var pictures: [Data?] = []
        for item in items {
            if let known = ready(item) { pictures.append(known) } else { pictures.append(await task(for: item)?.value) }
        }
        return pictures
    }

    private func task(for item: ComposerAttachmentItem) -> Task<Data?, Never>? {
        guard item.mimeType.hasPrefix("image/") else { return nil }
        let key = Self.key(item)
        return lock.withLock {
            guard made[key] == nil else { return nil }
            if let task = running[key] { return task }
            let task = Task.detached(priority: .userInitiated) { [weak self] () -> Data? in
                let size = ThreadMessageAttachmentsView.attachmentMaxPixelDimension
                let data = Self.thumbnail(at: LiveGoatCoreClient.resolveLocalAttachmentFileURL(from: item.localURI), maxPixelSize: size)
                if let data {
                    // Decoded here, so the bubble's first frame finds the picture in the cache.
                    _ = await GoatImageCache.shared.decode(
                        data: data, key: GoatImageCache.dataCacheKey(for: data, maxPixelDimension: size), maxPixelDimension: size
                    )
                }
                self?.finish(key, data)
                return data
            }
            running[key] = task
            return task
        }
    }

    private func finish(_ key: String, _ data: Data?) {
        lock.withLock {
            running[key] = nil
            guard let data else { return }
            made[key] = data
            order.append(key)
            if order.count > Self.limit { made[order.removeFirst()] = nil }
        }
    }

    /// A file that is small already is shown as it is.
    static let smallFileBytes = 256 * 1024

    /// At most `maxPixelSize` on the longer side, turned as the camera held it. JPEG, or PNG for a picture with transparency.
    static func thumbnail(at url: URL, maxPixelSize: Int) -> Data? {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary) else { return nil }
        if let facts = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
           let width = facts[kCGImagePropertyPixelWidth] as? Int, let height = facts[kCGImagePropertyPixelHeight] as? Int,
           max(width, height) <= maxPixelSize, let data = try? Data(contentsOf: url), data.count <= smallFileBytes { return data }
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                  kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
                  kCGImageSourceThumbnailMaxPixelSize: maxPixelSize,
              ] as CFDictionary) else { return nil }
        let opaque = [CGImageAlphaInfo.none, .noneSkipFirst, .noneSkipLast].contains(image.alphaInfo)
        let data = NSMutableData()
        guard let target = CGImageDestinationCreateWithData(data, (opaque ? UTType.jpeg : .png).identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(target, image, [kCGImageDestinationLossyCompressionQuality: 0.85] as CFDictionary)
        return CGImageDestinationFinalize(target) ? data as Data : nil
    }
}
