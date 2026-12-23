import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// RN ComposerAttachmentStrip: 72pt tiles with a remove button on each.
/// Extracted from `GoatBotComposerViews.swift` so every Chat source stays under the 600-line design-gate cap.
struct GoatBotAttachmentStrip: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let attachments: [ComposerAttachmentItem]
    let staticLayout: Bool
    let onRemove: (String) -> Void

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
                    tile(item)
                    Button {
                        onRemove(item.id)
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 9, weight: .bold))
                            .foregroundStyle(GoatHexColor(hex: 0xFFFFFF).color)
                            .frame(width: GoatBotFullMetrics.attachmentRemove, height: GoatBotFullMetrics.attachmentRemove)
                            .background(Color.black.opacity(0.55), in: Circle())
                    }
                    .buttonStyle(.plain)
                    .padding(4)
                    .accessibilityLabel(GoatBotChatCopy.removeAttachment(item.fileName, locale: copyLocale))
                }
            }
        }
    }

    @ViewBuilder
    private func tile(_ item: ComposerAttachmentItem) -> some View {
        let shape = RoundedRectangle(cornerRadius: GoatBotFullMetrics.attachmentRadius, style: .continuous)
        if item.mimeType.hasPrefix("image/"), let image = GoatBotLocalImage.load(item.localURI) {
            image
                .resizable()
                .scaledToFill()
                .frame(width: GoatBotFullMetrics.attachmentTile, height: GoatBotFullMetrics.attachmentTile)
                .clipShape(shape)
                .accessibilityLabel(BotL10n.openItem(item.fileName, copyLocale))
        } else if DraftAttachmentMediaMIME.isVideo(mimeType: item.mimeType, fileName: item.fileName, localURI: item.localURI) {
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

enum GoatBotLocalImage {
    static func load(_ uri: String) -> Image? {
        guard let url = URL(string: uri), let data = try? Data(contentsOf: url) else { return nil }
        #if canImport(UIKit)
        return UIImage(data: data).map { Image(uiImage: $0) }
        #elseif canImport(AppKit)
        return NSImage(data: data).map { Image(nsImage: $0) }
        #else
        return nil
        #endif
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
