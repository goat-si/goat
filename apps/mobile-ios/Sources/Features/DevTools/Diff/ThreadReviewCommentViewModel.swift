import Foundation
import Observation
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// State and attachment validation for `ThreadReviewCommentSheet`
/// (RN `ReviewCommentComposerSheet.tsx:98-221`).
@MainActor
@Observable
public final class ThreadReviewCommentViewModel {
    public static let maxAttachments = 100
    public static let maxImageBytes = 10 * 1024 * 1024

    public let thread: GoatThreadRef
    private let client: any GoatCoreClientProtocol

    public var commentText: String = ""
    public private(set) var attachments: [ThreadReviewCommentImageAttachment] = []
    public var previewedAttachmentID: String?
    public private(set) var isSubmitting: Bool = false
    /// Images over the limit are being made smaller. The comment waits for them.
    public private(set) var isPreparingImages: Bool = false
    public var errorMessage: String?
    @ObservationIgnored private var imagePreparation: Task<Void, Never>?

    public var previewedAttachment: ThreadReviewCommentImageAttachment? {
        guard let previewedAttachmentID else { return nil }
        return attachments.first { $0.id == previewedAttachmentID }
    }

    public init(thread: GoatThreadRef, client: any GoatCoreClientProtocol) {
        self.thread = thread
        self.client = client
    }

    public func canSubmit(target: ReviewCommentTarget?) -> Bool {
        target != nil
            && !commentText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !isSubmitting
            && !isPreparingImages
    }

    public var remainingAttachmentSlots: Int {
        max(0, Self.maxAttachments - attachments.count)
    }

    public func addImages(_ newImages: [ThreadReviewCommentImageAttachment]) {
        guard !newImages.isEmpty else { return }
        errorMessage = nil
        let images = newImages.filter { !$0.data.isEmpty }
        guard isPreparingImages || images.contains(where: { $0.byteCount > Self.maxImageBytes }) else {
            attach(images)
            return
        }
        // Later images wait for earlier ones, so they stay in the order they were picked.
        let earlier = imagePreparation
        isPreparingImages = true
        let work = Task { [weak self] in
            await earlier?.value
            for image in images {
                let result = await Self.fitted(image)
                guard let self else { return }
                switch result {
                case .success(let fitted): self.attach([fitted])
                case .failure(let error): self.errorMessage = error.localizedDescription
                }
            }
        }
        imagePreparation = work
        Task { [weak self] in
            await work.value
            guard let self, self.imagePreparation == work else { return }
            self.imagePreparation = nil
            self.isPreparingImages = false
        }
    }

    /// Resizes off the main thread, by the same rules as the composer.
    private nonisolated static func fitted(
        _ image: ThreadReviewCommentImageAttachment
    ) async -> Result<ThreadReviewCommentImageAttachment, any Error> {
        await Task.detached(priority: .userInitiated) {
            Result {
                let sent = try ComposerImageFit.sendable(image.data, name: image.filename, mimeType: image.mimeType)
                return ThreadReviewCommentImageAttachment(id: image.id, filename: sent.name, mimeType: sent.mimeType, data: sent.data)
            }
        }.value
    }

    private func attach(_ images: [ThreadReviewCommentImageAttachment]) {
        for image in images {
            if attachments.count >= Self.maxAttachments {
                errorMessage = "You can attach up to \(Self.maxAttachments) files per message or question response."
                break
            }
            attachments.append(image)
        }
    }

    public func pasteImages(_ imageDatas: [Data]) {
        guard !imageDatas.isEmpty else {
            errorMessage = "Could not paste image"
            return
        }
        var built: [ThreadReviewCommentImageAttachment] = []
        var skippedUnsupported = false
        for (index, data) in imageDatas.enumerated() {
            guard !data.isEmpty else { continue }
            guard let normalized = Self.normalizeImageData(data) else {
                skippedUnsupported = true
                continue
            }
            built.append(
                ThreadReviewCommentImageAttachment(
                    filename: "pasted-image-\(attachments.count + index + 1).\(normalized.fileExtension)",
                    mimeType: normalized.mimeType,
                    data: normalized.data
                )
            )
        }
        guard !built.isEmpty else {
            errorMessage = skippedUnsupported ? "Unsupported image format." : "Could not paste image"
            return
        }
        addImages(built)
    }

    public func openAttachmentPreview(id: String) {
        guard attachments.contains(where: { $0.id == id }) else { return }
        previewedAttachmentID = id
    }

    public func dismissAttachmentPreview() {
        previewedAttachmentID = nil
    }

    public func removeAttachment(id: String) {
        attachments.removeAll { $0.id == id }
        if previewedAttachmentID == id {
            previewedAttachmentID = nil
        }
    }

    @discardableResult
    public func submit(target: ReviewCommentTarget) async -> Bool {
        let trimmed = commentText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !isSubmitting, !isPreparingImages else { return false }
        isSubmitting = true
        errorMessage = nil
        let formatted = ReviewCommentFormatter.formatCommentContext(target: target, comment: trimmed)
        do {
            try await client.appendReviewCommentDraft(
                thread: thread,
                formattedComment: formatted,
                attachments: attachments
            )
            attachments = []
            previewedAttachmentID = nil
            isSubmitting = false
            return true
        } catch is CancellationError {
            isSubmitting = false
            return false
        } catch {
            isSubmitting = false
            errorMessage = error.localizedDescription
            return false
        }
    }

    /// Detects native web-safe raster formats directly from magic bytes (`nil` for HEIC/HEIF/TIFF/unknown).
    public static func detectImageFormat(_ data: Data) -> (mimeType: String, fileExtension: String)? {
        let bytes = [UInt8](data.prefix(12))
        if bytes.count >= 4, bytes[0] == 0x89, bytes[1] == 0x50, bytes[2] == 0x4E, bytes[3] == 0x47 {
            return ("image/png", "png")
        }
        if bytes.count >= 3, bytes[0] == 0xFF, bytes[1] == 0xD8, bytes[2] == 0xFF {
            return ("image/jpeg", "jpg")
        }
        if bytes.count >= 4, bytes[0] == 0x47, bytes[1] == 0x49, bytes[2] == 0x46, bytes[3] == 0x38 {
            return ("image/gif", "gif")
        }
        if bytes.count >= 12,
           bytes[0] == 0x52, bytes[1] == 0x49, bytes[2] == 0x46, bytes[3] == 0x46,
           bytes[8] == 0x57, bytes[9] == 0x45, bytes[10] == 0x42, bytes[11] == 0x50 {
            return ("image/webp", "webp")
        }
        return nil
    }

    /// Preserves native PNG/JPEG/GIF/WebP bytes verbatim; transcodes HEIC/HEIF/other image formats to JPEG
    /// so raw HEIC bytes are never mislabeled as `image/png`.
    public static func normalizeImageData(_ data: Data) -> (data: Data, mimeType: String, fileExtension: String)? {
        guard !data.isEmpty else { return nil }
        if let detected = detectImageFormat(data) {
            return (data, detected.mimeType, detected.fileExtension)
        }
        #if canImport(UIKit)
        if let image = UIImage(data: data), let jpeg = image.jpegData(compressionQuality: 0.85) {
            return (jpeg, "image/jpeg", "jpg")
        }
        #elseif canImport(AppKit)
        if let bitmap = NSBitmapImageRep(data: data),
           let jpeg = bitmap.representation(using: .jpeg, properties: [.compressionFactor: 0.85]) {
            return (jpeg, "image/jpeg", "jpg")
        }
        #endif
        return nil
    }
}
