import AVKit
import SwiftUI
#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

/// Resolution cache/task key for `MediaStudioViewer`, keyed on the active item/source URL values and refresh generation.
public struct MediaViewerResolutionKey: Hashable, Sendable {
    public let selectedId: String
    public let showingBefore: Bool
    public let urlGeneration: UInt64
    public let currentUrl: String?
    public let currentThumbUrl: String?
    public let sourceUrl: String?
    public let sourceThumbUrl: String?

    public init(
        selectedId: String,
        showingBefore: Bool,
        urlGeneration: UInt64,
        currentUrl: String?,
        currentThumbUrl: String?,
        sourceUrl: String?,
        sourceThumbUrl: String?
    ) {
        self.selectedId = selectedId
        self.showingBefore = showingBefore
        self.urlGeneration = urlGeneration
        self.currentUrl = currentUrl
        self.currentThumbUrl = currentThumbUrl
        self.sourceUrl = sourceUrl
        self.sourceThumbUrl = sourceThumbUrl
    }

    public static func make(
        selectedId: String,
        showingBefore: Bool,
        urlGeneration: UInt64,
        current: MediaLibraryItem?,
        source: MediaLibraryItem?
    ) -> MediaViewerResolutionKey {
        MediaViewerResolutionKey(
            selectedId: selectedId,
            showingBefore: showingBefore,
            urlGeneration: urlGeneration,
            currentUrl: current?.url,
            currentThumbUrl: current?.thumbUrl,
            sourceUrl: source?.url,
            sourceThumbUrl: source?.thumbUrl
        )
    }
}

struct ViewerGestureState {
    enum DragOutcome { case none, dismiss, snapBack }

    var zoomScale: CGFloat = ImageLightboxPhysics.minZoomScale
    var panOffset: CGSize = .zero
    var dragDismissOffset: CGFloat = 0
    var baseScale: CGFloat = ImageLightboxPhysics.minZoomScale
    var basePan: CGSize = .zero
    var isPinching = false, isPanning = false, isVerticalDismissDragging = false, isHorizontalPagingDrag = false

    var isZoomed: Bool { zoomScale > ImageLightboxPhysics.minZoomScale + ImageLightboxPhysics.zoomResetEpsilon }

    mutating func resetZoom() { setZoom(ImageLightboxPhysics.minZoomScale) }
    mutating func resetAll() { resetZoom(); dragDismissOffset = 0 }
    mutating func setZoom(_ scale: CGFloat) { zoomScale = scale; panOffset = .zero; baseScale = scale; basePan = .zero }

    mutating func updatePinch(_ magnification: CGFloat, viewportSize: CGSize, fittedSize: CGSize?) {
        if !isPinching { isPinching = true; baseScale = zoomScale }
        zoomScale = ImageLightboxPhysics.clampedZoomScale(baseScale * magnification)
        panOffset = ImageLightboxPhysics.clampedPanOffset(panOffset, zoomScale: zoomScale, viewportSize: viewportSize, fittedContentSize: fittedSize)
    }

    mutating func endPinchNeedsReset() -> Bool {
        isPinching = false; baseScale = zoomScale; basePan = panOffset
        return !isZoomed
    }

    mutating func updateDrag(_ translation: CGSize, allowPan: Bool, viewportSize: CGSize, fittedSize: CGSize?) {
        if allowPan && isZoomed {
            if isVerticalDismissDragging { isVerticalDismissDragging = false; dragDismissOffset = 0 }
            isHorizontalPagingDrag = false
            if !isPanning { isPanning = true; basePan = panOffset }
            let proposed = CGSize(width: basePan.width + translation.width, height: basePan.height + translation.height)
            panOffset = ImageLightboxPhysics.clampedPanOffset(proposed, zoomScale: zoomScale, viewportSize: viewportSize, fittedContentSize: fittedSize)
        } else if !isHorizontalPagingDrag {
            if !isVerticalDismissDragging {
                if abs(translation.height) > abs(translation.width) { isVerticalDismissDragging = true }
                else { isHorizontalPagingDrag = true; return }
            }
            dragDismissOffset = ImageLightboxPhysics.rubberBandTranslation(rawTranslation: translation.height)
        }
    }

    mutating func endDrag(translation: CGFloat, predictedEnd: CGFloat) -> DragOutcome {
        isHorizontalPagingDrag = false
        if isPanning { isPanning = false; basePan = panOffset; return .none }
        guard isVerticalDismissDragging else { return .none }
        isVerticalDismissDragging = false
        return ImageLightboxPhysics.shouldDismiss(verticalTranslation: translation, predictedEndTranslation: predictedEnd, zoomScale: zoomScale) ? .dismiss : .snapBack
    }
}

struct MediaStudioVideoStageView: View {
    let url: URL
    let isActive: Bool
    @State private var player: AVPlayer?

    var body: some View {
        VideoPlayer(player: player)
            .onAppear { loadIfNeeded(url: url) }
            .onChange(of: url) { _, next in player?.pause(); player = nil; loadIfNeeded(url: next) }
            .onChange(of: isActive) { _, active in
                if active { player?.play() } else { player?.pause() }
            }
            .onDisappear { player?.pause() }
    }

    private func loadIfNeeded(url: URL) {
        if player == nil { player = AVPlayer(url: url) }
        if isActive { player?.play() }
    }
}

struct MediaStudioShareSheet: View {
    let file: MediaDownloadedFile
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        #if canImport(UIKit) && !os(macOS)
        MediaStudioActivitySheet(fileURL: file.localFileURL)
            .ignoresSafeArea()
        #else
        VStack(spacing: 16) {
            Text(file.fileName).font(.headline)
            ShareLink(item: file.localFileURL, preview: SharePreview(file.fileName)) {
                Label(MediaL10n.share(locale: effectiveLocale), systemImage: "square.and.arrow.up")
            }
            Button(MediaL10n.done(locale: effectiveLocale)) { dismiss() }
        }
        .padding(24)
        #endif
    }
}

#if canImport(UIKit) && !os(macOS)
private struct MediaStudioActivitySheet: UIViewControllerRepresentable {
    let fileURL: URL

    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: [fileURL], applicationActivities: nil)
    }

    func updateUIViewController(_ uiViewController: UIActivityViewController, context: Context) {}
}
#endif
