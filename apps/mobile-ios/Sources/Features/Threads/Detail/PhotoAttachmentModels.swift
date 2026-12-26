import CoreGraphics
import CryptoKit
import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
#if canImport(PhotosUI)
import PhotosUI
#endif
#if canImport(UIKit) && !os(macOS)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Configurable safety bounds for photo attachment drafting and off-main-actor compression.
public struct PhotoAttachmentLimits: Sendable, Equatable {
    public let maxAttachments: Int
    public let maxBytesPerAttachment: Int
    public let maxTotalBytes: Int
    public let maxPixelDimension: Int
    public let thumbnailMaxPixelDimension: Int
    public let jpegCompressionQuality: Double

    public static let `default` = PhotoAttachmentLimits()

    public init(
        maxAttachments: Int = 8,
        maxBytesPerAttachment: Int = 10 * 1024 * 1024,
        maxTotalBytes: Int = 25 * 1024 * 1024,
        maxPixelDimension: Int = 2048,
        thumbnailMaxPixelDimension: Int = 240,
        jpegCompressionQuality: Double = 0.82
    ) {
        self.maxAttachments = max(1, maxAttachments)
        self.maxBytesPerAttachment = max(1, maxBytesPerAttachment)
        self.maxTotalBytes = max(self.maxBytesPerAttachment, maxTotalBytes)
        self.maxPixelDimension = max(64, maxPixelDimension)
        self.thumbnailMaxPixelDimension = max(32, thumbnailMaxPixelDimension)
        self.jpegCompressionQuality = min(max(jpegCompressionQuality, 0.2), 1.0)
    }
}

/// Typed validation and processing errors surfaced cleanly in the attachment picker UI.
public enum PhotoAttachmentValidationError: Error, Sendable, Equatable, LocalizedError {
    case emptyPayload(fileName: String)
    case attachmentCapReached(maxCount: Int)
    case fileTooLarge(fileName: String, byteCount: Int, maxBytes: Int)
    case totalSizeLimitExceeded(totalBytes: Int, maxTotalBytes: Int)
    case duplicateAttachment(id: String)
    case unsupportedImageData(fileName: String)
    case unsupportedMimeType(fileName: String, mimeType: String)

    public var errorDescription: String? { localizedDescription(locale: nil) }

    func localizedDescription(locale: Locale?) -> String {
        switch self {
        case .emptyPayload(let fileName):
            return GoatL10n.sourceText("\(fileName) is empty and cannot be attached.", locale: locale)
        case .attachmentCapReached(let maxCount):
            return GoatL10n.sourceText("You can attach up to \(maxCount) photos per message.", locale: locale)
        case .fileTooLarge(let fileName, _, let maxBytes):
            return GoatL10n.sourceText("\(fileName) exceeds the \(PhotoAttachmentByteFormatter.format(maxBytes)) per-photo limit.", locale: locale)
        case .totalSizeLimitExceeded(_, let maxTotalBytes):
            return GoatL10n.sourceText("Total attachments exceed the \(PhotoAttachmentByteFormatter.format(maxTotalBytes)) limit.", locale: locale)
        case .duplicateAttachment:
            return GoatL10n.sourceText("That photo is already attached.", locale: locale)
        case .unsupportedImageData(let fileName):
            return GoatL10n.sourceText("\(fileName) could not be decoded as a supported image.", locale: locale)
        case .unsupportedMimeType(let fileName, _):
            return GoatL10n.sourceText("\(fileName) is not a supported image format.", locale: locale)
        }
    }
}

/// Compact deterministic byte formatter for attachment badges (`12pt` tabular digits).
public enum PhotoAttachmentByteFormatter {
    public static func format(_ byteCount: Int) -> String {
        let clamped = max(0, byteCount)
        if clamped < 1024 {
            return "\(clamped) B"
        }
        let kb = Double(clamped) / 1024.0
        if kb < 1024.0 {
            return String(format: "%.0f KB", kb.rounded())
        }
        let mb = kb / 1024.0
        return String(format: "%.1f MB", mb)
    }
}

/// Processed, bounded image draft staged before handoff to the thread composer.
public struct PhotoAttachmentDraft: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let fileName: String
    public let mimeType: String
    public let byteCount: Int
    public let pixelWidth: Int
    public let pixelHeight: Int
    public let contentDigest: String
    public let thumbnailData: Data?
    public let compressedData: Data
    public let localURI: String

    public init(
        id: String,
        fileName: String,
        mimeType: String,
        byteCount: Int,
        pixelWidth: Int,
        pixelHeight: Int,
        contentDigest: String,
        thumbnailData: Data?,
        compressedData: Data,
        localURI: String
    ) {
        self.id = id
        self.fileName = fileName
        self.mimeType = mimeType
        self.byteCount = byteCount
        self.pixelWidth = pixelWidth
        self.pixelHeight = pixelHeight
        self.contentDigest = contentDigest
        self.thumbnailData = thumbnailData
        self.compressedData = compressedData
        self.localURI = localURI
    }

    public var sizeLabel: String {
        PhotoAttachmentByteFormatter.format(byteCount)
    }

    /// Maps cleanly to `ComposerAttachmentItem` without modifying shared composer protocol files.
    public func asComposerAttachmentItem() -> ComposerAttachmentItem {
        ComposerAttachmentItem(
            id: id,
            fileName: fileName,
            mimeType: mimeType,
            sizeLabel: sizeLabel,
            localURI: localURI
        )
    }
}

/// Pure, bounded state machine governing photo attachment drafts, cap, size budget, and deduplication.
public struct PhotoAttachmentStripState: Sendable, Equatable {
    public static let supportedMimeTypes: Set<String> = [
        "image/jpeg",
        "image/png",
        "image/heic",
        "image/heif",
        "image/webp",
        "image/gif",
    ]

    public let limits: PhotoAttachmentLimits
    public internal(set) var items: [PhotoAttachmentDraft]
    public internal(set) var lastError: PhotoAttachmentValidationError?

    /// Validates all `initialItems` through `append(_:)` so cap, size, MIME, and duplicate bounds hold by construction.
    public init(
        limits: PhotoAttachmentLimits = .default,
        items: [PhotoAttachmentDraft] = []
    ) {
        self.limits = limits
        self.items = []
        self.lastError = nil
        var firstFailure: PhotoAttachmentValidationError?
        for draft in items {
            if case .failure(let error) = self.append(draft), firstFailure == nil {
                firstFailure = error
            }
        }
        self.lastError = firstFailure
    }

    public var totalBytes: Int {
        items.reduce(0) { $0 + max(0, $1.byteCount) }
    }

    public var remainingCapacity: Int {
        max(0, limits.maxAttachments - items.count)
    }

    public var isAtCapacity: Bool {
        remainingCapacity == 0
    }

    public var isEmpty: Bool {
        items.isEmpty
    }

    @discardableResult
    public mutating func append(
        _ draft: PhotoAttachmentDraft
    ) -> Result<PhotoAttachmentDraft, PhotoAttachmentValidationError> {
        guard draft.byteCount > 0 else {
            let error = PhotoAttachmentValidationError.emptyPayload(fileName: draft.fileName)
            lastError = error
            return .failure(error)
        }

        let normalizedMime = draft.mimeType.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard Self.supportedMimeTypes.contains(normalizedMime) else {
            let error = PhotoAttachmentValidationError.unsupportedMimeType(
                fileName: draft.fileName,
                mimeType: draft.mimeType
            )
            lastError = error
            return .failure(error)
        }

        if items.contains(where: { $0.id == draft.id || (!draft.contentDigest.isEmpty && $0.contentDigest == draft.contentDigest) }) {
            let error = PhotoAttachmentValidationError.duplicateAttachment(id: draft.id)
            lastError = error
            return .failure(error)
        }

        guard items.count < limits.maxAttachments else {
            let error = PhotoAttachmentValidationError.attachmentCapReached(maxCount: limits.maxAttachments)
            lastError = error
            return .failure(error)
        }

        guard draft.byteCount <= limits.maxBytesPerAttachment else {
            let error = PhotoAttachmentValidationError.fileTooLarge(
                fileName: draft.fileName,
                byteCount: draft.byteCount,
                maxBytes: limits.maxBytesPerAttachment
            )
            lastError = error
            return .failure(error)
        }

        let projectedTotal = totalBytes + draft.byteCount
        guard projectedTotal <= limits.maxTotalBytes else {
            let error = PhotoAttachmentValidationError.totalSizeLimitExceeded(
                totalBytes: projectedTotal,
                maxTotalBytes: limits.maxTotalBytes
            )
            lastError = error
            return .failure(error)
        }

        items.append(draft)
        lastError = nil
        return .success(draft)
    }

    @discardableResult
    public mutating func remove(id: String) -> PhotoAttachmentDraft? {
        guard let index = items.firstIndex(where: { $0.id == id }) else {
            return nil
        }
        let removed = items.remove(at: index)
        lastError = nil
        return removed
    }

    public mutating func removeAll() {
        items.removeAll()
        lastError = nil
    }

    public mutating func clearError() {
        lastError = nil
    }
}

/// Off-main-actor image decoder, orientation-safe downscaler, and JPEG compressor backed by `ImageIO`.
public actor PhotoAttachmentProcessor {
    public init() {}

    /// Default app-owned cache staging folder matching `ThreadDetailViewModel`'s `t3-composer-attachments` convention.
    public static func defaultStagingDirectory() -> URL {
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return base.appendingPathComponent("t3-composer-attachments", isDirectory: true)
    }

    /// Resizes, EXIF-normalizes, and JPEG-compresses raw photo bytes off the main actor,
    /// returning a bounded `PhotoAttachmentDraft` with a lightweight strip thumbnail.
    ///
    /// Pass `stagingDirectory: nil` to process purely in memory (then call `persistToStaging(_:directory:)`
    /// only after `PhotoAttachmentStripState.append(_:)` admits the draft so rejected photos leave zero files).
    public func processImageData(
        _ rawData: Data,
        fileName: String,
        limits: PhotoAttachmentLimits = .default,
        stagingDirectory: URL? = nil
    ) throws -> PhotoAttachmentDraft {
        let safeFileName = normalizedJPEGFileName(from: fileName)
        guard !rawData.isEmpty else {
            throw PhotoAttachmentValidationError.emptyPayload(fileName: fileName)
        }

        guard let source = CGImageSourceCreateWithData(rawData as CFData, nil),
              CGImageSourceGetCount(source) > 0 else {
            throw PhotoAttachmentValidationError.unsupportedImageData(fileName: fileName)
        }

        let mainOptions: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: limits.maxPixelDimension,
        ]

        guard let resizedImage = CGImageSourceCreateThumbnailAtIndex(source, 0, mainOptions as CFDictionary),
              resizedImage.width > 0,
              resizedImage.height > 0 else {
            throw PhotoAttachmentValidationError.unsupportedImageData(fileName: fileName)
        }

        return try buildDraft(
            resizedImage: resizedImage,
            thumbnailSource: source,
            safeFileName: safeFileName,
            originalFileName: fileName,
            limits: limits,
            stagingDirectory: stagingDirectory
        )
    }

    /// Resizes and compresses a captured `CGImage` off the main actor (used by the native camera sheet
    /// so zero JPEG encoding ever occurs on the UI thread).
    public func processCGImage(
        _ cgImage: CGImage,
        orientation: CGImagePropertyOrientation = .up,
        fileName: String = "camera-capture.jpg",
        limits: PhotoAttachmentLimits = .default,
        stagingDirectory: URL? = nil
    ) throws -> PhotoAttachmentDraft {
        let safeFileName = normalizedJPEGFileName(from: fileName)
        let intermediate = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(
            intermediate,
            UTType.jpeg.identifier as CFString,
            1,
            nil
        ) else {
            throw PhotoAttachmentValidationError.unsupportedImageData(fileName: fileName)
        }
        let properties: [CFString: Any] = [
            kCGImagePropertyOrientation: orientation.rawValue,
            kCGImageDestinationLossyCompressionQuality: limits.jpegCompressionQuality,
        ]
        CGImageDestinationAddImage(destination, cgImage, properties as CFDictionary)
        guard CGImageDestinationFinalize(destination) else {
            throw PhotoAttachmentValidationError.unsupportedImageData(fileName: fileName)
        }
        return try processImageData(
            intermediate as Data,
            fileName: safeFileName,
            limits: limits,
            stagingDirectory: stagingDirectory
        )
    }

    /// Writes an admitted draft's compressed bytes to a unique per-write `file://` URL inside `directory`
    /// so concurrent or repeated drafts for the same image never collide or delete each other's files.
    public func persistToStaging(
        _ draft: PhotoAttachmentDraft,
        directory: URL
    ) throws -> PhotoAttachmentDraft {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let uniqueSuffix = UUID().uuidString.lowercased()
        let destination = directory.appendingPathComponent("\(draft.id)-\(uniqueSuffix)-\(draft.fileName)")
        try draft.compressedData.write(to: destination, options: .atomic)
        return PhotoAttachmentDraft(
            id: draft.id,
            fileName: draft.fileName,
            mimeType: draft.mimeType,
            byteCount: draft.byteCount,
            pixelWidth: draft.pixelWidth,
            pixelHeight: draft.pixelHeight,
            contentDigest: draft.contentDigest,
            thumbnailData: draft.thumbnailData,
            compressedData: draft.compressedData,
            localURI: destination.absoluteString
        )
    }

    /// Removes a staged file created inside `directory` when a draft is dismissed or removed.
    public func removeStagedFile(atURI localURI: String) {
        guard let url = URL(string: localURI), url.isFileURL else { return }
        try? FileManager.default.removeItem(at: url)
    }

    private func buildDraft(
        resizedImage: CGImage,
        thumbnailSource: CGImageSource,
        safeFileName: String,
        originalFileName: String,
        limits: PhotoAttachmentLimits,
        stagingDirectory: URL?
    ) throws -> PhotoAttachmentDraft {
        let qualitySteps: [Double] = [
            limits.jpegCompressionQuality,
            min(limits.jpegCompressionQuality, 0.68),
            0.52,
            0.38,
        ]

        var compressedData: Data?
        for quality in qualitySteps {
            guard let candidate = encodeJPEG(resizedImage, quality: quality) else {
                continue
            }
            compressedData = candidate
            if candidate.count <= limits.maxBytesPerAttachment {
                break
            }
        }

        guard let finalData = compressedData, !finalData.isEmpty else {
            throw PhotoAttachmentValidationError.unsupportedImageData(fileName: originalFileName)
        }

        guard finalData.count <= limits.maxBytesPerAttachment else {
            throw PhotoAttachmentValidationError.fileTooLarge(
                fileName: safeFileName,
                byteCount: finalData.count,
                maxBytes: limits.maxBytesPerAttachment
            )
        }

        let thumbnailOptions: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: limits.thumbnailMaxPixelDimension,
        ]
        let thumbData: Data?
        if let thumbImage = CGImageSourceCreateThumbnailAtIndex(thumbnailSource, 0, thumbnailOptions as CFDictionary) {
            thumbData = encodeJPEG(thumbImage, quality: 0.72)
        } else {
            thumbData = nil
        }

        let digest = SHA256.hash(data: finalData)
            .map { String(format: "%02x", $0) }
            .joined()
        let attachmentID = "photo-\(digest.prefix(16))"

        let uniqueSuffix = UUID().uuidString.lowercased()
        let localURI: String
        if let stagingDirectory {
            try FileManager.default.createDirectory(at: stagingDirectory, withIntermediateDirectories: true)
            let destination = stagingDirectory.appendingPathComponent("\(attachmentID)-\(uniqueSuffix)-\(safeFileName)")
            try finalData.write(to: destination, options: .atomic)
            localURI = destination.absoluteString
        } else {
            localURI = Self.defaultStagingDirectory()
                .appendingPathComponent("\(attachmentID)-\(uniqueSuffix)-\(safeFileName)")
                .absoluteString
        }

        return PhotoAttachmentDraft(
            id: attachmentID,
            fileName: safeFileName,
            mimeType: "image/jpeg",
            byteCount: finalData.count,
            pixelWidth: resizedImage.width,
            pixelHeight: resizedImage.height,
            contentDigest: digest,
            thumbnailData: thumbData,
            compressedData: finalData,
            localURI: localURI
        )
    }

    private func encodeJPEG(_ image: CGImage, quality: Double) -> Data? {
        let output = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(
            output,
            UTType.jpeg.identifier as CFString,
            1,
            nil
        ) else {
            return nil
        }
        let properties: [CFString: Any] = [
            kCGImageDestinationLossyCompressionQuality: quality,
        ]
        CGImageDestinationAddImage(destination, image, properties as CFDictionary)
        guard CGImageDestinationFinalize(destination) else {
            return nil
        }
        return output as Data
    }

    private func normalizedJPEGFileName(from rawName: String) -> String {
        let sanitized = DiagnosticsRedactor.sanitizeFilename(rawName)
        let baseName = (sanitized as NSString).deletingPathExtension
        let stem = baseName.isEmpty ? "photo" : baseName
        return "\(stem).jpg"
    }
}
