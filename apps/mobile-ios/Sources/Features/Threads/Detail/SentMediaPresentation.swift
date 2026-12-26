import SwiftUI

enum SentMediaPresentation: Equatable {
    case gallery, pdf, audio, video, file, unknown

    @MainActor
    static func kind(_ attachment: ThreadMessageAttachment) -> Self {
        switch attachment.kind {
        case .image: return .gallery
        case .file:
            let mime = attachment.mimeType.lowercased().trimmingCharacters(in: .whitespaces)
            if mime.hasPrefix("audio/") { return .audio }
            if mime.hasPrefix("video/") { return .video }
            if ThreadMessageAttachmentsView.isPDF(attachment) { return .pdf }
            return .file
        case .unknown: return .unknown
        }
    }

    static func visible(_ items: [ThreadMessageAttachment], inline: Set<String>) -> [ThreadMessageAttachment] {
        items.filter { $0.kind == .image || !inline.contains($0.id) }
    }

    /// The pages of the zoomable media viewer for a message's sent images, in message order. Each page reads its bytes
    /// through the byte cache the thumbnail filled, and Save or share works on the file the viewer writes.
    static func viewerItems(
        _ attachments: [ThreadMessageAttachment], loader: any SentAttachmentLoading, thread: GoatThreadRef
    ) -> [ThreadMediaItem] {
        attachments.filter { $0.kind == .image }.enumerated().map { offset, attachment in
            ThreadMediaItem(
                id: offset, title: attachment.name,
                source: .deferred(ThreadToolImageMedia.attachmentSource(attachment, loader: loader, thread: thread)),
                kind: .image
            )
        }
    }

    /// The viewer page of the tapped image; the first page when it is not one of the message's images.
    static func viewerIndex(of id: String, in attachments: [ThreadMessageAttachment]) -> Int {
        attachments.filter { $0.kind == .image }.firstIndex { $0.id == id } ?? 0
    }
}

/// Sent photos and generated images in the full-screen media viewer: pinch, double tap and drag to zoom and pan, swipe down
/// to close, swipe sideways between the message's images, and Copy image or Save or share in the header.
struct SentImageViewer: View {
    let items: [ThreadMediaItem]
    let index: Int
    @StateObject private var loader = ThreadMediaLoader(loadWorkspace: nil)

    init(attachments: [ThreadMessageAttachment], selected: String, loader: any SentAttachmentLoading, thread: GoatThreadRef) {
        items = SentMediaPresentation.viewerItems(attachments, loader: loader, thread: thread)
        index = SentMediaPresentation.viewerIndex(of: selected, in: attachments)
    }

    var body: some View {
        ThreadMediaViewer(items: items, index: index, loader: loader)
    }
}

struct SentMediaGallery: View {
    @Environment(\.locale) private var locale
    let thread: GoatThreadRef
    let items: [ThreadMessageAttachment]
    let loader: any SentAttachmentLoading
    @State var selected: String
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            TabView(selection: $selected) {
                ForEach(items) { item in
                    SentAttachmentContent(thread: thread, attachment: item, loader: loader)
                        .tag(item.id)
                }
            }
            #if os(iOS)
            .tabViewStyle(.page(indexDisplayMode: items.count > 1 ? .automatic : .never))
            #endif
            .navigationTitle(items.first { $0.id == selected }?.name ?? GoatL10n.sourceText("Attachment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.sourceText("Close", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { dismiss() }
                }
            }
        }
    }
}
