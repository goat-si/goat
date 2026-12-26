import SwiftUI

/// Fitted content that pinches and double taps to zoom (1x to 6x) and pans, clamped to the viewport, while zoomed
/// (`ThreadMediaZoomState`, `S2-P1-4`). At 1x a one-finger drag is left to whatever holds the content: the pages of a
/// gallery, the swipe that closes it, or the navigation stack's swipe back.
struct ThreadZoomableContent<Content: View>: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.locale) private var locale
    var isCurrentPage = true
    @Binding var zoomed: Bool
    @ViewBuilder let content: () -> Content
    @State private var zoomState = ThreadMediaZoomState()
    @State private var baseScale: CGFloat = ThreadMediaZoomState.minScale
    @State private var basePan: CGSize = .zero
    @State private var isPinching = false
    @State private var isPanning = false
    @GestureState private var isPinchActive = false
    @GestureState private var isDragActive = false

    private var settle: Animation? { reduceMotion ? nil : .snappy }

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        GeometryReader { geo in
            let viewportSize = geo.size
            content()
                .scaleEffect(zoomState.scale)
                .offset(zoomState.panOffset)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .contentShape(Rectangle())
                .gesture(
                    MagnifyGesture()
                        .updating($isPinchActive) { _, active, _ in active = true }
                        .onChanged { value in
                            if !isPinching {
                                isPinching = true
                                baseScale = zoomState.scale
                            }
                            zoomState.applyMagnification(value.magnification, baseScale: baseScale, viewportSize: viewportSize)
                            zoomed = zoomState.isZoomed
                        }
                        .onEnded { _ in
                            isPinching = false
                            baseScale = zoomState.scale
                            basePan = zoomState.panOffset
                            settleIfNotZoomed()
                        }
                )
                .simultaneousGesture(
                    DragGesture(minimumDistance: 8)
                        .updating($isDragActive) { _, active, _ in active = true }
                        .onChanged { value in
                            guard zoomState.isZoomed else { return }
                            if !isPanning {
                                isPanning = true
                                basePan = zoomState.panOffset
                            }
                            zoomState.applyPan(translation: value.translation, baseOffset: basePan, viewportSize: viewportSize)
                        }
                        .onEnded { _ in endPan() },
                    including: MediaViewerPan.imagePanMask(isZoomed: zoomState.isZoomed)
                )
                .onTapGesture(count: 2) { withAnimation(settle) { toggleZoom() } }
                .accessibilityAction(named: Text(zoomState.isZoomed ? MediaL10n.resetZoom(locale: effectiveLocale) : MediaL10n.zoomIn(locale: effectiveLocale))) {
                    withAnimation(settle) { toggleZoom() }
                }
        }
        .onChange(of: isCurrentPage) { _, active in
            guard !active else { return }
            zoomState.reset()
            baseScale = ThreadMediaZoomState.minScale
            basePan = .zero
            isPinching = false
            isPanning = false
            zoomed = false
        }
        .onChange(of: isPinchActive) { _, active in
            guard !active && isPinching else { return }
            isPinching = false
            baseScale = zoomState.scale
            settleIfNotZoomed()
        }
        .onChange(of: isDragActive) { _, active in
            if !active { endPan() }
        }
    }

    private func toggleZoom() {
        zoomState.toggleDoubleTap()
        baseScale = zoomState.scale
        basePan = zoomState.panOffset
        zoomed = zoomState.isZoomed
    }

    private func settleIfNotZoomed() {
        if !zoomState.isZoomed {
            withAnimation(settle) { zoomState.reset() }
        }
        zoomed = zoomState.isZoomed
    }

    private func endPan() {
        guard isPanning else { return }
        isPanning = false
        basePan = zoomState.panOffset
    }
}

extension ThreadZoomableContent {
    /// For a single picture on its own screen, which has no gallery to tell about the zoom.
    init(@ViewBuilder content: @escaping () -> Content) {
        self.init(isCurrentPage: true, zoomed: .constant(false), content: content)
    }
}
