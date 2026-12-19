import SwiftUI

/// Markdown images in the feed (RN `MarkdownImage.tsx:244-262`, `useThreadFeedMarkdown.tsx:296-298`): a paragraph that is
/// only images draws them; tapping one opens the full-screen media viewer. A workspace image loads through the client and
/// never opens the file screen.
struct ThreadMarkdownImage: Equatable {
    let alt: String
    let source: String

    /// The images of a paragraph made only of `![alt](source)`, or nil when it holds anything else.
    static func imagesOnly(in paragraph: String) -> [ThreadMarkdownImage]? {
        let pattern = #"!\[([^\]\n]*)\]\(([^)\s]+)\)"#
        guard paragraph.contains("!["), let regex = try? NSRegularExpression(pattern: pattern) else { return nil }
        let text = paragraph as NSString
        var images: [ThreadMarkdownImage] = []
        var rest = ""
        var cursor = 0
        for match in regex.matches(in: paragraph, range: NSRange(location: 0, length: text.length)) {
            rest += text.substring(with: NSRange(location: cursor, length: match.range.location - cursor))
            images.append(ThreadMarkdownImage(alt: text.substring(with: match.range(at: 1)), source: text.substring(with: match.range(at: 2))))
            cursor = match.range.location + match.range.length
        }
        rest += text.substring(from: cursor)
        guard !images.isEmpty, rest.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return images
    }

    /// A web image the preview can load.
    var webURL: URL? {
        guard let url = URL(string: source), let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http" else { return nil }
        return url
    }

    /// Every `![alt](source)` of a message outside fenced code, first occurrence per source (RN `markdownImageSources`,
    /// `lib/markdownImageSources.ts:3-25`). Reference-style images are not drawn by the feed, so they are not collected.
    static func all(in markdown: String) -> [ThreadMarkdownImage] {
        guard markdown.contains("!["), let regex = try? NSRegularExpression(pattern: #"!\[([^\]\n]*)\]\(([^)\s]+)\)"#) else { return [] }
        var images: [ThreadMarkdownImage] = []
        var seen = Set<String>()
        var fence: Substring?
        for line in markdown.split(separator: "\n", omittingEmptySubsequences: false) {
            let trimmed = line.drop { $0 == " " }
            let marker = trimmed.prefix { $0 == "`" || $0 == "~" }
            if marker.count >= 3, Set(marker).count == 1 {
                if let open = fence {
                    if marker.first == open.first, marker.count >= open.count { fence = nil }
                } else {
                    fence = marker
                }
                continue
            }
            guard fence == nil, line.contains("![") else { continue }
            let text = String(line) as NSString
            for match in regex.matches(in: String(line), range: NSRange(location: 0, length: text.length)) {
                let source = text.substring(with: match.range(at: 2))
                guard seen.insert(source).inserted else { continue }
                images.append(ThreadMarkdownImage(alt: text.substring(with: match.range(at: 1)), source: source))
            }
        }
        return images
    }
}

private struct ThreadMessageImageGroupKey: EnvironmentKey {
    static let defaultValue: [ThreadMarkdownImage] = []
}

private struct ThreadWorkspaceMediaLoaderKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable (String) async throws -> URL)? = nil
}

extension EnvironmentValues {
    /// The images of the message being drawn; the media viewer pages them all (RN `MessageImageGalleryScope`).
    var threadMessageImageGroup: [ThreadMarkdownImage] {
        get { self[ThreadMessageImageGroupKey.self] }
        set { self[ThreadMessageImageGroupKey.self] = newValue }
    }

    /// Loads a workspace image or video for the feed; nil while the client cannot serve workspace media.
    var threadWorkspaceMediaLoader: (@MainActor @Sendable (String) async throws -> URL)? {
        get { self[ThreadWorkspaceMediaLoaderKey.self] }
        set { self[ThreadWorkspaceMediaLoaderKey.self] = newValue }
    }
}

/// The images of one paragraph (RN `MarkdownImage` with `withGallery`, `MarkdownImage.tsx:244-262`): each draws a thumbnail up to
/// 240pt tall; a tap opens the viewer at that image with the message's images as its gallery, and a long-press shows the
/// media actions. A workspace image the client cannot load shows its alt text without a tap; an image never opens the
/// file screen.
struct ThreadMarkdownImageGallery: View {
    @Environment(\.threadWorkspaceMediaLoader) private var workspaceLoader
    @Environment(\.threadMessageImageGroup) private var messageImages
    let images: [ThreadMarkdownImage]

    var body: some View {
        ThreadMarkdownImageGalleryContent(
            images: images, group: messageImages.isEmpty ? images : messageImages, loader: ThreadMediaLoader(loadWorkspace: workspaceLoader)
        )
    }
}

private struct ThreadMediaPresentation: Equatable {
    let items: [ThreadMediaItem]
    let index: Int
}

private struct ThreadMarkdownImageGalleryContent: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatOpenFeedFile) private var openFile
    @Environment(\.threadWorkspaceRoot) private var workspaceRoot
    let images: [ThreadMarkdownImage]
    let group: [ThreadMarkdownImage]
    @StateObject var loader: ThreadMediaLoader
    @State private var presented: ThreadMediaPresentation?

    init(images: [ThreadMarkdownImage], group: [ThreadMarkdownImage], loader: ThreadMediaLoader) {
        self.images = images
        self.group = group
        self._loader = StateObject(wrappedValue: loader)
    }

    private var items: [ThreadMediaItem] {
        ThreadMediaItem.gallery(images, canLoadWorkspace: loader.loadWorkspace != nil)
    }

    var body: some View {
        let items = items
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(images.enumerated()), id: \.offset) { offset, image in
                if let item = items.first(where: { $0.id == offset }) {
                    if item.drawsAsFileRow { fileRow(item, image: image) } else { thumbnail(item, image: image) }
                } else {
                    Text(image.alt.isEmpty ? image.source : image.alt)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
        .threadMediaViewer(
            isPresented: Binding(get: { presented != nil }, set: { if !$0 { presented = nil } }),
            items: presented?.items ?? [], index: presented?.index ?? 0, loader: loader
        )
    }

    private func thumbnail(_ item: ThreadMediaItem, image: ThreadMarkdownImage) -> some View {
        Button {
            // RN MarkdownImage.tsx:213-226: a failed image retries on tap instead of opening the viewer.
            if loader.hasFailed(item) {
                Task { await loader.retry(item) }
                return
            }
            if let gallery = ThreadMediaItem.viewerGallery(selected: image, group: group, canLoadWorkspace: loader.loadWorkspace != nil) {
                presented = ThreadMediaPresentation(items: gallery.items, index: gallery.index)
            }
        } label: {
            Group {
                if loader.hasFailed(item) {
                    unavailable(retrying: false)
                } else if let url = loader.url(for: item) {
                    // The image keeps loading while "Retrying image…" shows, so the retry ends when it draws or fails.
                    AsyncImage(url: url) { phase in
                        switch phase {
                        case .success(let drawn): drawn.resizable().scaledToFit().onAppear { loader.markLoaded(item) }
                        case .failure: unavailable(retrying: false).onAppear { loader.markFailed(item) }
                        default:
                            if loader.isRetrying(item) { unavailable(retrying: true) } else { ProgressView().padding(24) }
                        }
                    }
                    .id(loader.revision(for: item))
                } else if loader.isRetrying(item) {
                    unavailable(retrying: true)
                } else {
                    ProgressView().padding(24)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: 240, alignment: .leading)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        }
        .buttonStyle(.plain)
        .disabled(loader.isRetrying(item))
        .contextMenu {
            ThreadMediaActions(item: item, url: loader.actionURL(for: item), context: ThreadMediaContext(workspaceRoot: workspaceRoot, openFile: openFile))
        }
        .accessibilityLabel(loader.hasFailed(item) ? "Retry image" : (item.title.isEmpty ? "Markdown image" : item.title))
        .accessibilityHint("Touch and hold for media actions")
        .accessibilityAddTraits(loader.hasFailed(item) ? .isButton : .isImage)
        .task { await loader.load(item) }
    }

    private func unavailable(retrying: Bool) -> some View {
        ThreadMarkdownImageUnavailableView(retrying: retrying)
    }
}

/// A thumbnail that could not load: RN's "Image unavailable · Tap to retry" on the code-block well, "Retrying image…" meanwhile
/// (`MarkdownImage.tsx:213-238`).
struct ThreadMarkdownImageUnavailableView: View {
    @Environment(\.goatPalette) private var palette
    let retrying: Bool

    var body: some View {
        Text(ThreadMediaLoader.unavailableLabel(retrying: retrying))
            .font(.footnote)
            .foregroundStyle(palette.foregroundMuted.color)
            .multilineTextAlignment(.center)
            .padding(12)
            .frame(maxWidth: .infinity, minHeight: 120)
            .background(ThreadRNFeedStyle.mdCodeBg(for: palette).color)
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(palette.hairlineColor, lineWidth: GoatTokens.Layout.hairlineWidth))
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}

extension ThreadMarkdownImageGalleryContent {
    /// An embedded PDF, audio file or video: a row with its kind's glyph and name that opens the viewer (RN shows such embeds
    /// by name, `markdownFileEmbedLabel`, `lib/markdownMedia.ts:187-205`). Nothing loads until it opens.
    func fileRow(_ item: ThreadMediaItem, image: ThreadMarkdownImage) -> some View {
        let name = item.title.isEmpty ? (image.source as NSString).lastPathComponent : item.title
        let glyph = switch item.kind {
        case .pdf: "doc.richtext"
        case .audio: "waveform"
        case .video: "play.rectangle"
        case .image: "photo"
        case .document: item.page == .webView ? "doc.text" : "tablecells"
        default: "doc"
        }
        return Button {
            if let gallery = ThreadMediaItem.viewerGallery(selected: image, group: group, canLoadWorkspace: loader.loadWorkspace != nil) {
                presented = ThreadMediaPresentation(items: gallery.items, index: gallery.index)
            }
        } label: {
            HStack(spacing: 10) {
                Image(systemName: glyph)
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                Text(name)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 44)
            .background(ThreadRNFeedStyle.mdCodeBg(for: palette).color)
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        }
        .buttonStyle(.plain)
        .contextMenu {
            ThreadMediaActions(item: item, url: loader.actionURL(for: item), context: ThreadMediaContext(workspaceRoot: workspaceRoot, openFile: openFile))
        }
        .accessibilityLabel(name)
        .accessibilityHint("Opens the preview")
    }
}
