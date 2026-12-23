import Foundation
import SwiftUI
#if canImport(WebKit)
import WebKit
#endif
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif
#if canImport(WebKit)
@MainActor
final class LiveHtmlWebViewCoordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler {
    var mode: LiveHtmlRenderMode
    var sourceURL: URL?
    var bridgeSecret: String
    var allowedFrameDomains: [String]
    var mcpChannel: LiveHtmlMcpChannel?
    let mcpAttachmentID = UUID()
    var onHeightChange: (CGFloat) -> Void
    var onReady: () -> Void
    var onOpenExternalURL: ((URL) -> Void)?
    var onMcpAppMessage: ((McpAppBridgeMessage) -> Void)?
    var onProcessTerminated: () -> Void
    var onRuntimeError: ((String) -> Void)?
    var onSizeRefused: ((RichRustSizeRefusal) -> Void)?
    /// The shared core's answer for an artifact: its page, or a refusal.
    var artifactEnvelope: (String, GoatColorPalette, ColorScheme) -> String? = {
        RustRichContentBridge.artifactEnvelope(html: $0, palette: $1, colorScheme: $2)
    }

    private var rulesInstalled: Bool = false
    private var rulesFailed: Bool = false
    private var pendingLoadAction: (() -> Void)?
    private var didStartInitialLoad: Bool = false
    private var didFinishNavigation: Bool = false
    private var pendingFragmentPatch: (fragment: String, isFinal: Bool)?
    private var pendingThemeUpdate: (palette: GoatColorPalette, colorScheme: ColorScheme)?
    private var latestPalette: GoatColorPalette = .light
    private var latestColorScheme: ColorScheme = .light
    private var lastLoadedMode: LiveHtmlRenderMode?
    private var lastLoadedSourceURL: URL?
    private var lastLoadedGeneration: Int = -1
    private var lastFragment: String = ""
    private var lastIsFinal: Bool = true
    private var lastThemeSignature: String = ""
    private var streamingPatchTask: Task<Void, Never>?
    private var lastStreamingPatchAt: Date?
    private var showsDocument = false
    static let streamingPatchCoalesceIntervalMs: UInt64 = 64

    func cancelPendingStreamingPatch() {
        streamingPatchTask?.cancel()
        streamingPatchTask = nil
    }

    init(
        mode: LiveHtmlRenderMode,
        sourceURL: URL?,
        bridgeSecret: String,
        allowedFrameDomains: [String],
        mcpChannel: LiveHtmlMcpChannel?,
        onHeightChange: @escaping (CGFloat) -> Void,
        onReady: @escaping () -> Void,
        onOpenExternalURL: ((URL) -> Void)?,
        onMcpAppMessage: ((McpAppBridgeMessage) -> Void)?,
        onProcessTerminated: @escaping () -> Void
    ) {
        self.mode = mode
        self.sourceURL = sourceURL
        self.bridgeSecret = bridgeSecret
        self.allowedFrameDomains = allowedFrameDomains
        self.mcpChannel = mcpChannel
        self.onHeightChange = onHeightChange
        self.onReady = onReady
        self.onOpenExternalURL = onOpenExternalURL
        self.onMcpAppMessage = onMcpAppMessage
        self.onProcessTerminated = onProcessTerminated
    }

    /// Compiles and installs `GoatWebViewSecurity.blockExternalNetworkRuleListJSON` BEFORE any load executes.
    /// Fails closed if the content rule store is unavailable or rule compilation fails.
    func installContentRulesIfNeeded(on controller: WKUserContentController) {
        guard !rulesInstalled, !rulesFailed else { return }
        guard let store = WKContentRuleListStore.default() else {
            rulesFailed = true
            pendingLoadAction = nil
            onProcessTerminated()
            return
        }
        store.compileContentRuleList(
            forIdentifier: GoatWebViewSecurity.ruleListIdentifier,
            encodedContentRuleList: GoatWebViewSecurity.blockExternalNetworkRuleListJSON
        ) { [weak self] ruleList, error in
            Task { @MainActor [weak self] in
                guard let self else { return }
                guard error == nil, let ruleList else {
                    self.rulesFailed = true
                    self.pendingLoadAction = nil
                    self.onProcessTerminated()
                    return
                }
                controller.add(ruleList)
                self.rulesInstalled = true
                self.flushPendingLoad()
            }
        }
    }

    func markContentRulesReadyWithoutNetworkBlock() {
        rulesInstalled = true
        flushPendingLoad()
    }

    /// Synchronizes content and theme without reloading `WKWebView` when only theme or streaming fragment changes.
    /// Queues updates that arrive before `webView(_:didFinish:)` so early updates are never dropped.
    func sync(
        webView: WKWebView,
        fragment: String,
        sourceURL: URL?,
        palette: GoatColorPalette,
        colorScheme: ColorScheme,
        mode: LiveHtmlRenderMode,
        isFinal: Bool,
        fullscreen: Bool,
        reloadGeneration: Int,
        isDocument: Bool = false
    ) {
        guard !rulesFailed else { return }
        showsDocument = isDocument
        latestPalette = palette
        latestColorScheme = colorScheme

        let themeSignature = "\(colorScheme == .dark ? "dark" : "light"):\(palette.screen.hexString):\(palette.card.hexString):\(palette.foreground.hexString):\(palette.focus.hexString)"
        let needsFullLoad = !didStartInitialLoad
            || lastLoadedMode != mode
            || lastLoadedSourceURL != sourceURL
            || lastLoadedGeneration != reloadGeneration
            // A page of its own is loaded, never patched into a shell.
            || (isDocument && lastFragment != fragment)

        if needsFullLoad {
            didFinishNavigation = false
            pendingFragmentPatch = nil
            pendingThemeUpdate = nil
            cancelPendingStreamingPatch()

            let capturedFragment = fragment
            let capturedSourceURL = sourceURL
            let capturedMode = mode
            let capturedIsFinal = isFinal
            let capturedPalette = palette
            let capturedScheme = colorScheme
            let capturedSecret = bridgeSecret
            let capturedFullscreen = fullscreen
            let capturedGeneration = reloadGeneration
            let capturedThemeSig = themeSignature

            let loadBlock: () -> Void = { [weak self, weak webView] in
                guard let self, let webView, !self.rulesFailed else { return }
                self.didStartInitialLoad = true
                self.lastLoadedMode = capturedMode
                self.lastLoadedSourceURL = capturedSourceURL
                self.lastLoadedGeneration = capturedGeneration
                self.lastFragment = capturedFragment
                self.lastIsFinal = capturedIsFinal
                self.lastThemeSignature = capturedThemeSig

                if (capturedMode == .htmlRender || capturedMode == .mcpApp),
                   let uri = capturedSourceURL {
                    guard LiveHtmlSecurityPolicy.isValidAssetSourceURL(uri) else {
                        self.onProcessTerminated()
                        return
                    }
                    webView.load(URLRequest(url: uri))
                } else if isDocument {
                    let answer = self.artifactEnvelope(capturedFragment, capturedPalette, capturedScheme)
                    let corePage = answer.flatMap { LiveHtmlDocumentBuilder.corePage($0, for: capturedFragment) }
                    // Refused is refused: building the page here anyway would go around the limit.
                    if corePage == nil, let refusal = answer.flatMap(RustRichContentBridge.decodeSizeRefusal) {
                        // A later load runs while SwiftUI updates the view, where its state must not change.
                        Task { @MainActor [weak self] in self?.onSizeRefused?(refusal) }
                        return
                    }
                    let page = corePage ?? LiveHtmlDocumentBuilder.buildArtifactDocument(html: capturedFragment, colorScheme: capturedScheme)
                    webView.loadHTMLString(page, baseURL: URL(string: "about:blank"))
                } else {
                    // Load inert bootstrap shell first and funnel all content (initial + streaming + finalization)
                    // through the single DOM-reconciling patch path on `didFinish` so non-final frames never run
                    // scripts prematurely and finalized frames execute scripts strictly once while preserving DOM state.
                    self.pendingFragmentPatch = (capturedFragment, capturedIsFinal)
                    let shellDoc = LiveHtmlDocumentBuilder.buildDocument(
                        fragment: "",
                        mode: capturedMode,
                        palette: capturedPalette,
                        colorScheme: capturedScheme,
                        bridgeSecret: capturedSecret,
                        fullscreen: capturedFullscreen,
                        isFinal: false
                    )
                    webView.loadHTMLString(shellDoc, baseURL: URL(string: "about:blank"))
                }
            }

            if rulesInstalled {
                loadBlock()
            } else {
                pendingLoadAction = loadBlock
            }
            return
        }

        // Reload-free streaming fragment patch (queued if navigation is still in-flight;
        // coalesced while `!isFinal` so 60Hz token bursts don't thrash WKWebView DOM layout,
        // and flushed immediately when `isFinal == true`).
        if (lastFragment != fragment || lastIsFinal != isFinal), sourceURL == nil {
            lastFragment = fragment
            lastIsFinal = isFinal
            if didFinishNavigation {
                applyOrCoalesceFragmentPatch(webView: webView, fragment: fragment, mode: mode, isFinal: isFinal)
            } else {
                pendingFragmentPatch = (fragment, isFinal)
            }
        }

        // Reload-free Light/Dark theme synchronization (queued if navigation is still in-flight).
        if lastThemeSignature != themeSignature {
            lastThemeSignature = themeSignature
            // An artifact keeps its own colors, as on the web. It can follow `prefers-color-scheme`.
            if isDocument { return }
            if didFinishNavigation {
                let themeScript = LiveHtmlDocumentBuilder.buildThemeUpdateScript(palette: palette, colorScheme: colorScheme)
                webView.evaluateJavaScript(themeScript, in: nil, in: .defaultClient)
            } else {
                pendingThemeUpdate = (palette, colorScheme)
            }
        }
    }

    private func applyOrCoalesceFragmentPatch(
        webView: WKWebView,
        fragment: String,
        mode: LiveHtmlRenderMode,
        isFinal: Bool
    ) {
        if isFinal {
            cancelPendingStreamingPatch()
            lastStreamingPatchAt = Date()
            let patchScript = LiveHtmlDocumentBuilder.buildFragmentPatchScript(
                fragment: fragment,
                mode: mode,
                isFinal: true
            )
            webView.evaluateJavaScript(patchScript, in: nil, in: .defaultClient)
            return
        }
        let now = Date()
        let interval = Double(Self.streamingPatchCoalesceIntervalMs) / 1_000.0
        if let last = lastStreamingPatchAt, now.timeIntervalSince(last) < interval {
            // Fixed-window throttle (no debounce starvation): reuse an already-scheduled trailing
            // task which reads the latest `self.lastFragment` / `self.lastIsFinal` on wake.
            guard streamingPatchTask == nil else { return }
            let remainingNs = max(1_000_000, UInt64(((interval - now.timeIntervalSince(last)) * 1_000_000_000).rounded()))
            streamingPatchTask = Task { @MainActor [weak self, weak webView] in
                try? await Task.sleep(nanoseconds: remainingNs)
                guard !Task.isCancelled, let self, let webView, self.didFinishNavigation else { return }
                self.streamingPatchTask = nil
                self.lastStreamingPatchAt = Date()
                let script = LiveHtmlDocumentBuilder.buildFragmentPatchScript(
                    fragment: self.lastFragment,
                    mode: self.mode,
                    isFinal: self.lastIsFinal
                )
                webView.evaluateJavaScript(script, in: nil, in: .defaultClient)
            }
        } else {
            cancelPendingStreamingPatch()
            lastStreamingPatchAt = now
            let patchScript = LiveHtmlDocumentBuilder.buildFragmentPatchScript(
                fragment: fragment,
                mode: mode,
                isFinal: false
            )
            webView.evaluateJavaScript(patchScript, in: nil, in: .defaultClient)
        }
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        didFinishNavigation = true
        // The bridge says so too, unless the page wrote itself anew while it loaded and took the bridge's listeners with it.
        if showsDocument { onReady() }

        // Always sync initial theme into asset-backed `html.render` / `mcp-app` documents on load finish.
        if sourceURL != nil {
            let themeScript = LiveHtmlDocumentBuilder.buildThemeUpdateScript(
                palette: latestPalette,
                colorScheme: latestColorScheme
            )
            webView.evaluateJavaScript(themeScript, in: nil, in: .defaultClient)
            pendingThemeUpdate = nil
        }

        if let queuedPatch = pendingFragmentPatch, sourceURL == nil {
            pendingFragmentPatch = nil
            let patchScript = LiveHtmlDocumentBuilder.buildFragmentPatchScript(
                fragment: queuedPatch.fragment,
                mode: mode,
                isFinal: queuedPatch.isFinal
            )
            webView.evaluateJavaScript(patchScript, in: nil, in: .defaultClient)
        }

        if let queuedTheme = pendingThemeUpdate {
            pendingThemeUpdate = nil
            let themeScript = LiveHtmlDocumentBuilder.buildThemeUpdateScript(
                palette: queuedTheme.palette,
                colorScheme: queuedTheme.colorScheme
            )
            webView.evaluateJavaScript(themeScript, in: nil, in: .defaultClient)
        }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: any Error) {
        handleNavigationFailure(error)
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: any Error) {
        handleNavigationFailure(error)
    }

    private func handleNavigationFailure(_ error: any Error) {
        let nsError = error as NSError
        if nsError.domain == NSURLErrorDomain && nsError.code == NSURLErrorCancelled {
            return
        }
        onProcessTerminated()
    }

    private func flushPendingLoad() {
        guard let action = pendingLoadAction else { return }
        pendingLoadAction = nil
        action()
    }

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage
    ) {
        guard let body = message.body as? [String: Any],
              let secret = body["secret"] as? String,
              LiveHtmlSecurityPolicy.constantTimeEqual(secret, bridgeSecret) else {
            return
        }

        switch message.name {
        case LiveHtmlSecurityPolicy.heightHandlerName:
            if let heightNumber = body["height"] as? NSNumber {
                onHeightChange(CGFloat(heightNumber.doubleValue))
            }
        case LiveHtmlSecurityPolicy.readyHandlerName:
            if (body["ready"] as? Bool) == true {
                onReady()
            }
        case LiveHtmlSecurityPolicy.openLinkHandlerName:
            if let href = body["href"] as? String,
               let url = URL(string: href),
               LiveHtmlSecurityPolicy.isSafeExternalHttpsURL(url) {
                onOpenExternalURL?(url)
            }
        case LiveHtmlSecurityPolicy.mcpAppHandlerName:
            if let payload = body["message"] as? [String: Any],
               let parsed = LiveHtmlSecurityPolicy.parseMcpAppMessage(payload) {
                onMcpAppMessage?(parsed)
            }
        case LiveHtmlSecurityPolicy.runtimeErrorHandlerName:
            onRuntimeError?(LiveHtmlRuntimeError.message(fromBridgeBody: body))
        default:
            break
        }
    }

    func webView(
        _ webView: WKWebView,
        decidePolicyFor navigationAction: WKNavigationAction,
        decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
    ) {
        let isMainFrame = navigationAction.targetFrame?.isMainFrame ?? true
        let isUserLink = navigationAction.navigationType == .linkActivated
        let decision = LiveHtmlSecurityPolicy.navigationDecision(
            for: navigationAction.request.url,
            isMainFrame: isMainFrame,
            isUserLinkActivated: isUserLink,
            mode: mode,
            sourceURL: sourceURL,
            allowedFrameDomains: allowedFrameDomains
        )
        switch decision {
        case .allow:
            decisionHandler(.allow)
        case .openExternal(let url):
            onOpenExternalURL?(url)
            decisionHandler(.cancel)
        case .block:
            decisionHandler(.cancel)
        }
    }

    func webView(
        _ webView: WKWebView,
        createWebViewWith configuration: WKWebViewConfiguration,
        for navigationAction: WKNavigationAction,
        windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
        if navigationAction.navigationType == .linkActivated,
           let url = navigationAction.request.url,
           LiveHtmlSecurityPolicy.isSafeExternalHttpsURL(url) {
            onOpenExternalURL?(url)
        }
        return nil
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        onProcessTerminated()
    }
}


#if canImport(UIKit)
struct HardenedWebViewRepresentable: UIViewRepresentable {
    let fragment: String
    let sourceURL: URL?
    let palette: GoatColorPalette
    let colorScheme: ColorScheme
    let mode: LiveHtmlRenderMode
    let isFinal: Bool
    let fullscreen: Bool
    let bridgeSecret: String
    let reloadGeneration: Int
    /// The fragment is a page of its own (`LiveHtmlChromeStyle.document`).
    var isDocument = false
    let allowedFrameDomains: [String]
    let mcpChannel: LiveHtmlMcpChannel?
    let onHeightChange: (CGFloat) -> Void
    let onReady: () -> Void
    let onOpenExternalURL: ((URL) -> Void)?
    let onMcpAppMessage: ((McpAppBridgeMessage) -> Void)?
    let onProcessTerminated: () -> Void
    var onRuntimeError: ((String) -> Void)? = nil
    var onSizeRefused: ((RichRustSizeRefusal) -> Void)? = nil

    func makeCoordinator() -> LiveHtmlWebViewCoordinator {
        LiveHtmlWebViewCoordinator(
            mode: mode,
            sourceURL: sourceURL,
            bridgeSecret: bridgeSecret,
            allowedFrameDomains: allowedFrameDomains,
            mcpChannel: mcpChannel,
            onHeightChange: onHeightChange,
            onReady: onReady,
            onOpenExternalURL: onOpenExternalURL,
            onMcpAppMessage: onMcpAppMessage,
            onProcessTerminated: onProcessTerminated
        )
    }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = makeHardenedConfiguration(
            coordinator: context.coordinator,
            bridgeSecret: bridgeSecret,
            mode: mode,
            sourceURL: sourceURL,
            isDocument: isDocument
        )
        configuration.allowsInlineMediaPlayback = true

        let webView = WKWebView(frame: .zero, configuration: configuration)
        webView.navigationDelegate = context.coordinator
        webView.uiDelegate = context.coordinator
        // A page of its own is drawn on a browser's canvas: one without a background must not show the app's behind its text.
        if !isDocument {
            webView.isOpaque = false
            webView.backgroundColor = .clear
            webView.scrollView.backgroundColor = .clear
        }
        webView.scrollView.bounces = fullscreen
        webView.allowsBackForwardNavigationGestures = false
        mcpChannel?.attach(id: context.coordinator.mcpAttachmentID) { [weak webView] script in
            webView?.evaluateJavaScript(script, in: nil, in: .page)
        }
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        let coordinator = context.coordinator
        coordinator.mode = mode
        coordinator.sourceURL = sourceURL
        coordinator.bridgeSecret = bridgeSecret
        coordinator.allowedFrameDomains = allowedFrameDomains
        if coordinator.mcpChannel !== mcpChannel {
            coordinator.mcpChannel?.detach(id: coordinator.mcpAttachmentID)
            coordinator.mcpChannel = mcpChannel
            mcpChannel?.attach(id: coordinator.mcpAttachmentID) { [weak webView] script in
                webView?.evaluateJavaScript(script, in: nil, in: .page)
            }
        }
        coordinator.onHeightChange = onHeightChange
        coordinator.onReady = onReady
        coordinator.onOpenExternalURL = onOpenExternalURL
        coordinator.onMcpAppMessage = onMcpAppMessage
        coordinator.onProcessTerminated = onProcessTerminated
        coordinator.onRuntimeError = onRuntimeError
        coordinator.onSizeRefused = onSizeRefused

        coordinator.sync(
            webView: webView,
            fragment: fragment,
            sourceURL: sourceURL,
            palette: palette,
            colorScheme: colorScheme,
            mode: mode,
            isFinal: isFinal,
            fullscreen: fullscreen,
            reloadGeneration: reloadGeneration,
            isDocument: isDocument
        )
    }

    static func dismantleUIView(_ webView: WKWebView, coordinator: LiveHtmlWebViewCoordinator) {
        coordinator.cancelPendingStreamingPatch()
        cleanupHardenedWebView(webView, coordinator: coordinator)
    }
}
#elseif canImport(AppKit)
struct HardenedWebViewRepresentable: NSViewRepresentable {
    let fragment: String
    let sourceURL: URL?
    let palette: GoatColorPalette
    let colorScheme: ColorScheme
    let mode: LiveHtmlRenderMode
    let isFinal: Bool
    let fullscreen: Bool
    let bridgeSecret: String
    let reloadGeneration: Int
    /// The fragment is a page of its own (`LiveHtmlChromeStyle.document`).
    var isDocument = false
    let allowedFrameDomains: [String]
    let mcpChannel: LiveHtmlMcpChannel?
    let onHeightChange: (CGFloat) -> Void
    let onReady: () -> Void
    let onOpenExternalURL: ((URL) -> Void)?
    let onMcpAppMessage: ((McpAppBridgeMessage) -> Void)?
    let onProcessTerminated: () -> Void
    var onRuntimeError: ((String) -> Void)? = nil
    var onSizeRefused: ((RichRustSizeRefusal) -> Void)? = nil

    func makeCoordinator() -> LiveHtmlWebViewCoordinator {
        LiveHtmlWebViewCoordinator(
            mode: mode,
            sourceURL: sourceURL,
            bridgeSecret: bridgeSecret,
            allowedFrameDomains: allowedFrameDomains,
            mcpChannel: mcpChannel,
            onHeightChange: onHeightChange,
            onReady: onReady,
            onOpenExternalURL: onOpenExternalURL,
            onMcpAppMessage: onMcpAppMessage,
            onProcessTerminated: onProcessTerminated
        )
    }

    func makeNSView(context: Context) -> WKWebView {
        let configuration = makeHardenedConfiguration(
            coordinator: context.coordinator,
            bridgeSecret: bridgeSecret,
            mode: mode,
            sourceURL: sourceURL,
            isDocument: isDocument
        )

        let webView = WKWebView(frame: .zero, configuration: configuration)
        webView.navigationDelegate = context.coordinator
        webView.uiDelegate = context.coordinator
        if !isDocument { webView.setValue(false, forKey: "drawsBackground") }
        mcpChannel?.attach(id: context.coordinator.mcpAttachmentID) { [weak webView] script in
            webView?.evaluateJavaScript(script, in: nil, in: .page)
        }
        return webView
    }

    func updateNSView(_ webView: WKWebView, context: Context) {
        let coordinator = context.coordinator
        coordinator.mode = mode
        coordinator.sourceURL = sourceURL
        coordinator.bridgeSecret = bridgeSecret
        coordinator.allowedFrameDomains = allowedFrameDomains
        if coordinator.mcpChannel !== mcpChannel {
            coordinator.mcpChannel?.detach(id: coordinator.mcpAttachmentID)
            coordinator.mcpChannel = mcpChannel
            mcpChannel?.attach(id: coordinator.mcpAttachmentID) { [weak webView] script in
                webView?.evaluateJavaScript(script, in: nil, in: .page)
            }
        }
        coordinator.onHeightChange = onHeightChange
        coordinator.onReady = onReady
        coordinator.onOpenExternalURL = onOpenExternalURL
        coordinator.onMcpAppMessage = onMcpAppMessage
        coordinator.onProcessTerminated = onProcessTerminated
        coordinator.onRuntimeError = onRuntimeError
        coordinator.onSizeRefused = onSizeRefused

        coordinator.sync(
            webView: webView,
            fragment: fragment,
            sourceURL: sourceURL,
            palette: palette,
            colorScheme: colorScheme,
            mode: mode,
            isFinal: isFinal,
            fullscreen: fullscreen,
            reloadGeneration: reloadGeneration,
            isDocument: isDocument
        )
    }

    static func dismantleNSView(_ webView: WKWebView, coordinator: LiveHtmlWebViewCoordinator) {
        coordinator.cancelPendingStreamingPatch()
        cleanupHardenedWebView(webView, coordinator: coordinator)
    }
}
#endif
#endif
