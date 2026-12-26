import Foundation
import SwiftUI
#if canImport(UIKit) && !os(macOS)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Fullscreen dark media viewer for Media Studio (`MobileMediaViewer.tsx`).
public struct MediaStudioViewer: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.locale) private var locale

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public let items: [MediaLibraryItem]
    public let initialId: String
    public let capabilities: MediaCapabilitiesResponse?
    public let urlGeneration: UInt64
    public let findItem: (String) -> MediaLibraryItem?
    public let resolveURL: (@MainActor (String) async -> URL?)?
    public let onShareFile: (@MainActor (MediaLibraryItem) async throws -> MediaDownloadedFile)?
    public let onClose: () -> Void
    public let onToggleSaved: (MediaLibraryItem) -> Void
    public let onDelete: (MediaLibraryItem) -> Void
    public let onEdit: (MediaLibraryItem) -> Void
    public let onReuse: (MediaLibraryItem) -> Void

    @State private var selectedId: String
    @State private var isInfoPresented = false
    @State private var showingBefore = false
    @State private var copied = false
    @State private var copyResetTask: Task<Void, Never>?
    @State private var shareTask: Task<Void, Never>?
    @State private var isPreparingShare = false
    @State private var shareFileToPresent: MediaDownloadedFile?
    @State private var isShareErrorPresented = false
    @State private var isDeleteConfirmPresented = false
    @State private var reporter = ProblemReporter()
    @State private var resolvedURLs: [String: URL] = [:]
    @State private var lastResolvedGeneration: UInt64 = 0
    @State private var isResolvingURLs = false
    @State private var gesture = ViewerGestureState()
    @GestureState private var isPinchGestureActive = false
    @GestureState private var isDragGestureActive = false

    public init(
        items: [MediaLibraryItem],
        initialId: String,
        capabilities: MediaCapabilitiesResponse? = nil,
        urlGeneration: UInt64 = 0,
        findItem: @escaping (String) -> MediaLibraryItem?,
        resolveURL: (@MainActor (String) async -> URL?)? = nil,
        onShareFile: (@MainActor (MediaLibraryItem) async throws -> MediaDownloadedFile)? = nil,
        onClose: @escaping () -> Void,
        onToggleSaved: @escaping (MediaLibraryItem) -> Void,
        onDelete: @escaping (MediaLibraryItem) -> Void,
        onEdit: @escaping (MediaLibraryItem) -> Void,
        onReuse: @escaping (MediaLibraryItem) -> Void
    ) {
        self.items = items; self.initialId = initialId; self.capabilities = capabilities
        self.urlGeneration = urlGeneration
        self.findItem = findItem; self.resolveURL = resolveURL; self.onShareFile = onShareFile
        self.onClose = onClose; self.onToggleSaved = onToggleSaved; self.onDelete = onDelete; self.onEdit = onEdit; self.onReuse = onReuse
        self._selectedId = State(initialValue: initialId)
        self._lastResolvedGeneration = State(initialValue: urlGeneration)
    }

    private var currentIndex: Int? { items.firstIndex(where: { $0.id == selectedId }) ?? (items.isEmpty ? nil : 0) }
    private var currentItem: MediaLibraryItem? { currentIndex.map { items[$0] } }
    private var sourceItem: MediaLibraryItem? { currentItem?.sourceItemId.flatMap(findItem) }
    private var resolutionKey: MediaViewerResolutionKey {
        MediaViewerResolutionKey.make(
            selectedId: selectedId,
            showingBefore: showingBefore,
            urlGeneration: urlGeneration,
            current: currentItem,
            source: sourceItem
        )
    }
    private var scrimOpacity: Double { ImageLightboxPhysics.scrimOpacity(forVerticalTranslation: gesture.dragDismissOffset) }
    private var chromeOpacity: Double { max(0.0, 1.0 - min(abs(Double(gesture.dragDismissOffset)) / 120.0, 1.0)) }
    private var settleAnimation: Animation? { reduceMotion ? nil : .spring(response: 0.28, dampingFraction: 0.86) }

    public var body: some View {
        ZStack {
            Color.black.opacity(scrimOpacity).ignoresSafeArea()
            VStack(spacing: 0) {
                topBar.opacity(chromeOpacity)
                if sourceItem != nil { beforeAfterToggle.opacity(chromeOpacity) }
                GeometryReader { geometry in
                    stage(viewportSize: geometry.size)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .offset(y: gesture.dragDismissOffset)
                        .mediaDismissPan(isEnabled: !items.isEmpty && !gesture.isZoomed, action: dismissDrag)
                }
                if isInfoPresented, let current = currentItem { infoDrawer(for: current).transition(.opacity) }
                if let current = currentItem { bottomToolbar(for: current).opacity(chromeOpacity) }
            }
        }
        .onChange(of: selectedId) { _, _ in showingBefore = false; gesture.resetAll() }
        .onChange(of: items) { _, next in
            if !next.contains(where: { $0.id == selectedId }), let first = next.first { selectedId = first.id }
        }
        .onChange(of: isPinchGestureActive) { _, active in
            guard !active, gesture.isPinching else { return }
            if gesture.endPinchNeedsReset() { withAnimation(settleAnimation) { gesture.resetZoom() } }
        }
        .onChange(of: isDragGestureActive) { _, active in
            if !active { gesture.endPan() }
        }
        .onDisappear { copyResetTask?.cancel(); shareTask?.cancel() }
        .task(id: resolutionKey) {
            await resolveCurrentItemURLs()
        }
        .accessibilityAction(.escape) { onClose() }
        .problemReports(reporter)
        .sheet(item: $shareFileToPresent) { file in
            MediaStudioShareSheet(file: file)
        }
        .alert(MediaL10n.unableToShare(locale: effectiveLocale), isPresented: $isShareErrorPresented) {
            Button(MediaL10n.ok(locale: effectiveLocale), role: .cancel) {}
        } message: { Text(MediaL10n.pleaseTryAgain(locale: effectiveLocale)) }
        .alert(MediaL10n.deleteMediaTitle(locale: effectiveLocale), isPresented: $isDeleteConfirmPresented) {
            Button(MediaL10n.cancel(locale: effectiveLocale), role: .cancel) {}
            Button(MediaL10n.delete(locale: effectiveLocale), role: .destructive) { if let current = currentItem { confirmDelete(current) } }
        } message: { Text(MediaL10n.deleteMediaMessage(locale: effectiveLocale)) }
    }

    private var topBar: some View {
        HStack {
            viewerButton(label: MediaL10n.close(locale: effectiveLocale), icon: "xmark", action: onClose)
            Spacer(minLength: 8)
            if let current = currentItem {
                viewerButton(label: AppStoreComplianceL10n.report(effectiveLocale), icon: "flag") {
                    let provider = MediaStudioLogic.formatProviderName(current.provider, capabilities: capabilities)
                    Task { await reporter.start(.media(current, provider: provider), locale: effectiveLocale) }
                }
            }
            viewerButton(label: MediaL10n.info(locale: effectiveLocale), icon: "info.circle", selected: isInfoPresented) {
                withAnimation(reduceMotion ? nil : .easeOut(duration: 0.16)) { isInfoPresented.toggle() }
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
    }

    private var beforeAfterToggle: some View {
        HStack(spacing: 8) {
            beforeAfterButton(title: MediaL10n.before(locale: effectiveLocale), selected: showingBefore) { showingBefore = true; gesture.resetZoom() }
            beforeAfterButton(title: MediaL10n.after(locale: effectiveLocale), selected: !showingBefore) { showingBefore = false; gesture.resetZoom() }
        }
        .padding(.bottom, 6)
    }

    private func beforeAfterButton(title: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.subheadline.weight(GoatL10n.fontWeight(for: .medium, locale: effectiveLocale))).foregroundStyle(Color.white)
                .padding(.horizontal, 16).padding(.vertical, 8)
                .background(selected ? Color.white.opacity(0.2) : Color.clear)
                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : [])
    }

    @ViewBuilder
    private func stage(viewportSize: CGSize) -> some View {
        if items.isEmpty {
            Text(MediaL10n.mediaUnavailable(locale: effectiveLocale)).font(.subheadline).foregroundStyle(Color.white)
        } else {
            #if canImport(UIKit) && !os(macOS)
            TabView(selection: $selectedId) {
                ForEach(items) { item in
                    stagePage(item: item, isCurrent: item.id == currentItem?.id, viewportSize: viewportSize)
                        .tag(item.id)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))
            .scrollDisabled(gesture.isZoomed)
            #else
            if let current = currentItem {
                ZStack {
                    stagePage(item: current, isCurrent: true, viewportSize: viewportSize)
                    if items.count > 1 && !gesture.isZoomed { macPagingOverlay }
                }
            }
            #endif
        }
    }

    #if !canImport(UIKit) || os(macOS)
    private var macPagingOverlay: some View {
        let idx = currentIndex ?? 0
        let canPrev = idx > 0
        let canNext = idx + 1 < items.count
        return HStack {
            viewerButton(label: MediaL10n.previousItem(locale: effectiveLocale), icon: "chevron.left") { if canPrev { selectedId = items[idx - 1].id } }
                .disabled(!canPrev).opacity(canPrev ? 0.9 : 0.25).keyboardShortcut(.leftArrow, modifiers: [])
            Spacer()
            viewerButton(label: MediaL10n.nextItem(locale: effectiveLocale), icon: "chevron.right") { if canNext { selectedId = items[idx + 1].id } }
                .disabled(!canNext).opacity(canNext ? 0.9 : 0.25).keyboardShortcut(.rightArrow, modifiers: [])
        }
        .padding(.horizontal, 12)
    }
    #endif

    @ViewBuilder
    private func stagePage(item: MediaLibraryItem, isCurrent: Bool, viewportSize: CGSize) -> some View {
        let shown = (item.id == currentItem?.id && showingBefore) ? (sourceItem ?? item) : item
        if shown.kind == .video {
            videoStage(item: shown, isCurrent: isCurrent)
        } else {
            let fittedSize = shown.previewImageData
                .flatMap { GoatImageCache.imagePixelSize(in: $0) }
                .map { ImageLightboxPhysics.aspectFitSize(imageSize: $0, in: viewportSize) }
            MediaStudioViewerCachedImageView(
                item: shown,
                resolvedURL: resolvedMediaURL(for: shown),
                isResolvingURLs: isResolvingURLs && hasRelativeMediaPath(shown),
                isCurrent: isCurrent
            )
            .scaleEffect(isCurrent ? gesture.zoomScale : ImageLightboxPhysics.minZoomScale)
            .offset(isCurrent ? gesture.panOffset : .zero)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .contentShape(Rectangle())
            .gesture(pinchGesture(viewportSize: viewportSize, fittedSize: fittedSize))
            .simultaneousGesture(
                panGesture(viewportSize: viewportSize, fittedSize: fittedSize),
                including: MediaViewerPan.imagePanMask(isZoomed: gesture.isZoomed)
            )
            .onTapGesture(count: 2) {
                let next = ImageLightboxPhysics.toggledDoubleTapScale(current: gesture.zoomScale)
                withAnimation(settleAnimation) { gesture.setZoom(next) }
            }
        }
    }

    @ViewBuilder
    private func videoStage(item: MediaLibraryItem, isCurrent: Bool) -> some View {
        if let url = resolvedMediaURL(for: item) {
            MediaStudioVideoStageView(url: url, isActive: isCurrent).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if isResolvingURLs && hasRelativeMediaPath(item) {
            ProgressView().tint(Color.white).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if let data = item.previewImageData, GoatImageCache.hasValidImageHeader(in: data) {
            ZStack {
                MediaStudioViewerCachedImageView(
                    item: item,
                    resolvedURL: nil,
                    isResolvingURLs: false,
                    isCurrent: isCurrent
                )
                Image(systemName: "play.circle.fill")
                    .font(.largeTitle).imageScale(.large).foregroundStyle(Color.white.opacity(0.85)).accessibilityHidden(true)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            VStack(spacing: 8) {
                Image(systemName: "film").font(.title2).foregroundStyle(Color.white.opacity(0.6)).accessibilityHidden(true)
                Text(MediaL10n.mediaUnavailable(locale: effectiveLocale)).font(.subheadline).foregroundStyle(Color.white)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func pinchGesture(viewportSize: CGSize, fittedSize: CGSize?) -> some Gesture {
        MagnifyGesture()
            .updating($isPinchGestureActive) { _, active, _ in active = true }
            .onChanged { value in
                gesture.updatePinch(value.magnification, viewportSize: viewportSize, fittedSize: fittedSize)
            }
            .onEnded { _ in
                if gesture.endPinchNeedsReset() { withAnimation(settleAnimation) { gesture.resetZoom() } }
            }
    }

    private func panGesture(viewportSize: CGSize, fittedSize: CGSize?) -> some Gesture {
        DragGesture(minimumDistance: 10)
            .updating($isDragGestureActive) { _, active, _ in active = true }
            .onChanged { value in gesture.updatePan(value.translation, viewportSize: viewportSize, fittedSize: fittedSize) }
            .onEnded { _ in gesture.endPan() }
    }

    private func dismissDrag(_ drag: MediaDismissDrag) {
        switch drag {
        case .changed(let translation):
            gesture.updateDismissDrag(translation)
        case .ended(let translation, let predictedEnd) where gesture.closes(translation: translation, predictedEnd: predictedEnd):
            onClose()
        case .ended, .cancelled:
            withAnimation(settleAnimation) { gesture.dragDismissOffset = 0 }
        }
    }

    private func infoDrawer(for item: MediaLibraryItem) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(item.prompt).font(.subheadline).foregroundStyle(Color.white).lineLimit(6).textSelection(.enabled)
            let metadata = metadataLine(for: item)
            if !metadata.isEmpty { Text(metadata).font(.caption).foregroundStyle(Color.white.opacity(0.7)) }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 16).padding(.vertical, 12)
    }

    private func bottomToolbar(for item: MediaLibraryItem) -> some View {
        HStack(spacing: 0) {
            shareButton(for: item).frame(maxWidth: .infinity)
            viewerButton(label: MediaL10n.favorite(locale: effectiveLocale), icon: item.saved ? "star.fill" : "star", selected: item.saved) {
                onToggleSaved(item)
            }.frame(maxWidth: .infinity)
            if item.kind == .image {
                viewerButton(label: MediaL10n.edit(locale: effectiveLocale), icon: "square.and.pencil") { onEdit(item) }.frame(maxWidth: .infinity)
            }
            viewerButton(label: MediaL10n.reuse(locale: effectiveLocale), icon: "repeat") { onReuse(item) }.frame(maxWidth: .infinity)
            viewerButton(
                label: copied ? MediaL10n.copied(locale: effectiveLocale) : MediaL10n.copy(locale: effectiveLocale),
                icon: copied ? "checkmark" : "doc.on.doc"
            ) {
                copyPrompt(item.prompt)
            }.frame(maxWidth: .infinity)
            viewerButton(label: MediaL10n.delete(locale: effectiveLocale), icon: "trash") { isDeleteConfirmPresented = true }.frame(maxWidth: .infinity)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
    }

    private func shareButton(for item: MediaLibraryItem) -> some View {
        Button {
            startShare(for: item)
        } label: {
            if isPreparingShare {
                ProgressView().tint(Color.white).goatMinTouchTarget()
            } else {
                viewerIcon("square.and.arrow.up")
            }
        }
        .buttonStyle(.plain)
        .disabled(isPreparingShare)
        .accessibilityLabel(MediaL10n.share(locale: effectiveLocale))
    }

    private func startShare(for item: MediaLibraryItem) {
        shareTask?.cancel()
        isPreparingShare = true
        shareTask = Task {
            defer { isPreparingShare = false }
            do {
                let file: MediaDownloadedFile
                if let onShareFile {
                    file = try await onShareFile(item)
                } else if let data = item.previewImageData, !data.isEmpty {
                    let name = item.fileName.isEmpty ? "\(item.id).png" : item.fileName
                    let mime = item.mimeType ?? "image/png"
                    file = try await Task.detached(priority: .userInitiated) {
                        let dir = FileManager.default.temporaryDirectory
                            .appendingPathComponent("goat-media-share", isDirectory: true)
                        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                        let dest = dir.appendingPathComponent(name)
                        try data.write(to: dest, options: .atomic)
                        return MediaDownloadedFile(localFileURL: dest, fileName: name, mimeType: mime)
                    }.value
                } else {
                    throw MediaStudioClientError.invalidInput(reason: MediaL10n.mediaUnavailable())
                }
                guard !Task.isCancelled, file.localFileURL.isFileURL else {
                    if !Task.isCancelled { isShareErrorPresented = true }
                    return
                }
                shareFileToPresent = file
            } catch {
                if !Task.isCancelled { isShareErrorPresented = true }
            }
        }
    }

    private func viewerButton(label: String, icon: String, selected: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) { viewerIcon(icon) }
            .buttonStyle(.plain).accessibilityLabel(label).accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func viewerIcon(_ systemName: String) -> some View {
        Image(systemName: systemName).font(.title3.weight(.medium)).foregroundStyle(Color.white).goatMinTouchTarget()
    }

    private func metadataLine(for item: MediaLibraryItem) -> String {
        var parts: [String] = []
        let modelLabel = MediaStudioLogic.formatMediaModelLabel(provider: item.provider, modelId: item.model, capabilities: capabilities)
        if !modelLabel.isEmpty { parts.append(modelLabel) }
        if let ratio = item.aspectRatio, !ratio.isEmpty {
            parts.append(MediaL10n.ratioDescriptor(ratio, locale: effectiveLocale).map { "\(ratio) · \($0)" } ?? ratio)
        }
        if let w = item.width, let h = item.height, w > 0, h > 0 { parts.append("\(w) × \(h)") }
        parts.append(Date(timeIntervalSince1970: Double(item.createdAtMs) / 1000).formatted(date: .numeric, time: .omitted))
        return parts.joined(separator: " · ")
    }

    private func copyPrompt(_ prompt: String) {
        #if canImport(UIKit) && !os(macOS)
        UIPasteboard.general.string = prompt
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(prompt, forType: .string)
        #endif
        copied = true
        copyResetTask?.cancel()
        copyResetTask = Task {
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            guard !Task.isCancelled else { return }
            copied = false
        }
    }

    private func confirmDelete(_ target: MediaLibraryItem) {
        onDelete(target)
        showingBefore = false
        gesture.resetZoom()
        onClose()
    }

    private func resolvedMediaURL(for item: MediaLibraryItem) -> URL? {
        if let raw = item.url {
            if let cached = resolvedURLs[raw], isAllowedScheme(cached) { return cached }
            if let direct = validURL(raw) { return direct }
        }
        if let thumb = item.thumbUrl {
            if let cached = resolvedURLs[thumb], isAllowedScheme(cached) { return cached }
            if let direct = validURL(thumb) { return direct }
        }
        return nil
    }

    private func hasRelativeMediaPath(_ item: MediaLibraryItem) -> Bool {
        (item.url?.hasPrefix("/") == true) || (item.thumbUrl?.hasPrefix("/") == true)
    }

    private func resolveCurrentItemURLs() async {
        let forceRefresh = urlGeneration != lastResolvedGeneration
        var candidates: [String] = []
        for path in [currentItem?.url, currentItem?.thumbUrl, sourceItem?.url, sourceItem?.thumbUrl].compactMap({ $0 }) {
            if path.hasPrefix("/") && !candidates.contains(path) { candidates.append(path) }
        }
        if forceRefresh {
            let activeSet = Set(candidates)
            resolvedURLs = resolvedURLs.filter { activeSet.contains($0.key) }
        }
        guard let resolveURL else {
            if forceRefresh { lastResolvedGeneration = urlGeneration }
            return
        }
        let toResolve = forceRefresh ? candidates : candidates.filter { resolvedURLs[$0] == nil }
        guard !toResolve.isEmpty else {
            if forceRefresh { lastResolvedGeneration = urlGeneration }
            return
        }
        isResolvingURLs = true
        defer { isResolvingURLs = false }
        for path in toResolve {
            guard !Task.isCancelled else { return }
            if let resolved = await resolveURL(path), isAllowedScheme(resolved) {
                resolvedURLs[path] = resolved
            } else if forceRefresh {
                resolvedURLs.removeValue(forKey: path)
            }
        }
        if forceRefresh { lastResolvedGeneration = urlGeneration }
    }

    private func isAllowedScheme(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased() else { return false }
        return scheme == "https" || scheme == "http" || scheme == "file"
    }

    private func validURL(_ raw: String?) -> URL? {
        guard let raw, let url = URL(string: raw), isAllowedScheme(url) else { return nil }
        return url
    }
}

/// Shared disk-cached URLSession + `GoatImageCache.shared` image renderer for `MediaStudioViewer`.
private struct MediaStudioViewerCachedImageView: View {
    @Environment(\.locale) private var locale
    let item: MediaLibraryItem
    let resolvedURL: URL?
    let isResolvingURLs: Bool
    let isCurrent: Bool

    @State private var decoded: GoatCachedImage?
    @State private var decodedKey: String?
    @State private var failedKey: String?
    @State private var reloadNonce = 0

    private static let diskCachedSession: URLSession = {
        let config = URLSessionConfiguration.default
        let cacheDir = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
            .appendingPathComponent("goat-media-studio-urlcache", isDirectory: true)
        config.urlCache = URLCache(
            memoryCapacity: 16 * 1024 * 1024,
            diskCapacity: 64 * 1024 * 1024,
            directory: cacheDir
        )
        config.requestCachePolicy = .returnCacheDataElseLoad
        return URLSession(configuration: config)
    }()

    private var cacheKey: String? {
        if let data = item.previewImageData, !data.isEmpty {
            return GoatImageCache.dataCacheKey(for: data, maxPixelDimension: nil)
        }
        if let resolvedURL {
            return GoatImageCache.urlCacheKey(for: resolvedURL, maxPixelDimension: nil)
        }
        return nil
    }

    var body: some View {
        let key = cacheKey
        let taskID = "\(key ?? "")#\(reloadNonce)"
        let resolved = key.flatMap { k in
            (decodedKey == k ? decoded : nil) ?? GoatImageCache.shared.cachedImage(forKey: k)
        }
        Group {
            if let resolved {
                resolved.swiftUIImage
                    .resizable()
                    .scaledToFit()
            } else if let key, failedKey == key {
                Text(MediaL10n.mediaUnavailable(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))).font(.subheadline).foregroundStyle(Color.white)
            } else if key != nil || isResolvingURLs {
                ProgressView().tint(Color.white)
            } else {
                Text(MediaL10n.mediaUnavailable(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))).font(.subheadline).foregroundStyle(Color.white)
            }
        }
        .task(id: taskID) {
            guard let key else { return }
            if let hit = GoatImageCache.shared.cachedImage(forKey: key) {
                decodedKey = key
                decoded = hit
                failedKey = nil
                return
            }
            let loaded: GoatCachedImage?
            if let data = item.previewImageData, !data.isEmpty {
                loaded = await GoatImageCache.shared.decode(data: data, key: key, maxPixelDimension: nil)
            } else if let resolvedURL {
                loaded = await GoatImageCache.shared.load(
                    url: resolvedURL,
                    key: key,
                    maxPixelDimension: nil,
                    session: Self.diskCachedSession
                )
            } else {
                loaded = nil
            }
            guard !Task.isCancelled else { return }
            if let loaded {
                decodedKey = key
                decoded = loaded
                failedKey = nil
            } else {
                failedKey = key
            }
        }
        .onChange(of: isCurrent) { _, active in
            if !active {
                decoded = nil
                decodedKey = nil
            } else if let key = cacheKey,
                      decodedKey != key,
                      GoatImageCache.shared.cachedImage(forKey: key) == nil {
                // Re-trigger `.task(id:)` when swiping back to a page whose cache entry was evicted.
                reloadNonce &+= 1
            }
        }
        .onDisappear {
            decoded = nil
            decodedKey = nil
        }
    }
}
