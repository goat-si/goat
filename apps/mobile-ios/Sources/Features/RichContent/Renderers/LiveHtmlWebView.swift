import Foundation
import Security
import SwiftUI

#if canImport(WebKit)
import WebKit
#endif
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Coalesces rapid `goatHeight` reports while a `live-html` block is still streaming (`!isFinal`)
/// so the parent `LazyVStack` does not suffer 60Hz height-churn layout storms, while committing
/// exact height immediately once finalized (`isFinal == true`) or revealed (`onReady`).
public struct LiveHtmlHeightCoalescer: Sendable, Equatable {
    public static let streamingDeltaThreshold: CGFloat = 8
    public static let streamingMinIntervalSeconds: TimeInterval = 0.12

    public private(set) var lastCommittedHeight: CGFloat
    public private(set) var lastCommittedAt: TimeInterval?
    public private(set) var pendingHeight: CGFloat?

    public init(initialHeight: CGFloat) {
        self.lastCommittedHeight = initialHeight
    }

    public mutating func receive(clampedHeight: CGFloat, isFinal: Bool, now: TimeInterval) -> CGFloat? {
        if isFinal {
            pendingHeight = nil
            guard abs(clampedHeight - lastCommittedHeight) >= 1 else { return nil }
            lastCommittedHeight = clampedHeight
            lastCommittedAt = now
            return clampedHeight
        }
        guard abs(clampedHeight - lastCommittedHeight) >= 1 else {
            pendingHeight = nil
            return nil
        }
        let elapsed = lastCommittedAt.map { now - $0 } ?? .greatestFiniteMagnitude
        if abs(clampedHeight - lastCommittedHeight) >= Self.streamingDeltaThreshold
            || elapsed >= Self.streamingMinIntervalSeconds
        {
            lastCommittedHeight = clampedHeight
            lastCommittedAt = now
            pendingHeight = nil
            return clampedHeight
        }
        pendingHeight = clampedHeight
        return nil
    }

    public mutating func flushPending(now: TimeInterval) -> CGFloat? {
        guard let pending = pendingHeight else { return nil }
        pendingHeight = nil
        guard abs(pending - lastCommittedHeight) >= 1 else { return nil }
        lastCommittedHeight = pending
        lastCommittedAt = now
        return pending
    }

    public mutating func reset(height: CGFloat) {
        lastCommittedHeight = height
        lastCommittedAt = nil
        pendingHeight = nil
    }
}

// MARK: - Touch gate for `sendPrompt`

/// A visual's script can call `goat.sendPrompt` whenever it likes, so a prompt goes out only right after the person's own
/// touch on the visual (RN `isRecentNativeTouch`, `LiveVisualWebView.tsx:128, 1552-1556`), once per touch.
@MainActor
final class LiveHtmlTouchGate {
    static let window: TimeInterval = 1.5
    /// Farther than this is a scroll that started on the visual, which asks for nothing.
    static let tapTravel: CGFloat = 10
    private var touchStart: CGPoint?
    private var lastTouchEnd: TimeInterval?

    /// Points are in the window, so the feed moving under the finger counts as travel.
    func touchBegan(at point: CGPoint) { touchStart = point }
    func touchMoved(to point: CGPoint) { if !isTap(endingAt: point) { touchStart = nil } }
    func touchCancelled() { touchStart = nil }

    func touchEnded(at point: CGPoint, now: TimeInterval = ProcessInfo.processInfo.systemUptime) {
        defer { touchStart = nil }
        if isTap(endingAt: point) { lastTouchEnd = now }
    }

    private func isTap(endingAt point: CGPoint) -> Bool {
        touchStart.map { hypot(point.x - $0.x, point.y - $0.y) <= Self.tapTravel } ?? false
    }

    func takePrompt(at now: TimeInterval = ProcessInfo.processInfo.systemUptime) -> Bool {
        #if canImport(UIKit)
        return consumeTouch(at: now)
        #else
        return true // Only iOS ships this view; the macOS test host has no touch.
        #endif
    }

    func consumeTouch(at now: TimeInterval) -> Bool {
        guard let last = lastTouchEnd, now >= last, now - last <= Self.window else { return false }
        lastTouchEnd = nil
        return true
    }
}

#if canImport(UIKit) && canImport(WebKit)
/// Reports finished touches on the web view above it. It never recognizes, so scrolling and links work as before.
private struct LiveHtmlTouchObserver: UIViewRepresentable {
    let gate: LiveHtmlTouchGate

    func makeUIView(context: Context) -> MarkerView { MarkerView(gate: gate) }
    func updateUIView(_ view: MarkerView, context: Context) {}
    static func dismantleUIView(_ view: MarkerView, coordinator: ()) { view.detach() }

    final class MarkerView: UIView {
        private let recognizer: TouchEndRecognizer

        init(gate: LiveHtmlTouchGate) {
            recognizer = TouchEndRecognizer(gate: gate)
            super.init(frame: .zero)
            isUserInteractionEnabled = false
            backgroundColor = .clear
            recognizer.marker = self
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { fatalError("init(coder:) is unavailable") }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            detach()
            window?.addGestureRecognizer(recognizer)
        }

        func detach() { recognizer.view?.removeGestureRecognizer(recognizer) }
    }

    final class TouchEndRecognizer: UIGestureRecognizer, UIGestureRecognizerDelegate {
        private let gate: LiveHtmlTouchGate
        weak var marker: UIView?

        init(gate: LiveHtmlTouchGate) {
            self.gate = gate
            super.init(target: nil, action: nil)
            cancelsTouchesInView = false
            delaysTouchesBegan = false
            delaysTouchesEnded = false
            delegate = self
        }

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
            guard numberOfTouches == 1, let touch = touches.first else { return gate.touchCancelled() }
            gate.touchBegan(at: touch.location(in: nil))
        }

        override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
            if let touch = touches.first { gate.touchMoved(to: touch.location(in: nil)) }
        }

        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
            if let touch = touches.first { gate.touchEnded(at: touch.location(in: nil)) }
            state = .failed
        }

        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
            gate.touchCancelled()
            state = .failed
        }

        func gestureRecognizer(_ recognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            guard let marker, let window = marker.window,
                  marker.convert(marker.bounds, to: window).contains(touch.location(in: window)) else { return false }
            var view = touch.view
            while let candidate = view, !(candidate is WKWebView) { view = candidate.superview }
            // Only this visual's layer of the window: a web view in a sheet over it is another one.
            guard let touched = view, let layer = window.subviews.last(where: { marker.isDescendant(of: $0) }) else { return false }
            return touched.isDescendant(of: layer)
        }

        func gestureRecognizer(
            _ recognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer
        ) -> Bool { true }
    }
}
#endif

// MARK: - LiveHtmlWebView (SwiftUI Container)

/// Hardened `WKWebView` container supporting `live-html`, `svg`, `html.render`, and `McpApp` fragments/URIs.
/// Enforces strict CSP, content-rule installation prior to load, isolated `.defaultClient` bridge world,
/// RN `htmlRenderTheme` CSS variables (reload-free Light/Dark sync), dynamic `goatHeight` sizing,
/// fullscreen expand, external `https://` link delegation, and bounded LRU pool reuse (`GoatWebViewLRUPolicy`).
public struct LiveHtmlWebView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale

    public let fragment: String
    public let sourceURL: URL?
    public let mode: LiveHtmlRenderMode
    public let displayMode: RichBlockDisplayMode
    public let isFinal: Bool
    public let chromeStyle: LiveHtmlChromeStyle
    public let title: String?
    public let explicitSlotID: String?
    public let minHeight: CGFloat
    public let maxHeight: CGFloat
    /// A larger fragment is not drawn. The notice in its place leads to the source.
    public let byteLimit: Int
    public let fullscreen: Bool
    public let allowedFrameDomains: [String]
    public let mcpChannel: LiveHtmlMcpChannel?
    public let onOpenExternalURL: ((URL) -> Void)?
    public let onExpand: ((LiveHtmlExpandPayload) -> Void)?
    public let onMcpAppMessage: ((McpAppBridgeMessage) -> Void)?
    /// Invoked when interactive HTML calls `window.goat.sendPrompt(...)` (`P0-06`).
    public let onSendPrompt: ((String) -> Void)?
    /// Fix on the error banner; nil hides Fix (RN `onRequestFix`).
    public let onRequestFix: ((String) -> Void)?
    /// The screen's own source view, for a fragment over `byteLimit`; nil opens the source in a sheet.
    public let onShowSource: (() -> Void)?

    @ObservedObject private var pool: LiveHtmlWebViewPoolCoordinator
    @State private var generatedSlotID: String = UUID().uuidString
    /// This view copy's claim on its pool slot.
    @State private var poolHolder = UUID()
    @State private var measuredHeight: CGFloat
    @State private var heightCoalescer: LiveHtmlHeightCoalescer
    @State private var isReady: Bool = false
    @State private var crashRecovery = LiveHtmlCrashRecovery()
    @State private var runtimeError: String?
    /// The shared core refused this text as too large.
    @State private var sizeRefusal: (fragment: String, sizes: RichRustSizeRefusal)?
    @State private var touchGate = LiveHtmlTouchGate()
    @State private var isExpandedSheetPresented = false
    @State private var reloadGeneration: Int = 0
    @State private var bridgeSecret: String = LiveHtmlSecurityPolicy.generateBridgeSecret()

    public init(
        fragment: String = "",
        sourceURL: URL? = nil,
        mode: LiveHtmlRenderMode = .liveHtml,
        displayMode: RichBlockDisplayMode = .inline,
        isFinal: Bool = true,
        chromeStyle: LiveHtmlChromeStyle = .card,
        title: String? = nil,
        slotID: String? = nil,
        minHeight: CGFloat = LiveHtmlSecurityPolicy.minContentHeight,
        maxHeight: CGFloat = LiveHtmlSecurityPolicy.defaultMaxContentHeight,
        byteLimit: Int = LiveHtmlSecurityPolicy.maxFragmentBytes,
        fullscreen: Bool = false,
        allowedFrameDomains: [String] = [],
        pool: LiveHtmlWebViewPoolCoordinator = .shared,
        mcpChannel: LiveHtmlMcpChannel? = nil,
        onOpenExternalURL: ((URL) -> Void)? = nil,
        onExpand: ((LiveHtmlExpandPayload) -> Void)? = nil,
        onMcpAppMessage: ((McpAppBridgeMessage) -> Void)? = nil,
        onSendPrompt: ((String) -> Void)? = nil,
        onRequestFix: ((String) -> Void)? = nil,
        onShowSource: (() -> Void)? = nil
    ) {
        self.fragment = fragment
        self.sourceURL = sourceURL
        self.mode = mode
        self.displayMode = displayMode
        self.isFinal = isFinal
        self.chromeStyle = chromeStyle
        self.title = title
        self.explicitSlotID = slotID
        self.minHeight = minHeight
        self.maxHeight = maxHeight
        self.byteLimit = byteLimit
        // A page of its own fills its place and holds no pool slot, as the expanded view does.
        self.fullscreen = fullscreen || chromeStyle == .document
        self.allowedFrameDomains = allowedFrameDomains
        self._pool = ObservedObject(wrappedValue: pool)
        self.mcpChannel = mcpChannel
        let cached = slotID.flatMap { pool.cachedHeight(for: $0) }
        let initial = cached ?? LiveHtmlSecurityPolicy.defaultInitialHeight
        let clampedInitial = LiveHtmlSecurityPolicy.clampContentHeight(initial, minHeight: minHeight, maxHeight: maxHeight)
        self._measuredHeight = State(initialValue: clampedInitial)
        self._heightCoalescer = State(initialValue: LiveHtmlHeightCoalescer(initialHeight: clampedInitial))
        self.onOpenExternalURL = onOpenExternalURL
        self.onExpand = onExpand
        self.onMcpAppMessage = onMcpAppMessage
        self.onSendPrompt = onSendPrompt
        self.onRequestFix = onRequestFix
        self.onShowSource = onShowSource
    }

    private var effectiveSlotID: String {
        if let explicitSlotID, !explicitSlotID.isEmpty {
            return explicitSlotID
        }
        return "\(mode.rawValue):\(generatedSlotID)"
    }

    private func localizedModeTitle(locale effectiveLocale: Locale) -> String {
        switch mode {
        case .liveHtml: return GoatL10n.sourceText("Live Visual", locale: effectiveLocale)
        case .svg: return GoatL10n.sourceText("SVG Visual", locale: effectiveLocale)
        case .htmlRender: return GoatL10n.sourceText("HTML Render", locale: effectiveLocale)
        case .mcpApp: return GoatL10n.sourceText("MCP App", locale: effectiveLocale)
        }
    }

    private func displayTitle(locale effectiveLocale: Locale) -> String {
        guard let title, !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return localizedModeTitle(locale: effectiveLocale)
        }
        return title
    }

    public var body: some View {
        if sourceURL == nil, LiveHtmlOversizeNotice.isOversized(fragment, byteLimit: byteLimit) {
            oversizeNotice()
        } else if let sizeRefusal, sizeRefusal.fragment == fragment {
            // Found out by a page that already fills the screen, so the notice brings its own margin.
            oversizeNotice(sizeRefusal.sizes)
                .padding(16)
                .frame(maxHeight: .infinity, alignment: .top)
        } else {
            visual
        }
    }

    @ViewBuilder
    private func oversizeNotice(_ refusal: RichRustSizeRefusal? = nil) -> some View {
        let notice = LiveHtmlOversizeNotice(
            title: displayTitle(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
            source: fragment, bytes: refusal?.actualBytes, byteLimit: refusal?.maxBytes ?? byteLimit, onShowSource: onShowSource
        )
        if chromeStyle == .card, !fullscreen {
            notice
                .padding(16)
                .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
        } else {
            notice
        }
    }

    private var visual: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let slotKey = effectiveSlotID
        let isSlotActive = fullscreen || pool.isActive(slotID: slotKey)
        let displayTitle = displayTitle(locale: effectiveLocale)
        let showCardChrome = !fullscreen && chromeStyle == .card

        let frameBody = ZStack {
            if !isSlotActive {
                evictedPlaceholderView(displayTitle: displayTitle, slotKey: slotKey)
            } else {
                #if canImport(WebKit)
                HardenedWebViewRepresentable(
                    fragment: fragment,
                    sourceURL: sourceURL,
                    palette: palette,
                    colorScheme: colorScheme,
                    mode: mode,
                    isFinal: isFinal,
                    fullscreen: fullscreen,
                    bridgeSecret: bridgeSecret,
                    reloadGeneration: reloadGeneration,
                    isDocument: chromeStyle == .document,
                    allowedFrameDomains: allowedFrameDomains,
                    mcpChannel: mcpChannel,
                    onHeightChange: { rawHeight in
                        guard chromeStyle != .document else { return }
                        let clamped = LiveHtmlSecurityPolicy.clampContentHeight(
                            rawHeight,
                            minHeight: minHeight,
                            maxHeight: maxHeight
                        )
                        if let committed = heightCoalescer.receive(
                            clampedHeight: clamped,
                            isFinal: isFinal,
                            now: Date().timeIntervalSinceReferenceDate
                        ) {
                            measuredHeight = committed
                            pool.recordHeight(committed, for: slotKey)
                        }
                    },
                    onReady: {
                        isReady = true
                        if let flushed = heightCoalescer.flushPending(now: Date().timeIntervalSinceReferenceDate) {
                            measuredHeight = flushed
                            pool.recordHeight(flushed, for: slotKey)
                        }
                    },
                    onOpenExternalURL: onOpenExternalURL,
                    onMcpAppMessage: { msg in
                        if case .sizeChanged(let h) = msg {
                            let clamped = LiveHtmlSecurityPolicy.clampContentHeight(h, minHeight: minHeight, maxHeight: maxHeight)
                            if let committed = heightCoalescer.receive(
                                clampedHeight: clamped,
                                isFinal: isFinal,
                                now: Date().timeIntervalSinceReferenceDate
                            ) {
                                measuredHeight = committed
                                pool.recordHeight(committed, for: slotKey)
                            }
                        } else if case .openLink(let url) = msg {
                            onOpenExternalURL?(url)
                        } else if case .sendPrompt(let prompt) = msg {
                            if touchGate.takePrompt() { onSendPrompt?(prompt) }
                        }
                        onMcpAppMessage?(msg)
                    },
                    onProcessTerminated: {
                        // RN reloads a crashed visual up to three times, then shows the banner (LiveVisualWebView.tsx:1491-1510).
                        switch crashRecovery.processTerminated() {
                        case .reload:
                            isReady = false
                            bridgeSecret = LiveHtmlSecurityPolicy.generateBridgeSecret()
                            reloadGeneration += 1
                        case .showError(let message):
                            runtimeError = message
                        }
                    },
                    onRuntimeError: { runtimeError = $0 },
                    onSizeRefused: { sizeRefusal = (fragment, $0) }
                )
                // Recreate WKWebView + WKWebViewConfiguration whenever mode/sourceURL/reloadGeneration changes
                // so construction-only rules (static SVG vs interactive vs asset URI vs MCP relay) always match.
                .id("\(mode.rawValue):\(sourceURL?.absoluteString ?? "inline"):\(reloadGeneration)")
                .opacity(isReady ? 1.0 : 0.0)
                .animation(.easeOut(duration: 0.14), value: isReady)
                #if canImport(UIKit)
                .background(LiveHtmlTouchObserver(gate: touchGate))
                #endif

                if !isReady {
                    ProgressView()
                        .tint(palette.primary.color)
                }
                #else
                Text(GoatL10n.sourceText("WebKit rendering is unavailable on this platform.", locale: effectiveLocale))
                    .font(.system(size: 13, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(14)
                #endif
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: fullscreen ? nil : measuredHeight)
        .frame(maxHeight: fullscreen ? .infinity : nil)
        .background(showCardChrome ? palette.card.color : Color.clear)

        return VStack(alignment: .leading, spacing: 6) {
            if showCardChrome {
                // RN `LiveVisualWebView.tsx:1770-1800`: title + circular bordered expand button above the framed visual.
                VStack(alignment: .leading, spacing: 4) {
                    headerBar(displayTitle: displayTitle)
                    frameBody
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                }
            } else {
                frameBody
            }
            if let runtimeError {
                LiveHtmlErrorBanner(message: runtimeError, onFix: onRequestFix) { self.runtimeError = nil }
                    .padding(chromeStyle == .document ? [.horizontal, .bottom] : [], 12)
            }
        }
        .sheet(isPresented: $isExpandedSheetPresented) {
            expandedSheet(displayTitle: displayTitle)
        }
        .onAppear {
            if !fullscreen {
                pool.acquire(slotID: slotKey, holder: poolHolder)
            }
        }
        // A visual that leaves the screen frees its pool place, as RN unregisters an unmounted slot (#6703 review P2-3).
        .onDisappear {
            if !fullscreen {
                pool.release(slotID: slotKey, holder: poolHolder)
            }
        }
        // P17C-11: report viewport visibility so a paused visual re-acquires after a 120 ms debounce when scrolled back
        // on screen, and cancels if scrolled away again (RN `widgetWebViewLru.ts:13,156-175`).
        .onScrollVisibilityChange(threshold: 0.01) { isVisible in
            if !fullscreen {
                pool.reportVisibility(slotID: slotKey, holder: poolHolder, isVisible: isVisible)
            }
        }
        .onChange(of: isSlotActive) { _, active in
            if !active {
                isReady = false
            }
        }
        .onChange(of: fragment) {
            // A page is loaded anew, so what the old one reported is over.
            guard chromeStyle == .document else { return }
            runtimeError = nil
            isReady = false
        }
        .onChange(of: isFinal) { _, final in
            if final, let flushed = heightCoalescer.flushPending(now: Date().timeIntervalSinceReferenceDate) {
                measuredHeight = flushed
                pool.recordHeight(flushed, for: slotKey)
            }
        }
        .onChange(of: slotKey) { oldSlot, newSlot in
            if !fullscreen {
                isReady = false
                pool.release(slotID: oldSlot, holder: poolHolder)
                pool.acquire(slotID: newSlot, holder: poolHolder)
                if let cached = pool.cachedHeight(for: newSlot) {
                    let clamped = LiveHtmlSecurityPolicy.clampContentHeight(cached, minHeight: minHeight, maxHeight: maxHeight)
                    measuredHeight = clamped
                    heightCoalescer.reset(height: clamped)
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(GoatL10n.sourceText("\(displayTitle) sandboxed visual", locale: effectiveLocale))
    }

    private func headerBar(displayTitle: String) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let headerLabel = displayMode == .wide ? GoatL10n.sourceText("\(displayTitle) (Wide)", locale: effectiveLocale) : displayTitle
        return HStack(spacing: 8) {
            Text(headerLabel)
                .font(.system(size: 12, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            Spacer(minLength: 8)
            // RN always offers Expand as a circular bordered button and opens a page sheet with Done (LiveVisualWebView.tsx:1779-1794, :1862-1882).
            Button {
                if let onExpand {
                    onExpand(LiveHtmlExpandPayload(title: displayTitle, mode: mode, fragment: fragment, sourceURL: sourceURL))
                } else {
                    isExpandedSheetPresented = true
                }
            } label: {
                Image(systemName: "arrow.up.left.and.arrow.down.right")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .background(palette.card.color, in: Circle())
                    .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.sourceText("Expand \(displayTitle)", locale: effectiveLocale))
        }
    }

    private func evictedPlaceholderView(displayTitle: String, slotKey: String) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return Button {
            isReady = false
            pool.acquire(slotID: slotKey, holder: poolHolder)
        } label: {
            VStack(spacing: 4) {
                Text(displayTitle)
                    .font(.system(size: 14, weight: GoatL10n.fontWeight(for: .medium, locale: effectiveLocale)))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Text(GoatL10n.sourceText("Tap or scroll to restore visual", locale: effectiveLocale))
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.card.color)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatL10n.sourceText("Restore \(displayTitle)", locale: effectiveLocale))
    }

    /// Builds the fullscreen expanded `LiveHtmlWebView`, preserving interactive callbacks (`onSendPrompt`,
    /// `onMcpAppMessage`, `mcpChannel`, `onOpenExternalURL`, `onRequestFix`) (`S2-P1-4`).
    func makeExpandedWebView() -> LiveHtmlWebView {
        LiveHtmlWebView(
            fragment: fragment,
            sourceURL: sourceURL,
            mode: mode,
            isFinal: isFinal,
            chromeStyle: .embedded,
            title: title,
            byteLimit: byteLimit,
            fullscreen: true,
            allowedFrameDomains: allowedFrameDomains,
            mcpChannel: mcpChannel,
            onOpenExternalURL: onOpenExternalURL,
            onMcpAppMessage: onMcpAppMessage,
            onSendPrompt: onSendPrompt,
            onRequestFix: onRequestFix,
            onShowSource: onShowSource
        )
    }

    /// The expanded visual in a page sheet with its title and Done (RN `LiveVisualWebView.tsx:1862-1882`).
    private func expandedSheet(displayTitle: String) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return NavigationStack {
            makeExpandedWebView()
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(displayTitle)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(GoatL10n.sourceText("Done", locale: effectiveLocale)) { isExpandedSheetPresented = false }
                        .accessibilityLabel(GoatL10n.sourceText("Close \(displayTitle)", locale: effectiveLocale))
                }
            }
        }
        .presentationSizing(.page)
    }
}

