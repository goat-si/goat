import CoreGraphics
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The live picture of the remote tab with conflict-free zoom & pan:
/// - View Mode (`!isInteractive`): pinch-to-zoom (`1x–4x`), 1-finger pan when zoomed, double-tap toggle (`1x <-> 2.2x`).
/// - Direct Control Mode (`isInteractive`): 1-finger tap/pan forwards directly to the remote page with `0ms` click
///   latency (inverse-mapped through the active zoom/pan state); 2-finger pinch/pan zooms locally without leaking a
///   remote `mouseDown`.
/// - Floating `100%` reset button appears ONLY when `zoom.showsResetChip` (`scale > 1.01`, `PHIL-02`).
public struct RemoteBrowserViewportView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public let image: CGImage?
    public let frameWidth: Int
    public let frameHeight: Int
    public let agentCursor: RemoteBrowserNormalizedPoint?
    public let isInteractive: Bool
    /// Changing this forgets a touch in progress and resets local zoom (tab switch, stop, curtain, lease change).
    public let interactionEpoch: Int
    public let onIntent: (RemoteBrowserGestureIntent, CGSize) -> Bool
    /// VoiceOver's name of the picture.
    public let pageLabel: String

    @State private var interpreter = RemoteBrowserGestureInterpreter()
    @State private var touchActive = false
    @State private var zoom = RemoteBrowserViewportZoomState.identity
    @State private var gestureBaseZoom = RemoteBrowserViewportZoomState.identity

    public init(
        image: CGImage?,
        frameWidth: Int,
        frameHeight: Int,
        agentCursor: RemoteBrowserNormalizedPoint?,
        isInteractive: Bool,
        interactionEpoch: Int,
        pageLabel: String = RemoteBrowserSurface.browser.title,
        onIntent: @escaping (RemoteBrowserGestureIntent, CGSize) -> Bool
    ) {
        self.image = image
        self.frameWidth = frameWidth
        self.frameHeight = frameHeight
        self.agentCursor = agentCursor
        self.isInteractive = isInteractive
        self.interactionEpoch = interactionEpoch
        self.pageLabel = pageLabel
        self.onIntent = onIntent
    }

    public var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        GeometryReader { proxy in
            ZStack(alignment: .bottomTrailing) {
                ZStack(alignment: .topLeading) {
                    if let image {
                        Image(decorative: image, scale: 1)
                            .resizable()
                            .interpolation(.medium)
                            .aspectRatio(contentMode: .fit)
                            .frame(width: proxy.size.width, height: proxy.size.height)
                            .accessibilityHidden(true)
                    }
                    if let agentCursor, let position = RemoteBrowserCoordinateMapper.overlayPosition(
                        agentCursor,
                        containerWidth: Double(proxy.size.width),
                        containerHeight: Double(proxy.size.height),
                        frameWidth: Double(frameWidth),
                        frameHeight: Double(frameHeight)
                    ) {
                        Image(systemName: "cursorarrow")
                            .font(.system(size: 16, weight: .regular))
                            .foregroundStyle(.black)
                            .shadow(color: .white, radius: 0.8)
                            .shadow(color: .white, radius: 0.8)
                            .position(x: position.x + 5, y: position.y + 8)
                            .allowsHitTesting(false)
                            .accessibilityLabel(RemoteBrowserL10n.string(.agentCursor, locale: language))
                    }
                }
                .scaleEffect(zoom.scale)
                .offset(zoom.offset)
                .frame(width: proxy.size.width, height: proxy.size.height)
                .clipped()
                .overlay {
                    gestureLayer(size: proxy.size)
                }

                if zoom.showsResetChip {
                    Button {
                        zoom = .identity
                        gestureBaseZoom = .identity
                    } label: {
                        Text(verbatim: zoom.zoomPercentLabel)
                            .font(.system(size: 12, weight: .semibold))
                            .goatTabularDigits()
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 12)
                            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 10, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                            .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .padding(12)
                    .accessibilityLabel(RemoteBrowserL10n.resetZoomLabel(locale: language))
                    .accessibilityIdentifier("remote-browser-reset-zoom")
                }
            }
        }
        .onChange(of: interactionEpoch) { _, _ in
            resetTouch()
            zoom = .identity
            gestureBaseZoom = .identity
        }
        .onChange(of: isInteractive) { _, interactive in
            if !interactive { resetTouch() }
        }
        .onDisappear { resetTouch() }
    }

    @ViewBuilder
    private func gestureLayer(size: CGSize) -> some View {
        #if canImport(UIKit)
        RemoteBrowserMultiTouchOverlay(
            isInteractive: isInteractive,
            isZoomed: zoom.showsResetChip,
            onRemoteTap: { point in
                let mapped = zoom.inversePoint(point, in: size)
                _ = onIntent(.click(x: Double(mapped.x), y: Double(mapped.y), clickCount: 1), size)
            },
            onRemotePanBegan: { point, time in
                let mapped = zoom.inversePoint(point, in: size)
                touchActive = true
                deliver(interpreter.began(at: mapped, time: time), size: size)
            },
            onRemotePanChanged: { point, time in
                guard touchActive else { return }
                let mapped = zoom.inversePoint(point, in: size)
                deliver(interpreter.changed(to: mapped, time: time), size: size)
            },
            onRemotePanEnded: { point, time in
                guard touchActive else { return }
                touchActive = false
                let mapped = zoom.inversePoint(point, in: size)
                deliver(interpreter.ended(at: mapped, time: time), size: size)
            },
            onRemotePanCancelled: {
                resetTouch()
            },
            onDoubleTapViewMode: { point in
                zoom = zoom.toggledDoubleTap(at: point, in: size)
                gestureBaseZoom = zoom
            },
            onZoomBegin: {
                resetTouch()
                gestureBaseZoom = zoom
            },
            onZoomChanged: { scale, translation in
                zoom = gestureBaseZoom.applying(magnification: scale, translation: translation, in: size)
            },
            onZoomEnded: {
                gestureBaseZoom = zoom
            }
        )
        .accessibilityElement()
        .accessibilityLabel(pageLabel)
        .accessibilityAddTraits(isInteractive ? .allowsDirectInteraction : [])
        .accessibilityAction {
            guard isInteractive else { return }
            _ = onIntent(.click(x: Double(size.width) / 2, y: Double(size.height) / 2, clickCount: 1), size)
        }
        #else
        Color.clear
            .contentShape(Rectangle())
            .gesture(touchGesture(size: size), including: isInteractive ? .all : .none)
            .simultaneousGesture(
                TapGesture(count: 2).onEnded {
                    guard !isInteractive else { return }
                    let center = CGPoint(x: size.width / 2, y: size.height / 2)
                    zoom = zoom.toggledDoubleTap(at: center, in: size)
                    gestureBaseZoom = zoom
                }
            )
            .accessibilityElement()
            .accessibilityLabel(pageLabel)
            .accessibilityAddTraits(isInteractive ? .allowsDirectInteraction : [])
            .accessibilityAction {
                guard isInteractive else { return }
                _ = onIntent(.click(x: Double(size.width) / 2, y: Double(size.height) / 2, clickCount: 1), size)
            }
        #endif
    }

    private func touchGesture(size: CGSize) -> some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .local)
            .onChanged { value in
                let start = zoom.inversePoint(value.startLocation, in: size)
                let current = zoom.inversePoint(value.location, in: size)
                let time = value.time.timeIntervalSinceReferenceDate
                if !touchActive {
                    touchActive = true
                    deliver(interpreter.began(at: start, time: time), size: size)
                }
                deliver(interpreter.changed(to: current, time: time), size: size)
            }
            .onEnded { value in
                guard touchActive else { return }
                touchActive = false
                let current = zoom.inversePoint(value.location, in: size)
                deliver(interpreter.ended(at: current, time: value.time.timeIntervalSinceReferenceDate), size: size)
            }
    }

    private func deliver(_ intents: [RemoteBrowserGestureIntent], size: CGSize) {
        for intent in intents {
            _ = onIntent(intent, size)
        }
    }

    private func resetTouch() {
        interpreter.cancel()
        touchActive = false
    }
}

#if canImport(UIKit)
/// Unified UIKit multi-touch host so 2-finger pinch/pan zoom NEVER leaks a remote 1-finger `mouseDown`,
/// and Direct Control 1-finger taps fire with `0ms` latency (double-tap recognizer is disabled in control mode).
private struct RemoteBrowserMultiTouchOverlay: UIViewRepresentable {
    let isInteractive: Bool
    let isZoomed: Bool
    let onRemoteTap: (CGPoint) -> Void
    let onRemotePanBegan: (CGPoint, TimeInterval) -> Void
    let onRemotePanChanged: (CGPoint, TimeInterval) -> Void
    let onRemotePanEnded: (CGPoint, TimeInterval) -> Void
    let onRemotePanCancelled: () -> Void
    let onDoubleTapViewMode: (CGPoint) -> Void
    let onZoomBegin: () -> Void
    let onZoomChanged: (CGFloat, CGSize) -> Void
    let onZoomEnded: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        view.backgroundColor = .clear
        view.isMultipleTouchEnabled = true
        context.coordinator.attach(to: view)
        return view
    }

    func updateUIView(_ uiView: UIView, context: Context) {
        context.coordinator.parent = self
        context.coordinator.syncRecognizers()
    }

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var parent: RemoteBrowserMultiTouchOverlay
        private let singleTap = UITapGestureRecognizer()
        private let doubleTap = UITapGestureRecognizer()
        private let remoteScrollPan = UIPanGestureRecognizer()
        private let pinch = UIPinchGestureRecognizer()
        private let twoFingerPan = UIPanGestureRecognizer()
        private let viewModePan = UIPanGestureRecognizer()
        private var currentScale: CGFloat = 1
        private var currentTranslation: CGSize = .zero
        private var isZoomSessionActive = false
        private var isRemotePanActive = false

        init(parent: RemoteBrowserMultiTouchOverlay) {
            self.parent = parent
            super.init()
            singleTap.numberOfTapsRequired = 1
            singleTap.numberOfTouchesRequired = 1
            singleTap.addTarget(self, action: #selector(handleSingleTap(_:)))
            singleTap.delegate = self

            doubleTap.numberOfTapsRequired = 2
            doubleTap.numberOfTouchesRequired = 1
            doubleTap.addTarget(self, action: #selector(handleDoubleTap(_:)))
            doubleTap.delegate = self

            remoteScrollPan.minimumNumberOfTouches = 1
            remoteScrollPan.maximumNumberOfTouches = 1
            remoteScrollPan.addTarget(self, action: #selector(handleRemoteScrollPan(_:)))
            remoteScrollPan.delegate = self

            pinch.addTarget(self, action: #selector(handlePinch(_:)))
            pinch.delegate = self

            twoFingerPan.minimumNumberOfTouches = 2
            twoFingerPan.maximumNumberOfTouches = 2
            twoFingerPan.addTarget(self, action: #selector(handleTwoFingerPan(_:)))
            twoFingerPan.delegate = self

            viewModePan.minimumNumberOfTouches = 1
            viewModePan.maximumNumberOfTouches = 1
            viewModePan.addTarget(self, action: #selector(handleViewModePan(_:)))
            viewModePan.delegate = self
        }

        func attach(to view: UIView) {
            view.addGestureRecognizer(singleTap)
            view.addGestureRecognizer(doubleTap)
            view.addGestureRecognizer(remoteScrollPan)
            view.addGestureRecognizer(pinch)
            view.addGestureRecognizer(twoFingerPan)
            view.addGestureRecognizer(viewModePan)
            syncRecognizers()
        }

        func syncRecognizers() {
            singleTap.isEnabled = parent.isInteractive
            remoteScrollPan.isEnabled = parent.isInteractive
            doubleTap.isEnabled = !parent.isInteractive
            viewModePan.isEnabled = !parent.isInteractive && parent.isZoomed
            if !parent.isInteractive, isRemotePanActive {
                isRemotePanActive = false
                parent.onRemotePanCancelled()
            }
        }

        @objc private func handleSingleTap(_ recognizer: UITapGestureRecognizer) {
            guard recognizer.state == .ended, parent.isInteractive, !isZoomSessionActive else { return }
            parent.onRemoteTap(recognizer.location(in: recognizer.view))
        }

        @objc private func handleRemoteScrollPan(_ recognizer: UIPanGestureRecognizer) {
            guard parent.isInteractive else { return }
            if isZoomSessionActive || recognizer.numberOfTouches > 1 {
                if isRemotePanActive {
                    isRemotePanActive = false
                    parent.onRemotePanCancelled()
                }
                return
            }
            let location = recognizer.location(in: recognizer.view)
            let now = Date().timeIntervalSinceReferenceDate
            switch recognizer.state {
            case .began:
                isRemotePanActive = true
                parent.onRemotePanBegan(location, now)
            case .changed:
                guard isRemotePanActive else { return }
                parent.onRemotePanChanged(location, now)
            case .ended:
                guard isRemotePanActive else { return }
                isRemotePanActive = false
                parent.onRemotePanEnded(location, now)
            case .cancelled, .failed:
                if isRemotePanActive {
                    isRemotePanActive = false
                    parent.onRemotePanCancelled()
                }
            default: break
            }
        }

        @objc private func handleDoubleTap(_ recognizer: UITapGestureRecognizer) {
            guard recognizer.state == .ended, !parent.isInteractive else { return }
            parent.onDoubleTapViewMode(recognizer.location(in: recognizer.view))
        }

        @objc private func handlePinch(_ recognizer: UIPinchGestureRecognizer) {
            switch recognizer.state {
            case .began:
                beginZoomSessionIfNeeded()
                currentScale = recognizer.scale
                parent.onZoomChanged(currentScale, currentTranslation)
            case .changed:
                currentScale = recognizer.scale
                parent.onZoomChanged(currentScale, currentTranslation)
            case .ended, .cancelled, .failed:
                endZoomSessionIfIdle()
            default: break
            }
        }

        @objc private func handleTwoFingerPan(_ recognizer: UIPanGestureRecognizer) {
            switch recognizer.state {
            case .began:
                beginZoomSessionIfNeeded()
                let t = recognizer.translation(in: recognizer.view)
                currentTranslation = CGSize(width: t.x, height: t.y)
                parent.onZoomChanged(currentScale, currentTranslation)
            case .changed:
                let t = recognizer.translation(in: recognizer.view)
                currentTranslation = CGSize(width: t.x, height: t.y)
                parent.onZoomChanged(currentScale, currentTranslation)
            case .ended, .cancelled, .failed:
                endZoomSessionIfIdle()
            default: break
            }
        }

        @objc private func handleViewModePan(_ recognizer: UIPanGestureRecognizer) {
            guard !parent.isInteractive, parent.isZoomed else { return }
            switch recognizer.state {
            case .began:
                beginZoomSessionIfNeeded()
                let t = recognizer.translation(in: recognizer.view)
                currentTranslation = CGSize(width: t.x, height: t.y)
                parent.onZoomChanged(1, currentTranslation)
            case .changed:
                let t = recognizer.translation(in: recognizer.view)
                currentTranslation = CGSize(width: t.x, height: t.y)
                parent.onZoomChanged(1, currentTranslation)
            case .ended, .cancelled, .failed:
                endZoomSessionIfIdle()
            default: break
            }
        }

        private func beginZoomSessionIfNeeded() {
            if isRemotePanActive {
                isRemotePanActive = false
                parent.onRemotePanCancelled()
            }
            if !isZoomSessionActive {
                isZoomSessionActive = true
                currentScale = 1
                currentTranslation = .zero
                parent.onZoomBegin()
            }
        }

        private func endZoomSessionIfIdle() {
            let active = pinch.state == .began || pinch.state == .changed
                || twoFingerPan.state == .began || twoFingerPan.state == .changed
                || viewModePan.state == .began || viewModePan.state == .changed
            if !active, isZoomSessionActive {
                isZoomSessionActive = false
                currentScale = 1
                currentTranslation = .zero
                parent.onZoomEnded()
            }
        }

        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer,
            shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
        ) -> Bool {
            (gestureRecognizer === pinch && otherGestureRecognizer === twoFingerPan)
                || (gestureRecognizer === twoFingerPan && otherGestureRecognizer === pinch)
        }
    }
}
#endif
