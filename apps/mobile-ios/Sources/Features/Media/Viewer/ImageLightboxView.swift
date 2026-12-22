import Foundation
import SwiftUI
import UniformTypeIdentifiers
#if canImport(UIKit) && !os(macOS)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Fullscreen matte obsidian scrim media lightbox (`PHIL-01..07`, `INV-01..10`).
///
/// Features pinch-to-zoom (`1x...4x`), double-tap zoom toggle, vertical drag-to-dismiss with rubber-band
/// resistance, quiet multi-image paging (`1 / N` hidden for single image), minimalist single-bar top chrome
/// (Close + Share), `>= 44pt` hit targets, and full VoiceOver actions.
public struct GoatMediaViewer: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.locale) private var locale
    private let obsidian = GoatColorPalette.dark

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public let items: [LightboxMediaItem]
    public let onDismiss: () -> Void
    public let onShare: ((LightboxMediaItem) -> Void)?

    @State private var state: ImageLightboxState
    @State private var gestureBaseScale: CGFloat = ImageLightboxPhysics.minZoomScale
    @State private var gestureBasePan: CGSize = .zero
    @State private var isPinching = false
    @State private var isPanning = false
    @State private var isVerticalDismissDragging = false
    @State private var isHorizontalPagingDrag = false
    @GestureState private var isPinchGestureActive = false
    @GestureState private var isDragGestureActive = false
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
        .onChange(of: state.currentIndex) { _, _ in activeFittedContentSize = nil }
        .onChange(of: isPinchGestureActive) { _, active in
            guard !active && isPinching else { return }
            isPinching = false
            gestureBaseScale = state.zoomScale
            if !state.isZoomed { withAnimation(settleAnimation) { state.resetZoom() } }
        }
        .onChange(of: isDragGestureActive) { _, active in
            guard !active else { return }
            if isVerticalDismissDragging {
                isVerticalDismissDragging = false
                withAnimation(settleAnimation) { state.updateVerticalDrag(0) }
            }
            isHorizontalPagingDrag = false
            if isPanning { isPanning = false; gestureBasePan = state.panOffset }
        }
        .accessibilityAction(.escape) { onDismiss() }
    }

    // MARK: - Minimalist Single-Bar Top Chrome

    private var topChromeBar: some View {
        HStack(spacing: 12) {
            Button(action: onDismiss) {
                chromeCircleBadge(systemName: "xmark", weight: .semibold, size: GoatTokens.Layout.headerActionButtonSize)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(MediaL10n.closeViewer(locale: effectiveLocale))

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
                    .overlay(Capsule().strokeBorder(obsidian.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    .accessibilityLabel(
                        MediaL10n.imagePositionOf(
                            position: state.currentIndex + 1,
                            total: state.items.count,
                            locale: effectiveLocale
                        )
                    )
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
                Button { onShare(item) } label: { shareIconBadge(isEnabled: true) }
                    .buttonStyle(.plain)
                    .accessibilityLabel(MediaL10n.shareImage(locale: effectiveLocale))
            } else if let shareURL = item.effectiveShareURL {
                ShareLink(item: shareURL) { shareIconBadge(isEnabled: true) }
                    .buttonStyle(.plain)
                    .accessibilityLabel(MediaL10n.shareImage(locale: effectiveLocale))
            } else if let imageData = item.imageData {
                ShareLink(item: LightboxShareImageData(data: imageData), preview: SharePreview(item.title ?? MediaL10n.defaultMediaTitle(isVideo: false, locale: effectiveLocale))) {
                    shareIconBadge(isEnabled: true)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(MediaL10n.shareImage(locale: effectiveLocale))
            } else {
                shareIconBadge(isEnabled: false).accessibilityLabel(MediaL10n.shareUnavailable(locale: effectiveLocale))
            }
        } else {
            shareIconBadge(isEnabled: false).accessibilityHidden(true)
        }
    }

    private func shareIconBadge(isEnabled: Bool) -> some View {
        chromeCircleBadge(systemName: "square.and.arrow.up", weight: .medium, size: GoatTokens.Layout.headerActionButtonSize)
            .opacity(isEnabled ? 1.0 : 0.45)
    }

    private func chromeCircleBadge(systemName: String, weight: Font.Weight, size: CGFloat) -> some View {
        Image(systemName: systemName)
            .font(.system(size: 16, weight: weight))
            .foregroundStyle(obsidian.foreground.color)
            .frame(width: size, height: size)
            .background(obsidian.card.color)
            .clipShape(Circle())
            .overlay(Circle().strokeBorder(obsidian.border.color, lineWidth: GoatTokens.Layout.borderWidth))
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
                Text(MediaL10n.noImageAvailable(locale: effectiveLocale))
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(obsidian.foreground.color)
                GoatSecondaryButton(MediaL10n.close(locale: effectiveLocale), action: onDismiss)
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
        TabView(selection: Binding(get: { state.currentIndex }, set: { state.selectIndex($0) })) {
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
                        macStepButton(systemName: "chevron.left", label: MediaL10n.previousImage(locale: effectiveLocale), enabled: state.canStepPrevious) {
                            state.stepPrevious()
                        }
                        Spacer()
                        macStepButton(systemName: "chevron.right", label: MediaL10n.nextImage(locale: effectiveLocale), enabled: state.canStepNext) {
                            state.stepNext()
                        }
                    }
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                }
            }
        }
        #endif
    }

    #if !canImport(UIKit) || os(macOS)
    private func macStepButton(systemName: String, label: String, enabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            chromeCircleBadge(systemName: systemName, weight: .semibold, size: 38)
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .opacity(enabled ? 1.0 : 0.35)
        .accessibilityLabel(label)
    }
    #endif

    private func interactivePage(
        item: LightboxMediaItem,
        isCurrent: Bool,
        viewportSize: CGSize
    ) -> some View {
        let activeScale = isCurrent ? state.zoomScale : ImageLightboxPhysics.minZoomScale
        let activePan = isCurrent ? state.panOffset : .zero
        let fittedSize = isCurrent ? activeFittedContentSize : nil
        let imageLabel = item.title.map { "\($0), \(item.accessibilityDescription)" } ?? item.accessibilityDescription

        return LightboxPageMediaView(
            item: item,
            isCurrent: isCurrent,
            obsidian: obsidian,
            imageLabel: imageLabel,
            imageValue: accessibilityValue(for: item),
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
                .updating($isPinchGestureActive) { _, active, _ in active = true }
                .onChanged { value in
                    if !isPinching { isPinching = true; gestureBaseScale = state.zoomScale }
                    state.applyMagnification(
                        value.magnification, baseScale: gestureBaseScale, viewportSize: viewportSize, fittedContentSize: fittedSize
                    )
                }
                .onEnded { _ in
                    isPinching = false; gestureBaseScale = state.zoomScale; gestureBasePan = state.panOffset
                    if !state.isZoomed { withAnimation(settleAnimation) { state.resetZoom() } }
                }
        )
        .simultaneousGesture(
            DragGesture(minimumDistance: 10)
                .updating($isDragGestureActive) { _, active, _ in active = true }
                .onChanged { value in
                    if state.isZoomed {
                        if isVerticalDismissDragging { isVerticalDismissDragging = false; state.updateVerticalDrag(0) }
                        isHorizontalPagingDrag = false
                        if !isPanning { isPanning = true; gestureBasePan = state.panOffset }
                        state.updatePan(
                            translation: value.translation, baseOffset: gestureBasePan,
                            viewportSize: viewportSize, fittedContentSize: fittedSize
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
                        isPanning = false; gestureBasePan = state.panOffset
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
                                    value.translation.height, predictedEnd: value.predictedEndTranslation.height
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
            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.14)) { state.isChromeVisible.toggle() }
        }
        .modifier(
            LightboxPagingAccessibilityModifier(
                canStepPrevious: state.canStepPrevious,
                canStepNext: state.canStepNext,
                previousLabel: MediaL10n.previousImage(locale: effectiveLocale),
                nextLabel: MediaL10n.nextImage(locale: effectiveLocale),
                onStepPrevious: { state.stepPrevious() },
                onStepNext: { state.stepNext() }
            )
        )
        .accessibilityAction(named: Text(state.isZoomed ? MediaL10n.resetZoom(locale: effectiveLocale) : MediaL10n.zoomIn(locale: effectiveLocale))) {
            withAnimation(settleAnimation) { state.toggleDoubleTapZoom() }
        }
        .accessibilityAction(named: Text(MediaL10n.closeViewer(locale: effectiveLocale))) { onDismiss() }
    }

    private func accessibilityValue(for item: LightboxMediaItem) -> String {
        let zoomPercent = Int((state.zoomScale * 100).rounded())
        let zoomText = MediaL10n.zoomPercent(zoomPercent, locale: effectiveLocale)
        if let pagingLabel = state.pagingLabel { return "\(pagingLabel), \(zoomText)" }
        return zoomText
    }
}

/// Per-page cached media view for `GoatMediaViewer`.
private struct LightboxPageMediaView: View {
    @Environment(\.locale) private var locale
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

    @State private var retryNonce = 0
    @State private var reloadNonce = 0
    @State private var resolvedKey: String?
    @State private var resolvedItem: LightboxMediaItem?
    @State private var loadedImage: GoatCachedImage?
    @State private var failedIdentity: LoadIdentity?

    private var loadIdentity: LoadIdentity { LoadIdentity(item: item, retryNonce: retryNonce, reloadNonce: reloadNonce) }

    var body: some View {
        let currentImage: GoatCachedImage? = {
            guard resolvedItem == item else { return nil }
            return loadedImage ?? resolvedKey.flatMap { GoatImageCache.shared.cachedImage(forKey: $0) }
        }()
        let hasAnySource = (item.imageData?.isEmpty == false) || item.imageURL != nil

        Group {
            if let currentImage {
                GoatAnimatedImageView(image: currentImage, isPlaying: isCurrent)
                    .scaledToFit()
                    .accessibilityElement(children: .ignore)
                    .accessibilityAddTraits(.isImage)
                    .accessibilityLabel(imageLabel)
                    .accessibilityValue(imageValue)
            } else if failedIdentity == loadIdentity {
                let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                if item.imageURL != nil {
                    VStack(spacing: 12) {
                        Image(systemName: "exclamationmark.triangle")
                            .font(.system(size: 26, weight: .regular))
                            .foregroundStyle(obsidian.warning.color)
                            .accessibilityHidden(true)
                        Text(MediaL10n.couldNotLoadImage(locale: effectiveLocale))
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(obsidian.foreground.color)
                        GoatSecondaryButton(MediaL10n.retry(locale: effectiveLocale), systemImage: "arrow.clockwise") { retryNonce &+= 1 }
                    }
                    .environment(\.goatPalette, obsidian)
                } else {
                    unavailablePlaceholder
                }
            } else if hasAnySource {
                ProgressView()
                    .tint(obsidian.foreground.color)
                    .accessibilityLabel(MediaL10n.loadingImage(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            } else {
                unavailablePlaceholder
            }
        }
        .task(id: loadIdentity) { await loadPageImage(identity: loadIdentity) }
        .onChange(of: isCurrent) { _, active in
            if active {
                if let cached = (resolvedItem == item ? loadedImage : nil)
                    ?? (resolvedItem == item ? resolvedKey.flatMap { GoatImageCache.shared.cachedImage(forKey: $0) } : nil) {
                    onResolvePixelSize(cached.pixelSize)
                } else {
                    if let headerSize = item.imageData.flatMap({ GoatImageCache.imagePixelSize(in: $0) }) {
                        onResolvePixelSize(headerSize)
                    }
                    if failedIdentity != loadIdentity { reloadNonce &+= 1 }
                }
            } else {
                loadedImage = nil
            }
        }
        .onDisappear { loadedImage = nil }
        #if canImport(UIKit) && !os(macOS)
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didReceiveMemoryWarningNotification)) { _ in
            if !isCurrent { loadedImage = nil }
        }
        #endif
    }

    private var unavailablePlaceholder: some View {
        VStack(spacing: 10) {
            Image(systemName: "photo")
                .font(.system(size: 28, weight: .regular))
                .foregroundStyle(obsidian.iconMuted.color)
                .accessibilityHidden(true)
            Text(item.title ?? MediaL10n.imageUnavailable(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(obsidian.foregroundMuted.color)
        }
    }

    private func loadPageImage(identity: LoadIdentity) async {
        if let data = item.imageData, !data.isEmpty, GoatImageCache.hasValidImageHeader(in: data) {
            let key = GoatImageCache.dataCacheKey(for: data, maxPixelDimension: nil)
            resolvedItem = item; resolvedKey = key
            if let hit = GoatImageCache.shared.cachedImage(forKey: key) {
                loadedImage = hit; failedIdentity = nil; onResolvePixelSize(hit.pixelSize); return
            }
            if let headerSize = GoatImageCache.imagePixelSize(in: data) { onResolvePixelSize(headerSize) }
            if let decoded = await GoatImageCache.shared.decode(data: data, key: key, maxPixelDimension: nil), !Task.isCancelled {
                loadedImage = decoded; failedIdentity = nil; onResolvePixelSize(decoded.pixelSize); return
            }
            guard !Task.isCancelled else { return }
        }

        if let url = item.imageURL {
            let key = GoatImageCache.urlCacheKey(for: url, maxPixelDimension: nil)
            let isExplicitRetry = identity.retryNonce > 0 && failedIdentity?.item == item
            resolvedItem = item; resolvedKey = key
            if isExplicitRetry {
                GoatImageCache.shared.removeCachedImage(forKey: key)
            } else if let hit = GoatImageCache.shared.cachedImage(forKey: key) {
                loadedImage = hit; failedIdentity = nil; onResolvePixelSize(hit.pixelSize); return
            }
            let decoded = await GoatImageCache.shared.load(url: url, key: key, maxPixelDimension: nil)
            guard !Task.isCancelled else { return }
            loadedImage = decoded
            failedIdentity = decoded == nil ? identity : nil
            onResolvePixelSize(decoded?.pixelSize)
            return
        }

        resolvedItem = item; resolvedKey = nil; loadedImage = nil; failedIdentity = identity; onResolvePixelSize(nil)
    }
}

public typealias ImageLightboxView = GoatMediaViewer

private struct LightboxPagingAccessibilityModifier: ViewModifier {
    let canStepPrevious: Bool
    let canStepNext: Bool
    let previousLabel: String
    let nextLabel: String
    let onStepPrevious: () -> Void
    let onStepNext: () -> Void

    func body(content: Content) -> some View {
        content
            .modifier(OptionalAccessibilityAction(enabled: canStepNext, name: nextLabel, action: onStepNext))
            .modifier(OptionalAccessibilityAction(enabled: canStepPrevious, name: previousLabel, action: onStepPrevious))
    }
}

private struct OptionalAccessibilityAction: ViewModifier {
    let enabled: Bool
    let name: String
    let action: () -> Void

    @ViewBuilder
    func body(content: Content) -> some View {
        if enabled { content.accessibilityAction(named: Text(name), action) } else { content }
    }
}

private struct LightboxShareImageData: Transferable, Sendable {
    let data: Data
    static var transferRepresentation: some TransferRepresentation {
        DataRepresentation(exportedContentType: .image) { $0.data }
    }
}
