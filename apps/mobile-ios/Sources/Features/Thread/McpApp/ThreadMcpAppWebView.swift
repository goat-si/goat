#if canImport(WebKit)
import Foundation
import SwiftUI
import WebKit

/// One app document's web view and the WebKit side of its relay. It owns at most one `WKWebView`; the runtime makes a new
/// coordinator for every document, so a restart always gets a fresh view (`ThreadMcpAppWebContainer`).
@MainActor
final class ThreadMcpAppWebCoordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler {
    static func mediaDecision(_ type: WKMediaCaptureType, permissions: GoatMcpAppPermissions?) -> WKPermissionDecision {
        guard let permissions else { return .deny }
        switch type {
        case .camera: return permissions.camera ? .prompt : .deny
        case .microphone: return permissions.microphone ? .prompt : .deny
        case .cameraAndMicrophone: return permissions.camera && permissions.microphone ? .prompt : .deny
        @unknown default: return .deny
        }
    }
    let asset: URL
    let secret: String
    let generation: Int
    let permissions: GoatMcpAppPermissions?
    /// Only the demo client may load an inline `data:` document.
    let allowsInlineDocument: Bool
    var onMessage: (Data, Bool) -> Void
    var onNavigated: () -> Void
    var onTerminated: () -> Void
    var onLoaded: () -> Void
    var onFailed: () -> Void
    var onRejected: (Any?, ThreadMcpAppHost.Rejection) -> Void
    private(set) var webView: WKWebView?

    init(asset: URL, secret: String, generation: Int, permissions: GoatMcpAppPermissions? = nil, allowsInlineDocument: Bool = false, onMessage: @escaping (Data, Bool) -> Void,
         onNavigated: @escaping () -> Void, onTerminated: @escaping () -> Void, onLoaded: @escaping () -> Void = {},
         onFailed: @escaping () -> Void = {}, onRejected: @escaping (Any?, ThreadMcpAppHost.Rejection) -> Void = { _, _ in }) {
        self.asset = asset; self.secret = secret; self.generation = generation; self.permissions = permissions; self.allowsInlineDocument = allowsInlineDocument
        self.onMessage = onMessage; self.onNavigated = onNavigated; self.onTerminated = onTerminated
        self.onLoaded = onLoaded; self.onFailed = onFailed; self.onRejected = onRejected
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard Self.acceptsSender(name: message.name, frameURL: message.frameInfo.request.url,
                                 sameWebView: message.webView != nil && message.webView === webView) else { return }
        receive(body: message.body, isMainFrame: message.frameInfo.isMainFrame)
    }

    /// Only this relay's handler, from this document's own web view and its blank outer page (independent review P2-2).
    static func acceptsSender(name: String, frameURL: URL?, sameWebView: Bool) -> Bool {
        name == "mcpRelay" && sameWebView && frameURL?.absoluteString == "about:blank"
    }

    /// The isolated relay's envelope: only from the outer document, with this document's secret and generation.
    func receive(body: Any, isMainFrame: Bool) {
        guard isMainFrame, let body = body as? [String: Any], ThreadMcpAppDocument.hasSecret(body["secret"], secret),
              ThreadMcpAppDocument.isGeneration(body["generation"], generation),
              ThreadMcpAppDocument.isTrue(body["source"]) else { return }
        if ThreadMcpAppDocument.isTrue(body["navigated"]) { onNavigated(); return }
        if ThreadMcpAppDocument.isTrue(body["loaded"]) { onLoaded(); return }
        if let rejected = body["rejected"] as? String {
            // The relay bounds the id; it is bounded again here, and a missing or oversized one answers as `null`.
            let id = ThreadMcpAppHost.requestID(body["id"])
            switch rejected {
            case "too-large": onRejected(id, .tooLarge)
            case "not-json": onRejected(id, .notJSON)
            default: break
            }
            return
        }
        // The page is untrusted: an oversized message is refused here too, before it becomes Data (UTF-8 bytes are never
        // fewer than UTF-16 units, so the O(1) length settles most cases).
        if let json = body["json"] as? String,
           (json as NSString).length > ThreadMcpAppHost.maxMessageBytes || json.utf8.count > ThreadMcpAppHost.maxMessageBytes {
            onRejected(nil, .tooLarge)
            return
        }
        guard let data = ThreadMcpAppDocument.accept(body, secret: secret, generation: generation) else { return }
        onMessage(data, ThreadMcpAppDocument.isTrue(body["active"]))
    }

    /// The outer blank document in the main frame, the exact minted asset in the app's frame; nothing else.
    func allowsNavigation(to url: URL, mainFrame: Bool, newWindow: Bool, download: Bool) -> Bool {
        guard !newWindow, !download,
              ThreadMcpAppDocument.allowsNavigation(url, asset: asset, allowsInlineDocument: allowsInlineDocument) else { return false }
        return !mainFrame || url.absoluteString == "about:blank"
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void) {
        guard let url = action.request.url,
              allowsNavigation(to: url, mainFrame: action.targetFrame?.isMainFrame == true,
                               newWindow: action.targetFrame == nil, download: action.shouldPerformDownload) else {
            decisionHandler(.cancel); return
        }
        decisionHandler(.allow)
    }

    /// An expired or refused asset (HTTP 400 and up) or a body WebKit cannot show is cancelled and reported (RN `onHttpError`,
    /// `McpAppWebView.tsx:757`).
    func responsePolicy(_ response: URLResponse, canShowMIMEType: Bool) -> WKNavigationResponsePolicy {
        if let http = response as? HTTPURLResponse, http.statusCode >= 400 { onFailed(); return .cancel }
        guard canShowMIMEType else { onFailed(); return .cancel }
        return .allow
    }

    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse,
                 decisionHandler: @escaping @MainActor (WKNavigationResponsePolicy) -> Void) {
        decisionHandler(responsePolicy(response.response, canShowMIMEType: response.canShowMIMEType))
    }
    // RN `onError` (`McpAppWebView.tsx:756`); a load WebKit cancelled for a newer one is not a failure.
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: any Error) {
        if !Self.isCancellation(error) { onFailed() }
    }
    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: any Error) {
        if !Self.isCancellation(error) { onFailed() }
    }
    static func isCancellation(_ error: any Error) -> Bool {
        let error = error as NSError
        return error.domain == NSURLErrorDomain && error.code == NSURLErrorCancelled
    }
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? { nil }
    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void) { decisionHandler(Self.mediaDecision(type, permissions: permissions)) }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { onTerminated() }

    func post(_ data: Data) {
        guard let json = String(data: data, encoding: .utf8) else { return }
        webView?.evaluateJavaScript("window.__goatMcpPost?.(\(json))", in: nil, in: .defaultClient)
    }

    /// This document's web view, made on first use.
    func attach() -> WKWebView {
        if let webView { return webView }
        return createWebView()
    }

    /// Stops the document and lets its view go; a later `attach()` loads it again.
    func detach() {
        guard let view = webView else { return }
        view.stopLoading()
        let controller = view.configuration.userContentController
        controller.removeScriptMessageHandler(forName: "mcpRelay", contentWorld: .defaultClient)
        controller.removeAllUserScripts()
        view.navigationDelegate = nil
        view.uiDelegate = nil
        view.removeFromSuperview()
        webView = nil
    }

    func createWebView() -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        // No pop-up windows from script (RN `javaScriptCanOpenWindowsAutomatically={false}`, McpAppWebView.tsx:750).
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        // Media plays inline and only after a tap (RN `allowsInlineMediaPlayback`, `mediaPlaybackRequiresUserAction`).
        config.mediaTypesRequiringUserActionForPlayback = .all
        #if os(iOS)
        config.allowsInlineMediaPlayback = true
        #endif
        let controller = config.userContentController
        controller.add(WeakScriptMessageHandler(target: self), contentWorld: .defaultClient, name: "mcpRelay")
        controller.addUserScript(WKUserScript(source: ThreadMcpAppDocument.relay(secret: secret, generation: generation, asset: asset),
                                             injectionTime: .atDocumentEnd, forMainFrameOnly: true, in: .defaultClient))
        let view = WKWebView(frame: .zero, configuration: config)
        // A long-press preview loads and opens the link outside the navigation policy, the CSP and the link confirmation
        // (independent review P0; react-native-webview keeps `allowsLinkPreview` false by default).
        view.allowsLinkPreview = false
        #if canImport(UIKit)
        // No white flash in Dark before the app paints (RN `backgroundColor: "transparent"`).
        view.isOpaque = false
        view.backgroundColor = .clear
        view.scrollView.backgroundColor = .clear
        #endif
        view.navigationDelegate = self; view.uiDelegate = self; webView = view
        view.loadHTMLString(ThreadMcpAppDocument.html(permissions: permissions), baseURL: nil)
        return view
    }
}

#if canImport(UIKit)
typealias ThreadMcpAppPlatformView = UIView
#elseif canImport(AppKit)
typealias ThreadMcpAppPlatformView = NSView
#endif

/// Holds the current document's web view. SwiftUI may keep this view while the runtime replaces the document in the same
/// frame (a crash restart, a quick `start()`), so every update compares documents and swaps the web view in place (RN keys
/// the WebView by document and generation, `McpAppWebView.tsx:733`).
@MainActor
final class ThreadMcpAppWebContainer: ThreadMcpAppPlatformView {
    private(set) var shown: ThreadMcpAppWebCoordinator?

    func show(_ coordinator: ThreadMcpAppWebCoordinator) {
        if shown === coordinator, let view = coordinator.webView, view.superview === self { return }
        if shown !== coordinator { shown?.detach() }
        let view = coordinator.attach()
        view.frame = bounds
        #if canImport(UIKit)
        view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        #else
        view.autoresizingMask = [.width, .height]
        #endif
        addSubview(view)
        shown = coordinator
    }

    func clear() {
        shown?.detach()
        shown = nil
    }
}

#if canImport(UIKit)
struct ThreadMcpAppWebView: UIViewRepresentable {
    let coordinator: ThreadMcpAppWebCoordinator
    func makeUIView(context: Context) -> ThreadMcpAppWebContainer {
        let container = ThreadMcpAppWebContainer()
        container.show(coordinator)
        return container
    }
    func updateUIView(_ container: ThreadMcpAppWebContainer, context: Context) { container.show(coordinator) }
    static func dismantleUIView(_ container: ThreadMcpAppWebContainer, coordinator: ()) { container.clear() }
}
#elseif canImport(AppKit)
struct ThreadMcpAppWebView: NSViewRepresentable {
    let coordinator: ThreadMcpAppWebCoordinator
    func makeNSView(context: Context) -> ThreadMcpAppWebContainer {
        let container = ThreadMcpAppWebContainer()
        container.show(coordinator)
        return container
    }
    func updateNSView(_ container: ThreadMcpAppWebContainer, context: Context) { container.show(coordinator) }
    static func dismantleNSView(_ container: ThreadMcpAppWebContainer, coordinator: ()) { container.clear() }
}
#endif
#endif
