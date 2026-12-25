import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Pure classification and thumbnail-decoding helpers for staged composer attachments.
public enum ComposerAttachmentPresentation {
    private static let imageExtensions: Set<String> = [
        "png", "jpg", "jpeg", "heic", "heif", "webp", "gif",
    ]
    private static let maxLocalPreviewBytes: Int64 = 50 * 1024 * 1024

    /// Matches RN `ComposerAttachmentStrip.tsx` (`image/*` MIME or image filename/URI extension).
    public static func isImageAttachment(_ item: ComposerAttachmentItem) -> Bool {
        let baseMime = normalizedBaseMimeType(item.mimeType)
        if baseMime.hasPrefix("image/") {
            return true
        }
        if let ext = lowercaseFileExtension(from: item.fileName), imageExtensions.contains(ext) {
            return true
        }
        if let ext = lowercaseFileExtension(from: item.localURI), imageExtensions.contains(ext) {
            return true
        }
        return false
    }

    /// Infers a host-supported wire image MIME type (`image/png|jpeg|webp|gif`) when an attachment's
    /// MIME is generic (`application/octet-stream` or empty) or has parameters.
    static func inferredSupportedImageWireMimeType(
        mimeType: String,
        fileName: String,
        localURI: String = ""
    ) -> String? {
        let baseMime = normalizedBaseMimeType(mimeType)
        switch baseMime {
        case "image/png", "image/jpeg", "image/webp", "image/gif":
            return baseMime
        case "image/jpg":
            return "image/jpeg"
        case "", "application/octet-stream":
            break
        default:
            return nil
        }
        let ext = lowercaseFileExtension(from: fileName) ?? lowercaseFileExtension(from: localURI)
        switch ext {
        case "png": return "image/png"
        case "jpg", "jpeg": return "image/jpeg"
        case "webp": return "image/webp"
        case "gif": return "image/gif"
        default: return nil
        }
    }

    /// Downsampled `CGImage` thumbnail via ImageIO (EXIF-oriented, bounded memory, iOS + macOS).
    public static func decodeThumbnailCGImage(from localURI: String, maxPixelSize: Int = 216) -> CGImage? {
        let url = resolveLocalFileURL(from: localURI)
        guard url.isFileURL,
              FileManager.default.fileExists(atPath: url.path) else {
            return nil
        }
        if let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]) {
            if values.isRegularFile == false { return nil }
            if let size = values.fileSize, Int64(size) > maxLocalPreviewBytes { return nil }
        }
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else {
            return nil
        }
        let clampedPixels = max(32, min(1024, maxPixelSize))
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: clampedPixels,
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
    }

    static func resolveLocalFileURL(from rawURI: String) -> URL {
        let trimmed = rawURI.trimmingCharacters(in: .whitespacesAndNewlines)
        if let parsed = URL(string: trimmed), parsed.isFileURL {
            return parsed
        }
        return URL(fileURLWithPath: trimmed)
    }

    static func normalizedBaseMimeType(_ raw: String) -> String {
        raw.split(separator: ";", maxSplits: 1, omittingEmptySubsequences: false)
            .first?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased() ?? ""
    }

    private static func lowercaseFileExtension(from raw: String) -> String? {
        let stripped = raw
            .split(whereSeparator: { $0 == "?" || $0 == "#" })
            .first
            .map(String.init) ?? raw
        let trimmed = stripped.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let ext = URL(fileURLWithPath: trimmed).pathExtension.lowercased()
        return ext.isEmpty ? nil : ext
    }
}

/// Composer attachment strip matching RN `ComposerAttachmentStrip`:
/// - Image attachments (`image/*` or `.png/.jpg/.jpeg/.heic/.heif/.webp/.gif`) render as crisp
///   `72pt × 72pt` rounded-square (`16pt`) thumbnail previews with a top-trailing `×` remove badge.
/// - Non-image documents keep the compact recessed file pill.
struct ComposerAttachmentStripView: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    let attachments: [ComposerAttachmentItem]
    var imports: [ComposerAttachmentImports.Item] = []
    let onRemove: (String) -> Void
    var onCancelImport: (UUID) -> Void = { _ in }

    static let thumbnailSize: CGFloat = 72
    static let thumbnailCornerRadius: CGFloat = 16
    static let removeBadgeSize: CGFloat = 22

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 10) {
                ForEach(attachments) { item in
                    if ComposerAttachmentPresentation.isImageAttachment(item) {
                        ComposerImageThumbnailTile(item: item) {
                            onRemove(item.id)
                        }
                    } else {
                        filePill(item)
                    }
                }
                ForEach(imports) { item in
                    ComposerImportingTile(isVideo: item.isVideo) { onCancelImport(item.id) }
                }
            }
            .padding(.horizontal, ComposerCapsuleStyle.expandedEditorHorizontalPadding)
            .padding(.top, 10)
            .padding(.bottom, 2)
        }
    }

    private func filePill(_ item: ComposerAttachmentItem) -> some View {
        HStack(spacing: 6) {
            Image(systemName: "doc")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(item.fileName)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .truncationMode(.middle)
                .frame(maxWidth: 160, alignment: .leading)
            Button {
                onRemove(item.id)
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.sourceText("Remove \(item.fileName)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        }
        .padding(.leading, 10)
        .padding(.trailing, 2)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(palette.recessedTray.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color.opacity(0.6), lineWidth: GoatTokens.Layout.hairlineWidth)
        )
    }
}

private struct ComposerImageThumbnailTile: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    let item: ComposerAttachmentItem
    let onRemove: () -> Void
    @State private var thumbnail: CGImage?
    @State private var loadedURI: String?

    private var tileShape: RoundedRectangle {
        RoundedRectangle(cornerRadius: ComposerAttachmentStripView.thumbnailCornerRadius, style: .continuous)
    }

    var body: some View {
        ZStack(alignment: .topTrailing) {
            thumbnailBody
                .frame(
                    width: ComposerAttachmentStripView.thumbnailSize,
                    height: ComposerAttachmentStripView.thumbnailSize
                )
                .background(palette.recessedTray.color)
                .clipShape(tileShape)
                .overlay(
                    tileShape.strokeBorder(
                        palette.border.color.opacity(0.6),
                        lineWidth: GoatTokens.Layout.hairlineWidth
                    )
                )
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(item.fileName)
                .accessibilityAddTraits(.isImage)

            Button(action: onRemove) {
                ZStack(alignment: .topTrailing) {
                    Color.clear
                        .frame(
                            width: GoatTokens.Layout.minTouchTarget,
                            height: GoatTokens.Layout.minTouchTarget
                        )
                    Image(systemName: "xmark")
                        .font(.system(size: 9, weight: .bold))
                        .foregroundStyle(Color.white)
                        .frame(
                            width: ComposerAttachmentStripView.removeBadgeSize,
                            height: ComposerAttachmentStripView.removeBadgeSize
                        )
                        .background(Color.black.opacity(0.62), in: Circle())
                        .padding(4)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.sourceText("Remove \(item.fileName)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        }
        .task(id: item.localURI) {
            let uri = item.localURI
            guard loadedURI != uri else { return }
            let decodeTask = Task.detached(priority: .userInitiated) {
                ComposerAttachmentPresentation.decodeThumbnailCGImage(from: uri)
            }
            let decoded = await withTaskCancellationHandler {
                await decodeTask.value
            } onCancel: {
                decodeTask.cancel()
            }
            guard !Task.isCancelled else { return }
            thumbnail = decoded
            loadedURI = uri
        }
    }

    @ViewBuilder
    private var thumbnailBody: some View {
        if let cgImage = thumbnail {
            Image(decorative: cgImage, scale: 1.0)
                .resizable()
                .scaledToFill()
        } else {
            VStack(spacing: 4) {
                Image(systemName: "photo")
                    .font(.system(size: 20, weight: .regular))
                    .foregroundStyle(palette.iconMuted.color)
                Text(item.fileName)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .padding(.horizontal, 6)
            }
        }
    }
}
