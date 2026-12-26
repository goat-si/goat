import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// RN ComposerAttachmentStrip: 72pt tiles with a remove badge in each tile's corner. A tap on a photo, video or PDF opens
/// the full-screen viewer; only the badge's `28pt` corner square removes the file.
/// Extracted from `GoatBotComposerViews.swift` so every Chat source stays under the 600-line design-gate cap.
struct GoatBotAttachmentStrip: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let attachments: [ComposerAttachmentItem]
    var imports: [ComposerAttachmentImports.Item] = []
    let staticLayout: Bool
    let onRemove: (String) -> Void
    var onCancelImport: (UUID) -> Void = { _ in }
    var onPreview: (String) -> Void = { _ in }
    var readFile: @Sendable (URL) -> Data? = GoatBotLocalImage.read

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        Group {
            if staticLayout {
                tiles
            } else {
                ScrollView(.horizontal, showsIndicators: false) { tiles }
                    .frame(height: GoatBotFullMetrics.attachmentTile)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private var tiles: some View {
        HStack(spacing: 10) {
            ForEach(attachments) { item in
                ZStack(alignment: .topTrailing) {
                    if ComposerAttachmentPreview.isPreviewable(item) {
                        Button { onPreview(item.id) } label: {
                            tile(item).contentShape(RoundedRectangle(cornerRadius: GoatBotFullMetrics.attachmentRadius, style: .continuous))
                        }
                        .buttonStyle(GoatPlainChromeButtonStyle())
                    } else {
                        tile(item)
                    }
                    ComposerThumbnailRemoveBadge(
                        accessibilityLabel: GoatBotChatCopy.removeAttachment(item.fileName, locale: copyLocale),
                        action: { onRemove(item.id) }
                    )
                }
            }
            ForEach(imports) { item in
                ComposerImportingTile(isVideo: item.isVideo) { onCancelImport(item.id) }
            }
        }
    }

    @ViewBuilder
    private func tile(_ item: ComposerAttachmentItem) -> some View {
        if item.mimeType.hasPrefix("image/") {
            GoatBotAttachmentPicture(uri: item.localURI, readFile: readFile) { fileTile(item) }
                .accessibilityLabel(BotL10n.openItem(item.fileName, copyLocale))
        } else {
            fileTile(item)
        }
    }

    @ViewBuilder
    private func fileTile(_ item: ComposerAttachmentItem) -> some View {
        let shape = RoundedRectangle(cornerRadius: GoatBotFullMetrics.attachmentRadius, style: .continuous)
        if DraftAttachmentMediaMIME.isVideo(mimeType: item.mimeType, fileName: item.fileName, localURI: item.localURI) {
            VStack(spacing: 4) {
                Image(systemName: "play.rectangle.fill")
                    .font(.system(size: 22))
                    .foregroundStyle(palette.iconMuted.color)
                Text(item.fileName)
                    .font(.caption)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .padding(.horizontal, 4)
            }
            .frame(width: GoatBotFullMetrics.attachmentTile, height: GoatBotFullMetrics.attachmentTile)
            .background(palette.groupedCard.color, in: shape)
            .accessibilityLabel(BotL10n.openItem(item.fileName, copyLocale))
        } else {
            VStack(spacing: 4) {
                Image(systemName: "doc")
                    .font(.system(size: 22))
                    .foregroundStyle(palette.iconMuted.color)
                Text(item.fileName)
                    .font(.caption)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .padding(.horizontal, 4)
            }
            .frame(width: GoatBotFullMetrics.attachmentTile, height: GoatBotFullMetrics.attachmentTile)
            .background(palette.groupedCard.color, in: shape)
            .accessibilityLabel(BotL10n.openItem(item.fileName, copyLocale))
        }
    }
}

/// A picked photo in its tile. The file is read and decoded once, off the main thread, at the size of the tile.
private struct GoatBotAttachmentPicture<Unreadable: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.displayScale) private var displayScale
    let uri: String
    let readFile: @Sendable (URL) -> Data?
    @ViewBuilder let unreadable: () -> Unreadable
    @State private var picture: GoatCachedImage?
    @State private var unreadableURI: String?

    private var side: Int { Int((GoatBotFullMetrics.attachmentTile * displayScale).rounded(.up)) }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: GoatBotFullMetrics.attachmentRadius, style: .continuous)
        Group {
            if let picture = picture ?? GoatBotLocalImage.cached(uri, side: side) {
                picture.swiftUIImage
                    .resizable()
                    .scaledToFill()
                    .frame(width: GoatBotFullMetrics.attachmentTile, height: GoatBotFullMetrics.attachmentTile)
                    .clipShape(shape)
            } else if unreadableURI == uri {
                unreadable()
            } else {
                Image(systemName: "photo")
                    .font(.system(size: 22))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: GoatBotFullMetrics.attachmentTile, height: GoatBotFullMetrics.attachmentTile)
                    .background(palette.groupedCard.color, in: shape)
            }
        }
        .task(id: GoatBotLocalImage.key(uri, side: side)) {
            let loaded = await GoatBotLocalImage.load(uri, side: side, read: readFile)
            guard !Task.isCancelled else { return }
            picture = loaded
            unreadableURI = loaded == nil ? uri : nil
        }
    }
}

enum GoatBotLocalImage {
    static let read: @Sendable (URL) -> Data? = { try? Data(contentsOf: $0) }

    static func key(_ uri: String, side: Int) -> String { "bot-attachment|\(side)|\(uri)" }

    static func cached(_ uri: String, side: Int) -> GoatCachedImage? {
        GoatImageCache.shared.cachedImage(forKey: key(uri, side: side))
    }

    /// The picture of a local file, large enough to fill a square of `side` pixels.
    static func load(_ uri: String, side: Int, read: @Sendable (URL) -> Data? = read) async -> GoatCachedImage? {
        if let known = cached(uri, side: side) { return known }
        guard let url = URL(string: uri), let data = read(url) else { return nil }
        return await GoatImageCache.shared.decode(
            data: data, key: key(uri, side: side), maxPixelDimension: GoatPictureSize.filling(side: side).longerSide(of: data)
        )
    }
}

/// How large a picture has to be decoded for the place it is shown in, in pixels.
enum GoatPictureSize: Hashable {
    /// For places where people zoom.
    case full
    /// Fills a square and is cut off outside it.
    case filling(side: Int)
    /// As wide as its column and as high as it needs to be.
    case fitting(width: Int)

    func longerSide(of data: Data) -> Int? {
        guard self != .full, let size = GoatImageCache.imagePixelSize(in: data), size.width > 0, size.height > 0 else { return nil }
        let scale = switch self {
        case .full: CGFloat(1)
        case .filling(let side): CGFloat(side) / min(size.width, size.height)
        case .fitting(let width): CGFloat(width) / size.width
        }
        return max(1, Int((max(size.width, size.height) * min(1, scale)).rounded(.up)))
    }
}

#if os(iOS)
/// The system camera for Take Photo; returns a JPEG or nil when cancelled.
struct GoatBotCameraPicker: UIViewControllerRepresentable {
    let onFinish: (Data?) -> Void

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ controller: UIImagePickerController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(onFinish: onFinish) }

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let onFinish: (Data?) -> Void

        init(onFinish: @escaping (Data?) -> Void) { self.onFinish = onFinish }

        func imagePickerController(_ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            let image = info[.originalImage] as? UIImage
            onFinish(image?.jpegData(compressionQuality: 0.9))
            picker.dismiss(animated: true)
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
            onFinish(nil)
            picker.dismiss(animated: true)
        }
    }
}
#endif
