import SwiftUI
#if canImport(AVKit)
import AVKit
#endif

/// Loads an item into a local or remote URL the viewer can draw: web and exported items as they are, workspace items through
/// the client.
@MainActor
final class ThreadMediaLoader: ObservableObject {
    let loadWorkspace: (@MainActor @Sendable (String) async throws -> URL)?
    @Published private(set) var urls: [String: URL] = [:]
    @Published private(set) var failed: Set<String> = []
    @Published private(set) var retrying: Set<String> = []
    @Published private(set) var revisions: [String: Int] = [:]
    /// Web items whose image has drawn; their actions need the image, not just its URL.
    @Published private(set) var loaded: Set<String> = []
    private var retryStamps: [String: Int] = [:]
    private var inFlight: [String: Task<URL, any Error>] = [:]

    init(loadWorkspace: (@MainActor @Sendable (String) async throws -> URL)?) {
        self.loadWorkspace = loadWorkspace
    }

    func url(for item: ThreadMediaItem) -> URL? {
        let base: URL? = switch item.source {
        case .web(let url), .localExport(let url): url
        case .workspace: urls[item.sourceKey]
        }
        guard let base, let revision = revisions[item.sourceKey], revision > 0 else { return base }
        return Self.retryURL(base, revision: revision, stamp: retryStamps[item.sourceKey] ?? 0)
    }

    func hasFailed(_ item: ThreadMediaItem) -> Bool { failed.contains(item.sourceKey) }

    /// The URL Copy image and Save or share may use: a web image the viewer decodes once it has drawn, other web items at once
    /// (a video, document or web-view image never reports an image load; sharing downloads it), a workspace file once the
    /// client delivered it, an exported file always (RN disables these actions until the media can be read,
    /// `state/mediaActions.ts:217-232`).
    func actionURL(for item: ThreadMediaItem) -> URL? {
        if case .web = item.source, item.page == .image, !loaded.contains(item.sourceKey) { return nil }
        return url(for: item)
    }

    func isRetrying(_ item: ThreadMediaItem) -> Bool { retrying.contains(item.sourceKey) }

    /// How many times the item was retried; the image view is keyed by it so a retry draws afresh.
    func revision(for item: ThreadMediaItem) -> Int { revisions[item.sourceKey] ?? 0 }

    /// The image could not be drawn (the decode failed after the URL loaded); a retry in progress ends.
    func markFailed(_ item: ThreadMediaItem) {
        failed.insert(item.sourceKey)
        retrying.remove(item.sourceKey)
        loaded.remove(item.sourceKey)
    }

    /// The image drew; a retry in progress ends.
    func markLoaded(_ item: ThreadMediaItem) {
        loaded.insert(item.sourceKey)
        retrying.remove(item.sourceKey)
        failed.remove(item.sourceKey)
    }

    /// RN `retryImage` (`MarkdownImage.tsx:152-193`): a workspace item is fetched again through the client; a web item gets a
    /// cache-busting URL. One retry at a time per item; "Retrying" lasts until the image draws or fails (`markLoaded`,
    /// `markFailed`).
    func retry(_ item: ThreadMediaItem) async {
        let key = item.sourceKey
        guard !retrying.contains(key) else { return }
        retrying.insert(key)
        revisions[key, default: 0] += 1
        retryStamps[key] = Int(Date().timeIntervalSince1970 * 1000)
        failed.remove(key)
        loaded.remove(key)
        if case .workspace = item.source {
            urls[key] = nil
            await load(item)
            // A fetch that failed ends the retry now; a fetched file still has to draw.
            if failed.contains(key) { retrying.remove(key) }
        }
    }

    /// RN's failed-image text (`MarkdownImage.tsx:233-237`).
    static func unavailableLabel(retrying: Bool) -> String {
        retrying ? "Retrying image…" : "Image unavailable · Tap to retry"
    }

    /// RN adds `retry=<time>-<revision>` to an http(s) URL, keeping its fragment, so the retry is not served from cache
    /// (`MarkdownImage.tsx:169-177`); other URLs are used as they are.
    static func retryURL(_ url: URL, revision: Int, stamp: Int) -> URL {
        guard let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https",
              url.host?.lowercased() != "pen.invalid" else { return url }
        let text = url.absoluteString
        let hash = text.firstIndex(of: "#")
        let base = hash.map { String(text[..<$0]) } ?? text
        let fragment = hash.map { String(text[$0...]) } ?? ""
        return URL(string: base + (base.contains("?") ? "&" : "?") + "retry=\(stamp)-\(revision)" + fragment) ?? url
    }

    func load(_ item: ThreadMediaItem) async {
        let key = item.sourceKey
        guard case .workspace(let path) = item.source, urls[key] == nil, !failed.contains(key), let loadWorkspace else { return }
        // A thumbnail and a viewer page asking at once share one request.
        let task = inFlight[key] ?? Task { try await loadWorkspace(path) }
        inFlight[key] = task
        do { urls[key] = try await task.value } catch { failed.insert(key) }
        inFlight[key] = nil
    }
}

/// What the media actions need from the feed: the thread's workspace root (for full and relative paths) and the file screen
/// (for "Open in file viewer"). Captured where the viewer is presented and passed into it explicitly.
struct ThreadMediaContext {
    var workspaceRoot: String?
    var openFile: (@MainActor @Sendable (String, Int?) -> Void)?
}

/// RN `MediaImagePreview` (`apps/mobile/src/components/MediaImagePreview.tsx`): full screen on black, the gallery paged,
/// a header with the title, "n / total" when there are several, the media actions, Close and the source caption; double
/// tap zooms and a downward swipe closes.
struct ThreadMediaViewer: View {
    @Environment(\.dismiss) private var dismiss
    let items: [ThreadMediaItem]
    @State var index: Int
    @ObservedObject var loader: ThreadMediaLoader
    var context = ThreadMediaContext()
    @State private var dragOffset: CGFloat = 0
    @State private var zoomed = false

    var body: some View {
        ZStack(alignment: .top) {
            Color.black.opacity(1 - min(abs(dragOffset) / 400, 0.6)).ignoresSafeArea()
            TabView(selection: $index) {
                ForEach(items) { item in
                    page(item).tag(item.id)
                }
            }
            #if os(iOS)
            .tabViewStyle(.page(indexDisplayMode: .never))
            #endif
            .offset(y: dragOffset)
            .simultaneousGesture(
                DragGesture(minimumDistance: 20)
                    .onChanged { value in
                        // A PDF scrolls vertically itself; its page does not swipe to close.
                        guard !zoomed, current?.scrollsItself != true, abs(value.translation.height) > abs(value.translation.width) else { return }
                        dragOffset = value.translation.height
                    }
                    .onEnded { value in
                        if !zoomed, current?.scrollsItself != true, abs(value.translation.height) > 120 { dismiss() } else { withAnimation(.snappy) { dragOffset = 0 } }
                    }
            )
            ThreadMediaViewerHeader(
                items: items, index: index, url: current.flatMap { loader.actionURL(for: $0) }, context: context, onClose: { dismiss() }
            )
        }
    }

    private var current: ThreadMediaItem? { items.first { $0.id == index } }

    @ViewBuilder
    private func page(_ item: ThreadMediaItem) -> some View {
        Group {
            if item.page != .image && item.page != .video {
                // The Files lane's viewers (#6651) on the app's surface, as RN's file preview shows them.
                ThreadDocumentPage(item: item, url: loader.url(for: item), failed: loader.hasFailed(item)) {
                    Task { await loader.retry(item) }
                }
            } else if let url = loader.url(for: item), item.kind == .video {
                #if canImport(AVKit)
                ThreadVideoPage(
                    url: url,
                    revision: loader.revision(for: item),
                    title: item.title,
                    isRetrying: loader.isRetrying(item),
                    onLoaded: { loader.markLoaded(item) },
                    onFailed: { loader.markFailed(item) },
                    onRetry: { Task { await loader.retry(item) } }
                )
                #endif
            } else if let url = loader.url(for: item) {
                ThreadZoomableImage(url: url, title: item.title, zoomed: $zoomed, onLoaded: { loader.markLoaded(item) })
            } else if loader.hasFailed(item) {
                if item.kind == .video {
                    VStack(spacing: 12) {
                        Text("Video unavailable")
                            .foregroundStyle(.white.opacity(0.8))
                        Button("Retry") {
                            Task { await loader.retry(item) }
                        }
                        .foregroundStyle(.white)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .accessibilityLabel("Retry video")
                    }
                } else {
                    Text("Image unavailable").foregroundStyle(.white.opacity(0.7))
                }
            } else {
                ProgressView().tint(.white)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task { await loader.load(item) }
    }
}

/// The viewer's header: the current item's title, "n / total" when the gallery has several items, the media actions and
/// Close, then the source caption (RN `MediaSourceCaption`: selectable, at most 88pt tall). RN scrolls a longer caption;
/// here it stops at five caption lines (about 88pt) with the middle elided, which keeps the file name visible.
struct ThreadMediaViewerHeader: View {
    let items: [ThreadMediaItem]
    let index: Int
    let url: URL?
    var context = ThreadMediaContext()
    let onClose: () -> Void

    private var current: ThreadMediaItem? { items.first { $0.id == index } }

    private var defaultMediaTitle: String {
        current?.kind == .video ? "Video" : "Image"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Text(current.map { $0.title.isEmpty ? defaultMediaTitle : $0.title } ?? defaultMediaTitle)
                    .font(.body)
                    .foregroundStyle(.white)
                    .lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if items.count > 1, let position = items.firstIndex(where: { $0.id == index }) {
                    Text("\(position + 1) / \(items.count)")
                        .font(.caption.weight(.medium))
                        .monospacedDigit()
                        .foregroundStyle(.white.opacity(0.9))
                        .padding(.horizontal, 10)
                        .padding(.vertical, 4)
                        .background(Capsule().fill(.black.opacity(0.6)))
                        .accessibilityLabel("\(defaultMediaTitle) \(position + 1) of \(items.count)")
                }
                if let current {
                    ThreadMediaActionsMenu(item: current, url: url, context: context, onOpenFile: onClose)
                        .foregroundStyle(.white)
                }
                Button(action: onClose) {
                    Image(systemName: "xmark").font(.system(size: 20)).foregroundStyle(.white).frame(width: 44, height: 44)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(current?.kind == .video ? "Close video" : "Close image")
            }
            .padding(.horizontal, 12)
            if let caption = current?.caption(workspaceRoot: context.workspaceRoot) {
                Text(caption)
                    .font(.caption)
                    .foregroundStyle(.white.opacity(0.7))
                    .lineLimit(5)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.bottom, 8)
            }
        }
        .background(Color.black.opacity(0.7).ignoresSafeArea(edges: .top))
    }
}

#if canImport(AVKit)
/// A video page; keeps `AVPlayer` in state across drag/page re-renders, replaces the item cleanly
/// when retry refreshes the authenticated URL (including identical `.localExport`/`pen.invalid` URLs
/// keyed by `revision` + `localRetryCount`), and clears `ThreadMediaLoader.retrying` on load/failure.
private struct ThreadVideoPage: View {
    private struct LoadKey: Hashable {
        let url: URL
        let revision: Int
        let localRetryCount: Int
    }

    let url: URL
    let revision: Int
    let title: String
    let isRetrying: Bool
    let onLoaded: () -> Void
    let onFailed: () -> Void
    let onRetry: () -> Void
    @State private var player: AVPlayer?
    @State private var loadedKey: LoadKey?
    @State private var localRetryCount = 0
    @State private var playbackFailed = false
    @State private var statusObservation: NSKeyValueObservation?

    private var currentKey: LoadKey {
        LoadKey(url: url, revision: revision, localRetryCount: localRetryCount)
    }

    var body: some View {
        Group {
            if playbackFailed {
                VStack(spacing: 12) {
                    Text("Video unavailable")
                        .foregroundStyle(.white.opacity(0.8))
                    Button(isRetrying ? "Retrying…" : "Retry") {
                        playbackFailed = false
                        loadedKey = nil
                        localRetryCount &+= 1
                        onRetry()
                    }
                    .foregroundStyle(.white)
                    .disabled(isRetrying)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .accessibilityLabel("Retry video")
                }
            } else if let player {
                VideoPlayer(player: player)
                    .accessibilityLabel(title.isEmpty ? "Video" : title)
            } else {
                ProgressView().tint(.white)
            }
        }
        .task(id: currentKey) {
            let key = currentKey
            guard loadedKey != key || player == nil else { return }
            loadPlayer(for: key)
        }
        .onDisappear {
            statusObservation?.invalidate()
            statusObservation = nil
            player?.pause()
        }
    }

    private func loadPlayer(for key: LoadKey) {
        statusObservation?.invalidate()
        statusObservation = nil
        player?.pause()
        playbackFailed = false
        let item = AVPlayerItem(url: key.url)
        let activePlayer = player ?? AVPlayer()
        activePlayer.replaceCurrentItem(with: item)
        statusObservation = item.observe(\.status, options: [.initial, .new]) { observedItem, _ in
            let status = observedItem.status
            Task { @MainActor in
                guard activePlayer.currentItem === observedItem else { return }
                switch status {
                case .readyToPlay:
                    onLoaded()
                case .failed:
                    playbackFailed = true
                    activePlayer.pause()
                    onFailed()
                case .unknown:
                    break
                @unknown default:
                    break
                }
            }
        }
        player = activePlayer
        loadedKey = key
        activePlayer.play()
    }
}
#endif

/// One page of the viewer: fitted, pinch and double tap to zoom.
private struct ThreadZoomableImage: View {
    let url: URL
    let title: String
    @Binding var zoomed: Bool
    var onLoaded: () -> Void = {}
    @State private var scale: CGFloat = 1
    @GestureState private var pinch: CGFloat = 1

    var body: some View {
        AsyncImage(url: url) { phase in
            if case .success(let loaded) = phase {
                loaded.resizable().scaledToFit()
                    .scaleEffect(min(max(scale * pinch, 1), 6))
                    .gesture(MagnifyGesture().updating($pinch) { value, state, _ in state = value.magnification }
                        .onEnded { value in
                            scale = min(max(scale * value.magnification, 1), 6)
                            zoomed = scale > 1
                        })
                    .onTapGesture(count: 2) {
                        withAnimation(.snappy) { scale = scale > 1 ? 1 : 2.5 }
                        zoomed = scale > 1
                    }
                    .onAppear(perform: onLoaded)
                    .accessibilityLabel(title.isEmpty ? "Image" : title)
            } else if case .failure = phase {
                Text("Image unavailable").foregroundStyle(.white.opacity(0.7))
            } else {
                ProgressView().tint(.white)
            }
        }
    }
}

private struct ThreadMediaViewerPresenter: ViewModifier {
    @Environment(\.goatOpenFeedFile) private var openFile
    @Environment(\.threadWorkspaceRoot) private var workspaceRoot
    @Binding var isPresented: Bool
    let items: [ThreadMediaItem]
    let index: Int
    let loader: ThreadMediaLoader

    func body(content: Content) -> some View {
        let context = ThreadMediaContext(workspaceRoot: workspaceRoot, openFile: openFile)
        #if os(iOS)
        content.fullScreenCover(isPresented: $isPresented) { ThreadMediaViewer(items: items, index: index, loader: loader, context: context) }
        #else
        content.sheet(isPresented: $isPresented) { ThreadMediaViewer(items: items, index: index, loader: loader, context: context) }
        #endif
    }
}

extension View {
    func threadMediaViewer(isPresented: Binding<Bool>, items: [ThreadMediaItem], index: Int, loader: ThreadMediaLoader) -> some View {
        modifier(ThreadMediaViewerPresenter(isPresented: isPresented, items: items, index: index, loader: loader))
    }
}

/// A PDF, audio, table or web page of the viewer: the Files lane's `FilePdfPreview`, `FileAudioPreview`,
/// `DelimitedTableView` and `FileWebPreview` (#6651) on the app's surface, under the viewer's header. RN opens documents and
/// PDFs in Quick Look on iOS (`components/FilePreview.ios.tsx`); the web view draws Office files with the same system engine.
private struct ThreadDocumentPage: View {
    @Environment(\.goatPalette) private var palette
    let item: ThreadMediaItem
    let url: URL?
    let failed: Bool
    let onRetry: () -> Void

    var body: some View {
        Group {
            if item.page == .audio {
                FileAudioPreview(url: failed ? nil : url, onRetry: onRetry)
            } else if let url {
                switch item.page {
                case .table(let delimiter): ThreadDelimitedTablePage(url: url, delimiter: delimiter)
                case .webView: FileWebPreview(url: url)
                default: FilePdfPreview(url: url)
                }
            } else if failed {
                VStack(spacing: 8) {
                    Text("Preview failed").bold()
                    Button("Retry", action: onRetry)
                }
            } else {
                ProgressView("Preparing preview…")
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.screen.color)
        .padding(.top, 56)
    }
}

/// A CSV or TSV behind a URL: its first megabyte downloaded once and drawn by the Files lane's table, which stops at its own
/// row and column limits (the Files screen reads the same first megabyte).
private struct ThreadDelimitedTablePage: View {
    static let byteLimit = 1_048_576
    let url: URL
    let delimiter: Character
    @State private var contents: String?
    @State private var failed = false
    @State private var attempt = 0

    var body: some View {
        Group {
            if let contents {
                DelimitedTableView(contents: contents, delimiter: delimiter)
            } else if failed {
                VStack(spacing: 8) {
                    Text("Preview failed").bold()
                    Button("Retry") { failed = false; attempt += 1 }
                }
            } else {
                ProgressView("Preparing preview…")
            }
        }
        .task(id: attempt) {
            guard contents == nil else { return }
            do {
                // Reads no more than the first megabyte, however large the file is.
                let (bytes, response) = try await URLSession.shared.bytes(from: url)
                if let http = response as? HTTPURLResponse, !(200..<300).contains(http.statusCode) { throw URLError(.badServerResponse) }
                var data = Data()
                data.reserveCapacity(Self.byteLimit)
                for try await byte in bytes {
                    data.append(byte)
                    if data.count >= Self.byteLimit { break }
                }
                bytes.task.cancel()
                contents = String(decoding: data, as: UTF8.self)
            } catch {
                if !Task.isCancelled { failed = true }
            }
        }
    }
}
