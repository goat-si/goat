import SwiftUI

/// The media viewer's items for tool images: zoom, swipe, Copy image and Save or share for each.
enum ThreadToolImageMedia {
    static func items(_ images: [ThreadToolImage], loader: (any SentAttachmentLoading)?, thread: GoatThreadRef?) -> [ThreadMediaItem] {
        images.compactMap { source($0, loader: loader, thread: thread) }.enumerated().map { offset, entry in
            ThreadMediaItem(id: offset, title: entry.title, source: entry.source, kind: .image)
        }
    }

    /// Nil for a kept screenshot no loader can fetch.
    static func source(
        _ image: ThreadToolImage, loader: (any SentAttachmentLoading)?, thread: GoatThreadRef?
    ) -> (title: String, source: ThreadMediaItem.Source)? {
        let title = AttachmentViewerL10n.pick("Screenshot", "스크린샷")
        switch image {
        case .workspace(let path):
            return ((path as NSString).lastPathComponent, .workspace(path: path))
        case .inline(let id, let mimeType, let data):
            return (title, .deferred(ThreadDeferredMediaSource(key: id, fileName: fileName(mimeType), load: { data })))
        case .attachment(let ref):
            guard let loader, let thread else { return nil }
            let attachment = ThreadMessageAttachment(
                id: ref.attachmentID, kind: .image, name: fileName(ref.mimeType), mimeType: ref.mimeType, sizeBytes: ref.byteLen ?? 0
            )
            return (title, .deferred(attachmentSource(attachment, loader: loader, thread: thread)))
        }
    }

    /// A sent attachment's bytes for the viewer, read through the same byte cache its thumbnail filled.
    static func attachmentSource(
        _ attachment: ThreadMessageAttachment, loader: any SentAttachmentLoading, thread: GoatThreadRef
    ) -> ThreadDeferredMediaSource {
        let key = "attachment:\(thread.environmentId)|\(thread.threadId)|\(attachment.id)"
        return ThreadDeferredMediaSource(key: key, fileName: attachment.name, load: {
            guard let cache = SentAttachmentByteCache.defaultForCurrentProcess else {
                return try await loader.loadSentAttachment(thread: thread, attachment: attachment)
            }
            return try await cache.load(thread: thread, attachment: attachment) {
                try await loader.loadSentAttachment(thread: thread, attachment: attachment)
            }
        })
    }

    private static func fileName(_ mimeType: String) -> String {
        switch mimeType.lowercased() {
        case "image/jpeg", "image/jpg": "screenshot.jpg"
        case "image/gif": "screenshot.gif"
        case "image/webp": "screenshot.webp"
        default: "screenshot.png"
        }
    }
}

/// The thumbnails of one tool call. A tap opens the full-screen media viewer over all of them.
struct ThreadToolImageStrip: View {
    @Environment(\.threadWorkspaceMediaLoader) private var workspaceLoader
    let images: [ThreadToolImage]
    let loader: (any SentAttachmentLoading)?
    let threadRef: GoatThreadRef?
    var height: CGFloat = 84

    var body: some View {
        ThreadToolImageStripContent(
            images: images, loader: loader, threadRef: threadRef, height: height,
            media: ThreadMediaLoader(loadWorkspace: workspaceLoader)
        )
    }
}

private struct ThreadToolImageStripContent: View {
    let images: [ThreadToolImage]
    let loader: (any SentAttachmentLoading)?
    let threadRef: GoatThreadRef?
    let height: CGFloat
    @StateObject var media: ThreadMediaLoader
    @State private var presented = false
    @State private var index = 0

    private var items: [ThreadMediaItem] {
        ThreadToolImageMedia.items(images, loader: loader, thread: threadRef)
    }

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(images) { image in
                    Button { open(image) } label: {
                        WorkItemImageThumbnail(image: image, loader: loader, threadRef: threadRef, height: height)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(AttachmentViewerL10n.pick("Open screenshot", "스크린샷 열기"))
                }
            }
        }
        .threadMediaViewer(isPresented: $presented, items: items, index: index, loader: media)
    }

    private func open(_ image: ThreadToolImage) {
        guard let target = ThreadToolImageMedia.source(image, loader: loader, thread: threadRef)?.source,
              let item = items.first(where: { $0.source == target }) else { return }
        index = item.id
        presented = true
    }
}
