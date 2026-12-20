import Foundation
import SwiftUI
import UniformTypeIdentifiers
#if canImport(UIKit) && !os(macOS)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Immutable media descriptor displayed inside `GoatMediaViewer` / `ImageLightboxView`.
public struct LightboxMediaItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String?
    public let accessibilityDescription: String
    public let imageURL: URL?
    public let imageData: Data?
    public let shareURL: URL?

    public init(
        id: String,
        title: String? = nil,
        accessibilityDescription: String,
        imageURL: URL? = nil,
        imageData: Data? = nil,
        shareURL: URL? = nil
    ) {
        self.id = id
        self.title = title
        self.accessibilityDescription = accessibilityDescription
        self.imageURL = imageURL
        self.imageData = imageData
        self.shareURL = shareURL
    }

    /// Explicit shareable URL used by the single-bar top chrome Share action.
    /// Never falls back to raw `imageURL` (which may carry pre-signed or authenticated tokens).
    public var effectiveShareURL: URL? {
        guard let shareURL,
              let scheme = shareURL.scheme?.lowercased(),
              scheme == "https" || scheme == "file" else {
            return nil
        }
        return shareURL
    }
}

/// Pure, deterministic zoom, pan, rubber-band, and index-clamping physics for `GoatMediaViewer`.
public enum ImageLightboxPhysics {
    public static let minZoomScale: CGFloat = 1.0
    public static let maxZoomScale: CGFloat = 4.0
    public static let doubleTapZoomScale: CGFloat = 2.5
    public static let zoomResetEpsilon: CGFloat = 0.01
    public static let dismissDragThreshold: CGFloat = 120.0
    public static let dismissVelocityThreshold: CGFloat = 160.0
    public static let maxRubberBandTravel: CGFloat = 320.0

    /// Clamps any magnification factor to `1.0...4.0`, safely resetting non-finite values to `1.0`.
    public static func clampedZoomScale(_ rawScale: CGFloat) -> CGFloat {
        guard rawScale.isFinite else { return minZoomScale }
        return min(max(rawScale, minZoomScale), maxZoomScale)
    }

    /// Toggles double-tap zoom between `1.0x` and `2.5x` (any zoomed value returns cleanly to `1.0x`).
    public static func toggledDoubleTapScale(current: CGFloat) -> CGFloat {
        let clamped = clampedZoomScale(current)
        if clamped > minZoomScale + zoomResetEpsilon {
            return minZoomScale
        }
        return doubleTapZoomScale
    }

    /// Smooth monotonic rubber-band resistance for vertical drag-to-dismiss (`0` at `0`, strictly bounded).
    public static func rubberBandTranslation(
        rawTranslation: CGFloat,
        maxTravel: CGFloat = maxRubberBandTravel
    ) -> CGFloat {
        guard rawTranslation.isFinite, maxTravel > 0 else { return 0 }
        let magnitude = abs(rawTranslation)
        guard magnitude > 0 else { return 0 }
        let resisted = (magnitude * maxTravel) / (magnitude + maxTravel)
        return rawTranslation < 0 ? -resisted : resisted
    }

    /// Returns `true` when releasing a vertical drag should dismiss the lightbox.
    /// Always returns `false` while zoomed in so panning takes priority over dismissal.
    public static func shouldDismiss(
        verticalTranslation: CGFloat,
        predictedEndTranslation: CGFloat = 0,
        zoomScale: CGFloat
    ) -> Bool {
        guard clampedZoomScale(zoomScale) <= minZoomScale + zoomResetEpsilon else {
            return false
        }
        let currentDistance = verticalTranslation.isFinite ? abs(verticalTranslation) : 0
        let predictedDistance = predictedEndTranslation.isFinite ? abs(predictedEndTranslation) : 0
        return currentDistance >= dismissDragThreshold || predictedDistance >= dismissVelocityThreshold
    }

    /// Computes matte obsidian scrim opacity (`0.25...1.0`) proportional to vertical drag distance.
    public static func scrimOpacity(forVerticalTranslation translation: CGFloat) -> Double {
        guard translation.isFinite else { return 1.0 }
        let progress = min(abs(Double(translation)) / 300.0, 1.0)
        return max(0.25, 1.0 - (0.75 * progress))
    }

    /// Clamps a page index cleanly into `0..<count` (or `0` when empty).
    public static func clampedIndex(_ index: Int, count: Int) -> Int {
        guard count > 0 else { return 0 }
        return min(max(0, index), count - 1)
    }

    /// Clamps pan offset to the zoomed fitted-content bounds within `viewportSize`.
    /// When `fittedContentSize` is omitted, falls back to `viewportSize`.
    public static func clampedPanOffset(
        _ rawOffset: CGSize,
        zoomScale: CGFloat,
        viewportSize: CGSize,
        fittedContentSize: CGSize? = nil
    ) -> CGSize {
        let scale = clampedZoomScale(zoomScale)
        guard scale > minZoomScale + zoomResetEpsilon,
              viewportSize.width > 0,
              viewportSize.height > 0,
              rawOffset.width.isFinite,
              rawOffset.height.isFinite else {
            return .zero
        }
        let content = fittedContentSize ?? viewportSize
        let scaledWidth = max(0, content.width) * scale
        let scaledHeight = max(0, content.height) * scale
        let maxX = max(0, (scaledWidth - viewportSize.width) * 0.5)
        let maxY = max(0, (scaledHeight - viewportSize.height) * 0.5)
        return CGSize(
            width: min(max(rawOffset.width, -maxX), maxX),
            height: min(max(rawOffset.height, -maxY), maxY)
        )
    }

    /// Computes aspect-fit dimensions of an image inside `viewportSize`.
    public static func aspectFitSize(imageSize: CGSize, in viewportSize: CGSize) -> CGSize {
        guard imageSize.width > 0, imageSize.height > 0,
              viewportSize.width > 0, viewportSize.height > 0 else {
            return viewportSize
        }
        let ratio = min(viewportSize.width / imageSize.width, viewportSize.height / imageSize.height)
        return CGSize(width: imageSize.width * ratio, height: imageSize.height * ratio)
    }
}

/// Pure, testable state machine for multi-image lightbox paging, zoom, pan, and vertical dismissal.
public struct ImageLightboxState: Sendable, Equatable {
    public private(set) var items: [LightboxMediaItem]
    public private(set) var currentIndex: Int
    public private(set) var zoomScale: CGFloat
    public private(set) var panOffset: CGSize
    public private(set) var dragDismissOffset: CGFloat
    public var isChromeVisible: Bool

    public init(
        items: [LightboxMediaItem],
        initialIndex: Int = 0,
        isChromeVisible: Bool = true
    ) {
        self.items = items
        self.currentIndex = ImageLightboxPhysics.clampedIndex(initialIndex, count: items.count)
        self.zoomScale = ImageLightboxPhysics.minZoomScale
        self.panOffset = .zero
        self.dragDismissOffset = 0
        self.isChromeVisible = isChromeVisible
    }

    public var currentItem: LightboxMediaItem? {
        guard items.indices.contains(currentIndex) else { return nil }
        return items[currentIndex]
    }

    public var isZoomed: Bool {
        zoomScale > ImageLightboxPhysics.minZoomScale + ImageLightboxPhysics.zoomResetEpsilon
    }

    public var scrimOpacity: Double {
        ImageLightboxPhysics.scrimOpacity(forVerticalTranslation: dragDismissOffset)
    }

    /// Silent (`nil`) when displaying a single item (`PHIL-02` Default Is Silent).
    public var pagingLabel: String? {
        guard items.count > 1 else { return nil }
        return "\(currentIndex + 1) / \(items.count)"
    }

    public var canStepPrevious: Bool {
        currentIndex > 0
    }

    public var canStepNext: Bool {
        currentIndex + 1 < items.count
    }

    public mutating func selectIndex(_ index: Int) {
        let clamped = ImageLightboxPhysics.clampedIndex(index, count: items.count)
        guard clamped != currentIndex else { return }
        currentIndex = clamped
        resetZoom()
        dragDismissOffset = 0
    }

    public mutating func stepNext() {
        selectIndex(currentIndex + 1)
    }

    public mutating func stepPrevious() {
        selectIndex(currentIndex - 1)
    }

    /// Applies pinch magnification and re-clamps `panOffset` to the new zoom scale when `viewportSize` is known.
    public mutating func applyMagnification(
        _ magnification: CGFloat,
        baseScale: CGFloat,
        viewportSize: CGSize? = nil,
        fittedContentSize: CGSize? = nil
    ) {
        guard magnification.isFinite, baseScale.isFinite else {
            resetZoom()
            return
        }
        let next = ImageLightboxPhysics.clampedZoomScale(baseScale * magnification)
        zoomScale = next
        if !isZoomed {
            panOffset = .zero
        } else if let viewportSize {
            panOffset = ImageLightboxPhysics.clampedPanOffset(
                panOffset,
                zoomScale: next,
                viewportSize: viewportSize,
                fittedContentSize: fittedContentSize
            )
        }
        dragDismissOffset = 0
    }

    public mutating func toggleDoubleTapZoom() {
        zoomScale = ImageLightboxPhysics.toggledDoubleTapScale(current: zoomScale)
        if !isZoomed {
            panOffset = .zero
        }
        dragDismissOffset = 0
    }

    public mutating func resetZoom() {
        zoomScale = ImageLightboxPhysics.minZoomScale
        panOffset = .zero
    }

    public mutating func updatePan(
        translation: CGSize,
        baseOffset: CGSize,
        viewportSize: CGSize,
        fittedContentSize: CGSize? = nil
    ) {
        guard isZoomed else {
            panOffset = .zero
            return
        }
        let proposed = CGSize(
            width: baseOffset.width + translation.width,
            height: baseOffset.height + translation.height
        )
        panOffset = ImageLightboxPhysics.clampedPanOffset(
            proposed,
            zoomScale: zoomScale,
            viewportSize: viewportSize,
            fittedContentSize: fittedContentSize
        )
    }

    public mutating func updateVerticalDrag(_ rawTranslation: CGFloat) {
        guard !isZoomed else {
            dragDismissOffset = 0
            return
        }
        dragDismissOffset = ImageLightboxPhysics.rubberBandTranslation(rawTranslation: rawTranslation)
    }

    @discardableResult
    public mutating func finishVerticalDrag(_ rawTranslation: CGFloat, predictedEnd: CGFloat = 0) -> Bool {
        let dismiss = ImageLightboxPhysics.shouldDismiss(
            verticalTranslation: rawTranslation,
            predictedEndTranslation: predictedEnd,
            zoomScale: zoomScale
        )
        if !dismiss {
            dragDismissOffset = 0
        }
        return dismiss
    }

    public mutating func replaceItems(_ nextItems: [LightboxMediaItem]) {
        items = nextItems
        currentIndex = ImageLightboxPhysics.clampedIndex(currentIndex, count: nextItems.count)
        resetZoom()
        dragDismissOffset = 0
    }
}

/// Fullscreen matte obsidian scrim media lightbox (`PHIL-01..07`, `INV-01..10`).
///
/// Features pinch-to-zoom (`1x...4x`), double-tap zoom toggle, vertical drag-to-dismiss with rubber-band
/// resistance, quiet multi-image paging (`1 / N` hidden for single image), minimalist single-bar top chrome
/// (Close + Share), `>= 44pt` hit targets, and full VoiceOver actions.
public struct GoatMediaViewer: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private let obsidian = GoatColorPalette.dark

    public let items: [LightboxMediaItem]
    public let onDismiss: () -> Void
    public let onShare: ((LightboxMediaItem) -> Void)?

    @State private var state: ImageLightboxState
    @State private var gestureBaseScale: CGFloat = ImageLightboxPhysics.minZoomScale
    @State private var gestureBasePan: CGSize = .zero
    @State private var isPinching: Bool = false
    @State private var isPanning: Bool = false
    @State private var isVerticalDismissDragging: Bool = false
    @State private var isHorizontalPagingDrag: Bool = false
    @GestureState private var isPinchGestureActive: Bool = false
    @GestureState private var isDragGestureActive: Bool = false
    @State private var activeFittedContentSize: CGSize?

    public init(
        items: [LightboxMediaItem],
        initialIndex: Int = 0,
        onDismiss: @escaping () -> Void,
        onShare: ((LightboxMediaItem) -> Void)? = nil
    ) {
        self.items = items
        self._state = State(initialValue: ImageLightboxState(items: items, initialIndex: initialIndex))
        self.onDismiss = onDismiss
        self.onShare = onShare
    }

    private var settleAnimation: Animation? {
        reduceMotion ? nil : .spring(response: 0.28, dampingFraction: 0.86)
    }

    public var body: some View {
        GeometryReader { geometry in
            ZStack {
                obsidian.screen.color
                    .opacity(state.scrimOpacity)
                    .ignoresSafeArea()

                mediaStage(viewportSize: geometry.size)

                if state.isChromeVisible {
                    VStack(spacing: 0) {
                        topChromeBar
                        Spacer(minLength: 0)
                    }
                    .transition(.opacity)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .onChange(of: items) { _, next in
            state.replaceItems(next)
            activeFittedContentSize = nil
        }
        .onChange(of: state.currentIndex) { _, _ in
            activeFittedContentSize = nil
        }
        .onChange(of: isPinchGestureActive) { _, active in
            if !active && isPinching {
                isPinching = false
                gestureBaseScale = state.zoomScale
                if !state.isZoomed {
                    withAnimation(settleAnimation) {
                        state.resetZoom()
                    }
                }
            }
        }
        .onChange(of: isDragGestureActive) { _, active in
            if !active && isVerticalDismissDragging {
                isVerticalDismissDragging = false
                withAnimation(settleAnimation) {
                    state.updateVerticalDrag(0)
                }
            }
            if !active && isHorizontalPagingDrag {
                isHorizontalPagingDrag = false
            }
            if !active && isPanning {
                isPanning = false
                gestureBasePan = state.panOffset
            }
        }
        .accessibilityAction(.escape) {
            onDismiss()
        }
    }

    // MARK: - Minimalist Single-Bar Top Chrome

    private var topChromeBar: some View {
        HStack(spacing: 12) {
            Button(action: onDismiss) {
                Image(systemName: "xmark")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(obsidian.foreground.color)
                    .frame(width: GoatTokens.Layout.headerActionButtonSize, height: GoatTokens.Layout.headerActionButtonSize)
                    .background(obsidian.card.color)
                    .clipShape(Circle())
                    .overlay(
                        Circle()
                            .strokeBorder(obsidian.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Close viewer")

            Spacer(minLength: 8)

            if let pagingLabel = state.pagingLabel {
                Text(pagingLabel)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(obsidian.foreground.color)
                    .goatTabularDigits()
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(obsidian.card.color)
                    .clipShape(Capsule())
                    .overlay(
                        Capsule()
                            .strokeBorder(obsidian.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .accessibilityLabel("Image \(state.currentIndex + 1) of \(state.items.count)")
            }

            Spacer(minLength: 8)

            shareControl
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.top, 10)
        .padding(.bottom, 8)
    }

    @ViewBuilder
    private var shareControl: some View {
        if let item = state.currentItem {
            if let onShare {
                Button {
                    onShare(item)
                } label: {
                    shareIconBadge(isEnabled: true)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Share image")
            } else if let shareURL = item.effectiveShareURL {
                ShareLink(item: shareURL) {
                    shareIconBadge(isEnabled: true)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Share image")
            } else if let imageData = item.imageData {
                ShareLink(
                    item: LightboxShareImageData(data: imageData),
                    preview: SharePreview(item.title ?? "Image")
                ) {
                    shareIconBadge(isEnabled: true)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Share image")
            } else {
                shareIconBadge(isEnabled: false)
                    .accessibilityLabel("Share unavailable")
            }
        } else {
            shareIconBadge(isEnabled: false)
                .accessibilityHidden(true)
        }
    }

    private func shareIconBadge(isEnabled: Bool) -> some View {
        Image(systemName: "square.and.arrow.up")
            .font(.system(size: 16, weight: .medium))
            .foregroundStyle(obsidian.foreground.color)
            .frame(width: GoatTokens.Layout.headerActionButtonSize, height: GoatTokens.Layout.headerActionButtonSize)
            .background(obsidian.card.color)
            .clipShape(Circle())
            .overlay(
                Circle()
                    .strokeBorder(obsidian.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .opacity(isEnabled ? 1.0 : 0.45)
            .goatMinTouchTarget()
    }

    // MARK: - Media Stage

    @ViewBuilder
    private func mediaStage(viewportSize: CGSize) -> some View {
        if state.items.isEmpty {
            VStack(spacing: 12) {
                Image(systemName: "photo")
                    .font(.system(size: 28, weight: .regular))
                    .foregroundStyle(obsidian.iconMuted.color)
                Text("No image available")
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(obsidian.foreground.color)
                GoatSecondaryButton("Close", action: onDismiss)
            }
            .environment(\.goatPalette, obsidian)
        } else {
            pagedContent(viewportSize: viewportSize)
                .offset(y: state.dragDismissOffset)
        }
    }

    @ViewBuilder
    private func pagedContent(viewportSize: CGSize) -> some View {
        #if canImport(UIKit) && !os(macOS)
        TabView(
            selection: Binding(
                get: { state.currentIndex },
                set: { next in state.selectIndex(next) }
            )
        ) {
            ForEach(Array(state.items.enumerated()), id: \.element.id) { index, item in
                interactivePage(item: item, isCurrent: index == state.currentIndex, viewportSize: viewportSize)
                    .tag(index)
            }
        }
        .tabViewStyle(.page(indexDisplayMode: .never))
        #else
        if let item = state.currentItem {
            ZStack {
                interactivePage(item: item, isCurrent: true, viewportSize: viewportSize)
                if state.items.count > 1 && state.isChromeVisible {
                    HStack {
                        Button {
                            state.stepPrevious()
                        } label: {
                            Image(systemName: "chevron.left")
                                .font(.system(size: 16, weight: .semibold))
                                .foregroundStyle(obsidian.foreground.color)
                                .frame(width: 38, height: 38)
                                .background(obsidian.card.color)
                                .clipShape(Circle())
                                .overlay(Circle().strokeBorder(obsidian.border.color, lineWidth: 1))
                                .goatMinTouchTarget()
                        }
                        .buttonStyle(.plain)
                        .disabled(!state.canStepPrevious)
                        .opacity(state.canStepPrevious ? 1.0 : 0.35)
                        .accessibilityLabel("Previous image")

                        Spacer()

                        Button {
                            state.stepNext()
                        } label: {
                            Image(systemName: "chevron.right")
                                .font(.system(size: 16, weight: .semibold))
                                .foregroundStyle(obsidian.foreground.color)
                                .frame(width: 38, height: 38)
                                .background(obsidian.card.color)
                                .clipShape(Circle())
                                .overlay(Circle().strokeBorder(obsidian.border.color, lineWidth: 1))
                                .goatMinTouchTarget()
                        }
                        .buttonStyle(.plain)
                        .disabled(!state.canStepNext)
                        .opacity(state.canStepNext ? 1.0 : 0.35)
                        .accessibilityLabel("Next image")
                    }
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                }
            }
        }
        #endif
    }

    private func interactivePage(
        item: LightboxMediaItem,
        isCurrent: Bool,
        viewportSize: CGSize
    ) -> some View {
        let activeScale = isCurrent ? state.zoomScale : ImageLightboxPhysics.minZoomScale
        let activePan = isCurrent ? state.panOffset : .zero
        let fittedSize = isCurrent ? activeFittedContentSize : nil
        let imageLabel = item.title.map { "\($0), \(item.accessibilityDescription)" } ?? item.accessibilityDescription
        let imageValue = accessibilityValue(for: item)

        return LightboxPageMediaView(
            item: item,
            isCurrent: isCurrent,
            obsidian: obsidian,
            imageLabel: imageLabel,
            imageValue: imageValue,
            onResolvePixelSize: { pixelSize in
                guard isCurrent else { return }
                activeFittedContentSize = pixelSize.map {
                    ImageLightboxPhysics.aspectFitSize(imageSize: $0, in: viewportSize)
                }
            }
        )
        .scaleEffect(activeScale)
            .offset(activePan)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .contentShape(Rectangle())
            .gesture(
                MagnifyGesture()
                    .updating($isPinchGestureActive) { _, active, _ in
                        active = true
                    }
                    .onChanged { value in
                        if !isPinching {
                            isPinching = true
                            gestureBaseScale = state.zoomScale
                        }
                        state.applyMagnification(
                            value.magnification,
                            baseScale: gestureBaseScale,
                            viewportSize: viewportSize,
                            fittedContentSize: fittedSize
                        )
                    }
                    .onEnded { _ in
                        isPinching = false
                        gestureBaseScale = state.zoomScale
                        gestureBasePan = state.panOffset
                        if !state.isZoomed {
                            withAnimation(settleAnimation) {
                                state.resetZoom()
                            }
                        }
                    }
            )
            .simultaneousGesture(
                DragGesture(minimumDistance: 10)
                    .updating($isDragGestureActive) { _, active, _ in
                        active = true
                    }
                    .onChanged { value in
                        if state.isZoomed {
                            if isVerticalDismissDragging {
                                isVerticalDismissDragging = false
                                state.updateVerticalDrag(0)
                            }
                            isHorizontalPagingDrag = false
                            if !isPanning {
                                isPanning = true
                                gestureBasePan = state.panOffset
                            }
                            state.updatePan(
                                translation: value.translation,
                                baseOffset: gestureBasePan,
                                viewportSize: viewportSize,
                                fittedContentSize: fittedSize
                            )
                        } else if !isHorizontalPagingDrag {
                            if !isVerticalDismissDragging {
                                if abs(value.translation.height) > abs(value.translation.width) {
                                    isVerticalDismissDragging = true
                                } else {
                                    isHorizontalPagingDrag = true
                                    return
                                }
                            }
                            state.updateVerticalDrag(value.translation.height)
                        }
                    }
                    .onEnded { value in
                        isHorizontalPagingDrag = false
                        if isPanning {
                            isPanning = false
                            gestureBasePan = state.panOffset
                        } else if isVerticalDismissDragging {
                            isVerticalDismissDragging = false
                            let shouldClose = ImageLightboxPhysics.shouldDismiss(
                                verticalTranslation: value.translation.height,
                                predictedEndTranslation: value.predictedEndTranslation.height,
                                zoomScale: state.zoomScale
                            )
                            if shouldClose {
                                onDismiss()
                            } else {
                                withAnimation(settleAnimation) {
                                    _ = state.finishVerticalDrag(
                                        value.translation.height,
                                        predictedEnd: value.predictedEndTranslation.height
                                    )
                                }
                            }
                        }
                    }
            )
            .onTapGesture(count: 2) {
                withAnimation(settleAnimation) {
                    state.toggleDoubleTapZoom()
                    gestureBaseScale = state.zoomScale
                    gestureBasePan = state.panOffset
                }
            }
            .onTapGesture(count: 1) {
                withAnimation(reduceMotion ? nil : .easeOut(duration: 0.14)) {
                    state.isChromeVisible.toggle()
                }
            }
            .modifier(
                LightboxPagingAccessibilityModifier(
                    canStepPrevious: state.canStepPrevious,
                    canStepNext: state.canStepNext,
                    onStepPrevious: { state.stepPrevious() },
                    onStepNext: { state.stepNext() }
                )
            )
            .accessibilityAction(named: Text(state.isZoomed ? "Reset zoom" : "Zoom in")) {
                withAnimation(settleAnimation) {
                    state.toggleDoubleTapZoom()
                }
            }
            .accessibilityAction(named: Text("Close viewer")) {
                onDismiss()
            }
    }

    private func accessibilityValue(for item: LightboxMediaItem) -> String {
        let zoomPercent = Int((state.zoomScale * 100).rounded())
        if let pagingLabel = state.pagingLabel {
            return "\(pagingLabel), zoom \(zoomPercent) percent"
        }
        return "Zoom \(zoomPercent) percent"
    }
}

/// Per-page cached media view for `GoatMediaViewer`:
/// - Isolates `retryNonce` and loaded image state per page so retrying one page never evicts siblings.
/// - Computes cache keys once per `item` identity instead of re-hashing `Data` during 120Hz gestures.
/// - Releases off-screen/memory-warning bitmap references so `GoatImageCache` bounds and `trimMemory()` stay effective.
private struct LightboxPageMediaView: View {
    private struct LoadIdentity: Equatable {
        let item: LightboxMediaItem
        let retryNonce: Int
        let reloadNonce: Int
    }

    let item: LightboxMediaItem
    let isCurrent: Bool
    let obsidian: GoatColorPalette
    let imageLabel: String
    let imageValue: String
    let onResolvePixelSize: (CGSize?) -> Void

    @State private var retryNonce: Int = 0
    @State private var reloadNonce: Int = 0
    @State private var resolvedKey: String?
    @State private var resolvedItem: LightboxMediaItem?
    @State private var loadedImage: GoatCachedImage?
    @State private var failedIdentity: LoadIdentity?

    private var loadIdentity: LoadIdentity {
        LoadIdentity(item: item, retryNonce: retryNonce, reloadNonce: reloadNonce)
    }

    var body: some View {
        let matchesItem = resolvedItem == item
        let currentImage: GoatCachedImage? = {
            guard matchesItem else { return nil }
            if let loadedImage { return loadedImage }
            if let resolvedKey { return GoatImageCache.shared.cachedImage(forKey: resolvedKey) }
            return nil
        }()
        let hasAnySource = (item.imageData?.isEmpty == false) || item.imageURL != nil

        Group {
            if let currentImage {
                currentImage.swiftUIImage
                    .resizable()
                    .scaledToFit()
                    .accessibilityElement(children: .ignore)
                    .accessibilityAddTraits(.isImage)
                    .accessibilityLabel(imageLabel)
                    .accessibilityValue(imageValue)
            } else if failedIdentity == loadIdentity {
                if item.imageURL != nil {
                    VStack(spacing: 12) {
                        Image(systemName: "exclamationmark.triangle")
                            .font(.system(size: 26, weight: .regular))
                            .foregroundStyle(obsidian.warning.color)
                            .accessibilityHidden(true)
                        Text("Could not load image")
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(obsidian.foreground.color)
                        GoatSecondaryButton("Retry", systemImage: "arrow.clockwise") {
                            retryNonce &+= 1
                        }
                    }
                    .environment(\.goatPalette, obsidian)
                } else {
                    unavailablePlaceholder
                }
            } else if hasAnySource {
                ProgressView()
                    .tint(obsidian.foreground.color)
                    .accessibilityLabel("Loading image")
            } else {
                unavailablePlaceholder
            }
        }
        .task(id: loadIdentity) {
            await loadPageImage(identity: loadIdentity)
        }
        .onChange(of: isCurrent) { _, active in
            if active {
                if let cached = (resolvedItem == item ? loadedImage : nil)
                    ?? (resolvedItem == item ? resolvedKey.flatMap { GoatImageCache.shared.cachedImage(forKey: $0) } : nil) {
                    onResolvePixelSize(cached.pixelSize)
                } else {
                    if let headerSize = item.imageData.flatMap({ GoatImageCache.imagePixelSize(in: $0) }) {
                        onResolvePixelSize(headerSize)
                    }
                    if failedIdentity != loadIdentity {
                        reloadNonce &+= 1
                    }
                }
            } else {
                // Release full-resolution bitmap reference for non-visible pages so NSCache can reclaim freely.
                loadedImage = nil
            }
        }
        .onDisappear {
            loadedImage = nil
        }
        #if canImport(UIKit) && !os(macOS)
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didReceiveMemoryWarningNotification)) { _ in
            if !isCurrent {
                loadedImage = nil
            }
        }
        #endif
    }

    private var unavailablePlaceholder: some View {
        VStack(spacing: 10) {
            Image(systemName: "photo")
                .font(.system(size: 28, weight: .regular))
                .foregroundStyle(obsidian.iconMuted.color)
                .accessibilityHidden(true)
            Text(item.title ?? "Image unavailable")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(obsidian.foregroundMuted.color)
        }
    }

    private func loadPageImage(identity: LoadIdentity) async {
        let dataCandidate: Data? = {
            guard let data = item.imageData, !data.isEmpty, GoatImageCache.hasValidImageHeader(in: data) else {
                return nil
            }
            return data
        }()

        if let data = dataCandidate {
            let key = GoatImageCache.dataCacheKey(for: data, maxPixelDimension: nil)
            resolvedItem = item
            resolvedKey = key
            if let hit = GoatImageCache.shared.cachedImage(forKey: key) {
                loadedImage = hit
                failedIdentity = nil
                onResolvePixelSize(hit.pixelSize)
                return
            }
            if let headerSize = GoatImageCache.imagePixelSize(in: data) {
                onResolvePixelSize(headerSize)
            }
            if let decoded = await GoatImageCache.shared.decode(data: data, key: key, maxPixelDimension: nil),
               !Task.isCancelled {
                loadedImage = decoded
                failedIdentity = nil
                onResolvePixelSize(decoded.pixelSize)
                return
            }
            guard !Task.isCancelled else { return }
            // Fall through to `imageURL` if inline bytes failed to decode (preserves prior fallback).
        }

        if let url = item.imageURL {
            let key = GoatImageCache.urlCacheKey(for: url, maxPixelDimension: nil)
            let isExplicitRetry = identity.retryNonce > 0 && failedIdentity?.item == item
            resolvedItem = item
            resolvedKey = key
            if isExplicitRetry {
                GoatImageCache.shared.removeCachedImage(forKey: key)
            } else if let hit = GoatImageCache.shared.cachedImage(forKey: key) {
                loadedImage = hit
                failedIdentity = nil
                onResolvePixelSize(hit.pixelSize)
                return
            }
            let decoded = await GoatImageCache.shared.load(url: url, key: key, maxPixelDimension: nil)
            guard !Task.isCancelled else { return }
            if let decoded {
                loadedImage = decoded
                failedIdentity = nil
                onResolvePixelSize(decoded.pixelSize)
            } else {
                loadedImage = nil
                failedIdentity = identity
                onResolvePixelSize(nil)
            }
            return
        }

        resolvedItem = item
        resolvedKey = nil
        loadedImage = nil
        failedIdentity = identity
        onResolvePixelSize(nil)
    }
}

public typealias ImageLightboxView = GoatMediaViewer

private struct LightboxPagingAccessibilityModifier: ViewModifier {
    let canStepPrevious: Bool
    let canStepNext: Bool
    let onStepPrevious: () -> Void
    let onStepNext: () -> Void

    func body(content: Content) -> some View {
        content
            .modifier(OptionalAccessibilityAction(enabled: canStepNext, name: "Next image", action: onStepNext))
            .modifier(OptionalAccessibilityAction(enabled: canStepPrevious, name: "Previous image", action: onStepPrevious))
    }
}

private struct OptionalAccessibilityAction: ViewModifier {
    let enabled: Bool
    let name: String
    let action: () -> Void

    @ViewBuilder
    func body(content: Content) -> some View {
        if enabled {
            content.accessibilityAction(named: Text(name), action)
        } else {
            content
        }
    }
}

private struct LightboxShareImageData: Transferable, Sendable {
    let data: Data

    static var transferRepresentation: some TransferRepresentation {
        DataRepresentation(exportedContentType: .image) { payload in
            payload.data
        }
    }
}
