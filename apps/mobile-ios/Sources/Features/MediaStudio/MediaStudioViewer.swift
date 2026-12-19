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
            guard !active else { return }
            if gesture.isVerticalDismissDragging {
                gesture.isVerticalDismissDragging = false
                withAnimation(settleAnimation) { gesture.dragDismissOffset = 0 }
            }
            gesture.isHorizontalPagingDrag = false
            if gesture.isPanning { gesture.isPanning = false; gesture.basePan = gesture.panOffset }
        }
        .onDisappear { copyResetTask?.cancel(); shareTask?.cancel() }
        .task(id: resolutionKey) {
            await resolveCurrentItemURLs()
        }
        .accessibilityAction(.escape) { onClose() }
        .sheet(item: $shareFileToPresent) { file in
            MediaStudioShareSheet(file: file)
        }
        .alert("Unable to share", isPresented: $isShareErrorPresented) {
            Button("OK", role: .cancel) {}
        } message: { Text("Please try again.") }
        .alert("Delete media?", isPresented: $isDeleteConfirmPresented) {
            Button("Cancel", role: .cancel) {}
            Button("Delete", role: .destructive) { if let current = currentItem { confirmDelete(current) } }
        } message: { Text("This cannot be undone.") }
    }

    private var topBar: some View {
        HStack {
            viewerButton(label: "Close", icon: "xmark", action: onClose)
            Spacer(minLength: 8)
            viewerButton(label: "Info", icon: "info.circle", selected: isInfoPresented) {
                withAnimation(reduceMotion ? nil : .easeOut(duration: 0.16)) { isInfoPresented.toggle() }
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
    }

    private var beforeAfterToggle: some View {
        HStack(spacing: 8) {
            beforeAfterButton(title: "Before", selected: showingBefore) { showingBefore = true; gesture.resetZoom() }
            beforeAfterButton(title: "After", selected: !showingBefore) { showingBefore = false; gesture.resetZoom() }
        }
        .padding(.bottom, 6)
    }

    private func beforeAfterButton(title: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 14, weight: .medium)).foregroundStyle(Color.white)
                .padding(.horizontal, 16).padding(.vertical, 8)
                .background(selected ? Color.white.opacity(0.2) : Color.clear)
                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : [])
    }

    @ViewBuilder
    private func stage(viewportSize: CGSize) -> some View {
        if items.isEmpty {
            Text("Media unavailable").font(.system(size: 14)).foregroundStyle(Color.white)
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
            viewerButton(label: "Previous item", icon: "chevron.left") { if canPrev { selectedId = items[idx - 1].id } }
                .disabled(!canPrev).opacity(canPrev ? 0.9 : 0.25).keyboardShortcut(.leftArrow, modifiers: [])
            Spacer()
            viewerButton(label: "Next item", icon: "chevron.right") { if canNext { selectedId = items[idx + 1].id } }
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
                .simultaneousGesture(dragGesture(allowPan: false, viewportSize: viewportSize, fittedSize: nil))
        } else {
            let fittedSize = shown.previewImageData
                .flatMap { decodedImageAndSize(from: $0)?.1 }
                .map { ImageLightboxPhysics.aspectFitSize(imageSize: $0, in: viewportSize) }
            imageContent(for: shown)
                .scaleEffect(isCurrent ? gesture.zoomScale : ImageLightboxPhysics.minZoomScale)
                .offset(isCurrent ? gesture.panOffset : .zero)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .contentShape(Rectangle())
                .gesture(pinchGesture(viewportSize: viewportSize, fittedSize: fittedSize))
                .simultaneousGesture(dragGesture(allowPan: true, viewportSize: viewportSize, fittedSize: fittedSize))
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
        } else if let data = item.previewImageData, let (img, _) = decodedImageAndSize(from: data) {
            ZStack {
                img.resizable().scaledToFit()
                Image(systemName: "play.circle.fill")
                    .font(.system(size: 48)).foregroundStyle(Color.white.opacity(0.85)).accessibilityHidden(true)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            VStack(spacing: 8) {
                Image(systemName: "film").font(.system(size: 26)).foregroundStyle(Color.white.opacity(0.6)).accessibilityHidden(true)
                Text("Media unavailable").font(.system(size: 14)).foregroundStyle(Color.white)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    @ViewBuilder
    private func imageContent(for item: MediaLibraryItem) -> some View {
        if let data = item.previewImageData, let (decoded, _) = decodedImageAndSize(from: data) {
            decoded.resizable().scaledToFit()
        } else if let url = resolvedMediaURL(for: item) {
            if url.isFileURL, let data = try? Data(contentsOf: url), let (decoded, _) = decodedImageAndSize(from: data) {
                decoded.resizable().scaledToFit()
            } else {
                AsyncImage(url: url) { phase in
                    switch phase {
                    case .empty: ProgressView().tint(Color.white)
                    case .success(let image): image.resizable().scaledToFit()
                    case .failure: Text("Media unavailable").font(.system(size: 14)).foregroundStyle(Color.white)
                    @unknown default: EmptyView()
                    }
                }
                .id(url)
            }
        } else if isResolvingURLs && hasRelativeMediaPath(item) {
            ProgressView().tint(Color.white)
        } else {
            Text("Media unavailable").font(.system(size: 14)).foregroundStyle(Color.white)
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

    private func dragGesture(allowPan: Bool, viewportSize: CGSize, fittedSize: CGSize?) -> some Gesture {
        DragGesture(minimumDistance: 10)
            .updating($isDragGestureActive) { _, active, _ in active = true }
            .onChanged { value in
                gesture.updateDrag(value.translation, allowPan: allowPan, viewportSize: viewportSize, fittedSize: fittedSize)
            }
            .onEnded { value in
                switch gesture.endDrag(translation: value.translation.height, predictedEnd: value.predictedEndTranslation.height) {
                case .dismiss: onClose()
                case .snapBack: withAnimation(settleAnimation) { gesture.dragDismissOffset = 0 }
                case .none: break
                }
            }
    }

    private func infoDrawer(for item: MediaLibraryItem) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(item.prompt).font(.system(size: 14)).foregroundStyle(Color.white).lineLimit(6).textSelection(.enabled)
            let metadata = metadataLine(for: item)
            if !metadata.isEmpty { Text(metadata).font(.system(size: 12)).foregroundStyle(Color.white.opacity(0.7)) }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 16).padding(.vertical, 12)
    }

    private func bottomToolbar(for item: MediaLibraryItem) -> some View {
        HStack(spacing: 0) {
            shareButton(for: item).frame(maxWidth: .infinity)
            viewerButton(label: "Favorite", icon: item.saved ? "star.fill" : "star", selected: item.saved) {
                onToggleSaved(item)
            }.frame(maxWidth: .infinity)
            if item.kind == .image {
                viewerButton(label: "Edit", icon: "square.and.pencil") { onEdit(item) }.frame(maxWidth: .infinity)
            }
            viewerButton(label: "Reuse", icon: "repeat") { onReuse(item) }.frame(maxWidth: .infinity)
            viewerButton(label: copied ? "Copied" : "Copy", icon: copied ? "checkmark" : "doc.on.doc") {
                copyPrompt(item.prompt)
            }.frame(maxWidth: .infinity)
            viewerButton(label: "Delete", icon: "trash") { isDeleteConfirmPresented = true }.frame(maxWidth: .infinity)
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
        .accessibilityLabel("Share")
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
                    let dir = FileManager.default.temporaryDirectory
                        .appendingPathComponent("goat-media-share", isDirectory: true)
                    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                    let name = item.fileName.isEmpty ? "\(item.id).png" : item.fileName
                    let dest = dir.appendingPathComponent(name)
                    try data.write(to: dest, options: .atomic)
                    file = MediaDownloadedFile(localFileURL: dest, fileName: name, mimeType: item.mimeType ?? "image/png")
                } else {
                    throw MediaStudioClientError.invalidInput(reason: "Media unavailable")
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
        Image(systemName: systemName).font(.system(size: 20, weight: .medium)).foregroundStyle(Color.white).goatMinTouchTarget()
    }

    private func metadataLine(for item: MediaLibraryItem) -> String {
        var parts: [String] = []
        let modelLabel = MediaStudioLogic.formatMediaModelLabel(provider: item.provider, modelId: item.model, capabilities: capabilities)
        if !modelLabel.isEmpty { parts.append(modelLabel) }
        if let ratio = item.aspectRatio, !ratio.isEmpty {
            parts.append(MediaStudioLogic.formatRatioDescriptor(ratio).map { "\(ratio) · \($0)" } ?? ratio)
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
        let index = items.firstIndex(where: { $0.id == target.id })
        let nextItem = index.flatMap { idx in idx + 1 < items.count ? items[idx + 1] : (idx > 0 ? items[idx - 1] : nil) }
        onDelete(target)
        showingBefore = false
        gesture.resetZoom()
        if let nextItem { selectedId = nextItem.id } else { onClose() }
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

    private func decodedImageAndSize(from data: Data) -> (Image, CGSize)? {
        #if canImport(UIKit) && !os(macOS)
        guard let uiImage = UIImage(data: data), uiImage.size.width > 0, uiImage.size.height > 0 else { return nil }
        return (Image(uiImage: uiImage), uiImage.size)
        #elseif canImport(AppKit)
        guard let nsImage = NSImage(data: data), nsImage.size.width > 0, nsImage.size.height > 0 else { return nil }
        return (Image(nsImage: nsImage), nsImage.size)
        #else
        return nil
        #endif
    }
}
