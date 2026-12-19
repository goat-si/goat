#if canImport(WebKit)
import Foundation
import SwiftUI
import WebKit

@MainActor
final class ThreadMcpAppWebCoordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler {
    let asset: URL
    let secret: String
    let generation: Int
    var onMessage: (Data, Bool) -> Void
    var onNavigated: () -> Void
    var onTerminated: () -> Void
    weak var webView: WKWebView?

    init(asset: URL, secret: String, generation: Int, onMessage: @escaping (Data, Bool) -> Void,
         onNavigated: @escaping () -> Void, onTerminated: @escaping () -> Void) {
        self.asset = asset; self.secret = secret; self.generation = generation
        self.onMessage = onMessage; self.onNavigated = onNavigated; self.onTerminated = onTerminated
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, let body = message.body as? [String: Any],
              body["secret"] as? String == secret, body["generation"] as? Int == generation,
              body["source"] as? Bool == true else { return }
        if body["navigated"] as? Bool == true { onNavigated(); return }
        guard let data = ThreadMcpAppDocument.accept(body, secret: secret, generation: generation) else { return }
        onMessage(data, body["active"] as? Bool == true)
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void) {
        guard action.targetFrame != nil, !action.shouldPerformDownload, let url = action.request.url,
              ThreadMcpAppDocument.allowsNavigation(url, asset: asset),
              action.targetFrame?.isMainFrame != true || url.absoluteString == "about:blank" else {
            decisionHandler(.cancel); return
        }
        decisionHandler(.allow)
    }

    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse,
                 decisionHandler: @escaping @MainActor (WKNavigationResponsePolicy) -> Void) {
        decisionHandler(response.canShowMIMEType ? .allow : .cancel)
    }
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? { nil }
    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void) { decisionHandler(.deny) }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { onTerminated() }

    func post(_ data: Data) {
        guard let json = String(data: data, encoding: .utf8) else { return }
        webView?.evaluateJavaScript("window.__goatMcpPost?.(\(json))", in: nil, in: .defaultClient)
    }
    func createWebView() -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        // No pop-up windows from script (RN `javaScriptCanOpenWindowsAutomatically={false}`, McpAppWebView.tsx:750).
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        let controller = config.userContentController
        controller.add(WeakScriptMessageHandler(target: self), contentWorld: .defaultClient, name: "mcpRelay")
        controller.addUserScript(WKUserScript(source: ThreadMcpAppDocument.relay(secret: secret, generation: generation, asset: asset),
                                             injectionTime: .atDocumentEnd, forMainFrameOnly: true, in: .defaultClient))
        let view = WKWebView(frame: .zero, configuration: config)
        // A long-press preview loads and opens the link outside the navigation policy, the CSP and the link confirmation
        // (independent review P0; react-native-webview keeps `allowsLinkPreview` false by default).
        view.allowsLinkPreview = false
        view.navigationDelegate = self; view.uiDelegate = self; webView = view
        view.loadHTMLString(ThreadMcpAppDocument.html(asset: asset), baseURL: nil)
        return view
    }
}
#if canImport(UIKit)
struct ThreadMcpAppWebView: UIViewRepresentable {
    let coordinator: ThreadMcpAppWebCoordinator
    func makeCoordinator() -> ThreadMcpAppWebCoordinator { coordinator }
    func makeUIView(context: Context) -> WKWebView { coordinator.createWebView() }
    func updateUIView(_ view: WKWebView, context: Context) { }
    static func dismantleUIView(_ view: WKWebView, coordinator: ThreadMcpAppWebCoordinator) {
        view.stopLoading(); view.configuration.userContentController.removeScriptMessageHandler(forName: "mcpRelay", contentWorld: .defaultClient)
    }
}
#elseif canImport(AppKit)
struct ThreadMcpAppWebView: NSViewRepresentable {
    let coordinator: ThreadMcpAppWebCoordinator
    func makeCoordinator() -> ThreadMcpAppWebCoordinator { coordinator }
    func makeNSView(context: Context) -> WKWebView { coordinator.createWebView() }
    func updateNSView(_ view: WKWebView, context: Context) { }
    static func dismantleNSView(_ view: WKWebView, coordinator: ThreadMcpAppWebCoordinator) {
        view.stopLoading(); view.configuration.userContentController.removeScriptMessageHandler(forName: "mcpRelay", contentWorld: .defaultClient)
    }
}
#endif
#endif
