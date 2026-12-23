import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// Makes an image over the host's 10 MB limit small enough to send, as Web and RN do (composerImageFit.ts).
enum ComposerImageFit {
    struct Image: Sendable {
        let data: Data
        let name: String
        let mimeType: String
    }

    struct TooLarge: LocalizedError {
        let name: String
        var errorDescription: String? {
            ThreadDetailViewModel.imageSizeLimitErrorMessage(fileName: name, isKorean: GoatL10n.isKoreanLocale(GoatL10n.activeLocale))
        }
    }

    /// RN `IMAGE_ATTACHMENT_MAX_EDGE`: some providers refuse a longer side.
    private static let maxEdge = 2000.0
    private static let quality = 0.85
    private static let maxShrinks = 3

    /// The bytes to attach: the original within the limit, else a smaller copy. Throws when the image cannot be resized.
    static func sendable(_ data: Data, name: String, mimeType: String) throws -> Image {
        guard ThreadDetailViewModel.isImageAttachment(fileName: name, mimeType: mimeType),
              Int64(data.count) > ThreadDetailViewModel.maxImageAttachmentBytes else {
            return Image(data: data, name: name, mimeType: mimeType)
        }
        guard let image = resized(CGImageSourceCreateWithData(data as CFData, nil), name: name) else { throw TooLarge(name: name) }
        return image
    }

    /// The smaller copy of an image file over the limit, or nil when the file can go as it is.
    static func resizedIfTooLarge(_ url: URL, name: String, mimeType: String) throws -> Image? {
        guard ThreadDetailViewModel.isImageAttachment(fileName: name, mimeType: mimeType),
              let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize,
              Int64(size) > ThreadDetailViewModel.maxImageAttachmentBytes else { return nil }
        guard let image = resized(CGImageSourceCreateWithURL(url as CFURL, nil), name: name) else { throw TooLarge(name: name) }
        return image
    }

    /// Whether the file is an image this can resize, read from its header.
    static func canResize(_ url: URL) -> Bool {
        CGImageSourceCreateWithURL(url as CFURL, nil).map { longestEdge($0) != nil } ?? false
    }

    private static func longestEdge(_ source: CGImageSource) -> Double? {
        // An animation would lose every frame but the first.
        let type = CGImageSourceGetType(source).flatMap { UTType($0 as String) }
        let canAnimate = type == .gif || type == .webP || type == .png
        guard !(canAnimate && CGImageSourceGetCount(source) > 1),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.doubleValue,
              let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.doubleValue,
              width > 0, height > 0 else { return nil }
        return max(width, height)
    }

    private static func resized(_ source: CGImageSource?, name: String) -> Image? {
        guard let source, let longest = longestEdge(source) else { return nil }
        let limit = Double(ThreadDetailViewModel.maxImageAttachmentBytes)
        var edge = min(longest, maxEdge)
        for _ in 0...maxShrinks {
            guard let (data, type) = autoreleasepool(invoking: { render(source, edge: edge) }) else { return nil }
            if Double(data.count) <= limit {
                let base = (name as NSString).deletingPathExtension
                return Image(
                    data: data, name: "\(base.isEmpty ? "photo" : base).\(type == .png ? "png" : "jpg")",
                    mimeType: type == .png ? "image/png" : "image/jpeg"
                )
            }
            // The encoded size follows the pixel count, so each side shrinks by the square root, with some room.
            edge = max(1, (edge * (limit / Double(data.count)).squareRoot() * 0.9).rounded(.down))
        }
        return nil
    }

    /// An upright copy: JPEG, or PNG when the image has transparency, which JPEG would paint over.
    private static func render(_ source: CGImageSource, edge: Double) -> (Data, UTType)? {
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: edge,
        ] as CFDictionary) else { return nil }
        let isOpaque = switch image.alphaInfo {
        case .none, .noneSkipFirst, .noneSkipLast: true
        default: false
        }
        let type: UTType = isOpaque ? .jpeg : .png
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: quality] as CFDictionary)
        guard CGImageDestinationFinalize(destination), data.length > 0 else { return nil }
        return (data as Data, type)
    }
}
