import SwiftUI

/// Markdown images in the feed (RN `MarkdownImage.tsx:244-262`, `useThreadFeedMarkdown.tsx:296-298`): a paragraph that is
/// only images draws them; tapping one opens the full-screen media viewer. A workspace image loads through the client and
/// never opens the file screen.
struct ThreadMarkdownImage: Equatable {
    let alt: String
    let source: String
    /// The same for the same picture wherever it appears; the feed identifies its rows by it.
    let contentID: String

    init(alt: String, source: String) {
        self.alt = alt
        self.source = source
        contentID = ThreadDataImage.contentID(source)
    }

    /// The images of a paragraph made only of `![alt](source)`, or nil when it holds anything else.
    static func imagesOnly(in paragraph: String) -> [ThreadMarkdownImage]? {
        guard MarkdownQuickLook.mayContain("![", in: paragraph), paragraph.contains("![") else { return nil }
        let text = paragraph as NSString
        var images: [ThreadMarkdownImage] = []
        var rest = ""
        var cursor = 0
        var counter = MarkdownScanCounter()
        for match in imageMatches(in: paragraph, counter: &counter) {
            rest += text.substring(with: NSRange(location: cursor, length: match.range.location - cursor))
            images.append(ThreadMarkdownImage(alt: match.alt, source: match.source))
            cursor = match.range.location + match.range.length
        }
        rest += text.substring(from: cursor)
        guard !images.isEmpty, rest.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return images
    }

    /// The matches of the old pattern `!\[([^\]\n]*)\]\(([^)\s]+)\)` (leftmost, non-overlapping, in UTF-16 units), found in
    /// one pass. The regex retried from every '!' and was quadratic on a long line of '![' (iOS parity pass 19 P19G-02).
    /// A failed attempt cannot succeed from any start before the point where it failed, so the scan resumes there; a
    /// destination run that ended without ')' fails every later attempt whose destination starts inside it.
    /// `\s` is ICU's: the Unicode White_Space property (U+0085 and U+000B included). Every White_Space scalar is one UTF-16 unit.
    static func imageMatches(in text: String, counter: inout MarkdownScanCounter) -> [(range: NSRange, alt: String, source: String)] {
        let units = Array(text.utf16)
        func isSpace(_ unit: UInt16) -> Bool {
            Unicode.Scalar(unit)?.properties.isWhitespace ?? false
        }
        var matches: [(range: NSRange, alt: String, source: String)] = []
        var deadDestinationEnd = -1
        var index = 0
        while index + 1 < units.count {
            counter.steps += 1
            guard units[index] == 0x21, units[index + 1] == 0x5B else { index += 1; continue }
            var close = index + 2
            while close < units.count, units[close] != 0x5D, units[close] != 0x0A { close += 1; counter.steps += 1 }
            guard close < units.count, units[close] == 0x5D else { index = max(close, index + 1); continue }
            // Every start between here and the ']' reaches the same ']' and fails the same way, so a miss resumes after it.
            guard close + 1 < units.count, units[close + 1] == 0x28 else { index = close + 1; continue }
            let destinationStart = close + 2
            guard destinationStart >= deadDestinationEnd else { index = close + 1; continue }
            var end = destinationStart
            while end < units.count, units[end] != 0x29, !isSpace(units[end]) { end += 1; counter.steps += 1 }
            guard end < units.count, units[end] == 0x29, end > destinationStart else {
                if end >= units.count || isSpace(units[end]) { deadDestinationEnd = end }
                index = close + 1
                continue
            }
            let alt = String(decoding: units[(index + 2)..<close], as: UTF16.self)
            let source = String(decoding: units[destinationStart..<end], as: UTF16.self)
            matches.append((NSRange(location: index, length: end + 1 - index), alt, source))
            index = end + 1
        }
        return matches
    }

    /// A web image the preview can load.
    /// What stands in for an image that cannot draw: its alt text, else its source. A `data:` URL is never printed.
    var fallbackLabel: String {
        if !alt.isEmpty { return alt }
        return ThreadDataImage.isDataURL(source) ? MediaL10n.imageUnavailable() : source
    }

    var webURL: URL? {
        guard let url = URL(string: source), let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http" else { return nil }
        return url
    }

    /// Every `![alt](source)` of a message outside fenced code, first occurrence per source (RN `markdownImageSources`,
    /// `lib/markdownImageSources.ts:3-25`). Reference-style images are not drawn by the feed, so they are not collected.
    static func all(in markdown: String) -> [ThreadMarkdownImage] {
        guard markdown.contains("![") else { return [] }
        var images: [ThreadMarkdownImage] = []
        var seen = Set<String>()
        var fence: (marker: Character, length: Int, depth: Int)?
        var counter = MarkdownScanCounter()
        for line in markdown.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n") {
            let quoted = FenceOpenerScan.quotedLine(line)
            if let open = fence, open.depth > quoted.depth { fence = nil }
            if let marker = FenceOpenerScan.parse(quoted.content, indent: .threeSpaces) {
                if let open = fence {
                    if open.depth == quoted.depth, marker.closes(marker: open.marker, length: open.length) {
                        fence = nil
                    }
                    continue
                } else if !marker.hasInvalidBacktickInfo {
                    fence = (marker.marker, marker.length, quoted.depth)
                    continue
                }
            }
            guard fence == nil, line.contains("![") else { continue }
            for match in imageMatches(in: line, counter: &counter) {
                let image = ThreadMarkdownImage(alt: match.alt, source: match.source)
                guard seen.insert(image.contentID).inserted else { continue }
                images.append(image)
            }
        }
        return images
    }

    /// One image of a paragraph with its identity, which follows the picture when the ones around it change.
    struct Row: Identifiable {
        let id: String
        /// Its position, by which the paragraph's viewer items are numbered.
        let offset: Int
        let image: ThreadMarkdownImage
    }

    /// A picture shown twice in one paragraph gets two ids.
    static func rows(_ images: [ThreadMarkdownImage]) -> [Row] {
        var occurrences: [String: Int] = [:]
        return images.enumerated().map { offset, image in
            let occurrence = occurrences[image.contentID, default: 0]
            occurrences[image.contentID] = occurrence + 1
            return Row(id: "\(image.contentID)#\(occurrence)", offset: offset, image: image)
        }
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

/// The images of one paragraph (RN `MarkdownImage` with `withGallery`, `MarkdownImage.tsx:244-262`): each draws in a
/// `ThreadMarkdownImageSlot`; a tap opens the viewer at that image with the message's images as its gallery, and a long-press shows the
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
            ForEach(ThreadMarkdownImage.rows(images)) { row in
                let image = row.image
                if let item = items.first(where: { $0.id == row.offset }) {
                    if item.kind == .video {
                        ThreadMarkdownVideoView(
                            item: item,
                            image: image,
                            loader: loader,
                            workspaceRoot: workspaceRoot,
                            openFile: openFile,
                            onOpenFullscreen: {
                                if let gallery = ThreadMediaItem.viewerGallery(
                                    selected: image,
                                    group: group,
                                    canLoadWorkspace: loader.loadWorkspace != nil
                                ) {
                                    presented = ThreadMediaPresentation(items: gallery.items, index: gallery.index)
                                }
                            }
                        )
                    } else if item.drawsAsFileRow {
                        fileRow(item, image: image)
                    } else {
                        thumbnail(item, image: image)
                    }
                } else if ThreadMarkdownStandaloneVideoParser.isVideoExtensionPath(image.source) {
                    ThreadMarkdownVideoUnavailableCard(
                        title: ThreadMarkdownVideoLayout.displayTitle(title: image.alt, sourcePath: image.source)
                    )
                } else {
                    Text(image.fallbackLabel)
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
                    ThreadMarkdownImageSlot(phase: .failed)
                } else if let url = loader.url(for: item), item.page == .svg {
                    ThreadMarkdownImageSlot(
                        phase: .svg(url), onLoaded: { loader.markLoaded(item) }, onFailed: { loader.markFailed(item) }
                    )
                } else if let url = loader.url(for: item) {
                    // The image keeps loading while "Retrying image…" shows, so the retry ends when it draws or fails.
                    ThreadMarkdownCachedThumbnail(
                        url: url,
                        sourceKey: item.sourceKey,
                        revision: loader.revision(for: item),
                        isRetrying: loader.isRetrying(item),
                        onLoaded: { loader.markLoaded(item) },
                        onFailed: { loader.markFailed(item) }
                    )
                } else {
                    ThreadMarkdownImageSlot(phase: loader.isRetrying(item) ? .retrying : .loading)
                }
            }
        }
        .buttonStyle(.plain)
        .disabled(loader.isRetrying(item))
        .contextMenu {
            ThreadMediaActions(item: item, url: loader.actionURL(for: item), context: ThreadMediaContext(workspaceRoot: workspaceRoot, openFile: openFile))
        }
        .accessibilityLabel(
            loader.hasFailed(item) ? GoatL10n.sourceText("Retry image", ko: "이미지 다시 시도")
                : item.title.isEmpty ? GoatL10n.sourceText("Markdown image", ko: "마크다운 이미지") : item.title
        )
        .accessibilityHint(GoatL10n.sourceText("Touch and hold for media actions", ko: "길게 누르면 미디어 동작이 나옵니다"))
        .accessibilityAddTraits(loader.hasFailed(item) ? .isButton : .isImage)
        .task { await loader.load(item) }
    }
}

/// Shared-cache markdown thumbnail eliminating uncached `AsyncImage` reloads on feed scroll.
private struct ThreadMarkdownCachedThumbnail: View {
    private static let maxPixelDimension = 1200

    let url: URL
    let sourceKey: String
    let revision: Int
    let isRetrying: Bool
    let onLoaded: () -> Void
    let onFailed: () -> Void

    @State private var loadedImage: GoatCachedImage?
    @State private var loadedTaskID: String?
    @State private var failedTaskID: String?

    /// A deferred item's file is new for every loader, so its bitmap is kept by source.
    private var cacheKey: String {
        sourceKey.hasPrefix("deferred:")
            ? "markdown|\(Self.maxPixelDimension)|\(sourceKey)"
            : GoatImageCache.urlCacheKey(for: url, maxPixelDimension: Self.maxPixelDimension)
    }

    private var taskID: String {
        "\(url.absoluteString)|\(revision)"
    }

    var body: some View {
        let cached = (loadedTaskID == taskID ? loadedImage : nil)
            ?? (isRetrying ? nil : GoatImageCache.shared.cachedImage(forKey: cacheKey))
        let phase: ThreadMarkdownImageSlot.Phase = if let cached {
            .loaded(cached)
        } else if failedTaskID == taskID {
            .failed
        } else if isRetrying {
            .retrying
        } else {
            .loading
        }
        ThreadMarkdownImageSlot(phase: phase, onLoaded: onLoaded)
        .task(id: taskID) {
            let key = cacheKey
            if isRetrying {
                GoatImageCache.shared.removeCachedImage(forKey: key)
            } else if let hit = GoatImageCache.shared.cachedImage(forKey: key) {
                loadedTaskID = taskID
                loadedImage = hit
                failedTaskID = nil
                onLoaded()
                return
            }
            let decoded = await GoatImageCache.shared.load(
                url: url,
                key: key,
                maxPixelDimension: Self.maxPixelDimension
            )
            guard !Task.isCancelled else { return }
            if let decoded {
                loadedTaskID = taskID
                loadedImage = decoded
                failedTaskID = nil
                onLoaded()
            } else {
                loadedTaskID = nil
                loadedImage = nil
                failedTaskID = taskID
                onFailed()
            }
        }
    }
}

/// A thumbnail that could not load: RN's "Image unavailable · Tap to retry" on the code-block well, "Retrying image…" meanwhile
/// (`MarkdownImage.tsx:213-238`).
struct ThreadMarkdownImageUnavailableView: View {
    @Environment(\.goatPalette) private var palette
    let retrying: Bool
    /// Fills the fixed frame of a `ThreadMarkdownImageSlot` instead of taking its own height.
    var fillsFrame = false

    var body: some View {
        Text(ThreadMediaLoader.unavailableLabel(retrying: retrying))
            .font(.footnote)
            .foregroundStyle(palette.foregroundMuted.color)
            .multilineTextAlignment(.center)
            .padding(12)
            .frame(maxWidth: .infinity, minHeight: fillsFrame ? nil : 120, maxHeight: fillsFrame ? .infinity : nil)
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
        .accessibilityHint(GoatL10n.sourceText("Opens the preview", ko: "미리보기를 엽니다"))
    }
}
