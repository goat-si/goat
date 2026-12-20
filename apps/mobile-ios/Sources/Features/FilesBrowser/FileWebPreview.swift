import SwiftUI
import WebKit

/// Native equivalent of WorkspaceFileWebPreview. Navigation is gated for every frame.
struct FileWebPreview: View {
    let url: URL
    var fixtureHTML: String? = nil
    @State private var error: String?
    @State private var progress: Double = 0
    @State private var linkedPDF: URL?
    @State private var generation = 0
    @Environment(\.openURL) private var openURL

    static func makeConfiguration() -> WKWebViewConfiguration {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.preferences.javaScriptCanOpenWindowsAutomatically = false
        #if os(iOS)
        configuration.allowsInlineMediaPlayback = true
        #endif
        return configuration
    }

    var body: some View {
        ZStack {
            VStack(spacing: 0) {
                if progress > 0 && progress < 1 { ProgressView(value: progress) }
                if let error {
                    VStack(alignment: .leading) {
                        Text("Preview failed").bold()
                        Text(error)
                        Button("Retry") { self.error = nil; generation += 1 }
                    }.frame(maxWidth: .infinity, alignment: .leading).padding()
                }
                FileWebView(url: url, fixtureHTML: fixtureHTML, progress: $progress, error: $error, linkedPDF: $linkedPDF, openURL: openURL)
                    .id(generation)
            }
            .opacity(linkedPDF == nil ? 1 : 0)
            .allowsHitTesting(linkedPDF == nil)
            .accessibilityHidden(linkedPDF != nil)
            if let linkedPDF {
                VStack(spacing: 0) {
                    FilePdfPreview(url: linkedPDF)
                    Button("Back to document") { self.linkedPDF = nil }.padding()
                }
            }
        }
    }
}

@MainActor struct FileWebView {
    let url: URL
    let fixtureHTML: String?
    @Binding var progress: Double
    @Binding var error: String?
    @Binding var linkedPDF: URL?
    let openURL: OpenURLAction

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    func makeWebView(coordinator: Coordinator) -> WKWebView {
        let webView = WKWebView(frame: .zero, configuration: FileWebPreview.makeConfiguration())
        webView.navigationDelegate = coordinator
        webView.uiDelegate = coordinator
        webView.allowsBackForwardNavigationGestures = true
        coordinator.observation = webView.observe(\.estimatedProgress, options: [.new]) { [weak coordinator] _, change in
            let value = change.newValue ?? 0
            Task { @MainActor in coordinator?.parent.progress = value }
        }
        if let fixtureHTML {
            webView.loadHTMLString(fixtureHTML, baseURL: url)
        } else if ["http", "https"].contains(url.scheme?.lowercased() ?? "") {
            webView.load(URLRequest(url: url))
        } else if let sandboxedFile = FileNavigationPolicy.sandboxedLocalFileURL(for: url) {
            webView.loadFileURL(sandboxedFile, allowingReadAccessTo: sandboxedFile)
        } else {
            error = "The preview URL is unavailable."
        }
        return webView
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate {
        var parent: FileWebView
        var observation: NSKeyValueObservation?
        init(parent: FileWebView) { self.parent = parent }

        private func decide(_ action: WKNavigationAction) -> WKNavigationActionPolicy {
            guard let target = action.request.url else { return .cancel }
            let top = action.targetFrame?.isMainFrame ?? true
            switch FileNavigationPolicy.evaluate(target.absoluteString, initial: parent.url.absoluteString, isTopFrame: top) {
            case .allow: return .allow
            case .openPDF: parent.linkedPDF = target
            case .openExternal: parent.openURL(target)
            case .block: break
            }
            return .cancel
        }

        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
                     decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
            decisionHandler(decide(navigationAction))
        }

        func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                     for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
            if decide(navigationAction) == .allow, let target = navigationAction.request.url {
                if let sandboxedFile = FileNavigationPolicy.sandboxedLocalFileURL(for: target) {
                    webView.loadFileURL(sandboxedFile, allowingReadAccessTo: sandboxedFile)
                } else {
                    webView.load(URLRequest(url: target))
                }
            }
            return nil
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: any Error) {
            parent.error = error.localizedDescription
        }
        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: any Error) {
            parent.error = error.localizedDescription
        }
        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
            parent.error = "The preview process stopped."
        }
    }
}

#if canImport(UIKit)
extension FileWebView: UIViewRepresentable {
    func makeUIView(context: Context) -> WKWebView { makeWebView(coordinator: context.coordinator) }
    func updateUIView(_ view: WKWebView, context: Context) { context.coordinator.parent = self }
}
#elseif canImport(AppKit)
extension FileWebView: NSViewRepresentable {
    func makeNSView(context: Context) -> WKWebView { makeWebView(coordinator: context.coordinator) }
    func updateNSView(_ view: WKWebView, context: Context) { context.coordinator.parent = self }
}
#endif
