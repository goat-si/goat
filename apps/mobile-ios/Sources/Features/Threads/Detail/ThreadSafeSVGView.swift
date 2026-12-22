import SwiftUI
import WebKit

/// Draws an SVG with nothing able to run or load: the file is only the source of an `<img>` (no script, no external
/// resources), under a content policy that allows no other origin, in a web view with JavaScript off, no stored data and no
/// navigation.
@MainActor
enum ThreadSafeSVG {
    nonisolated static func looksLikeSVG(_ data: Data) -> Bool {
        data.range(of: Data("<svg".utf8)) != nil
    }

    static func document(_ svg: Data) -> String {
        """
        <!doctype html><html><head><meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'">
        <meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=6">
        <style>html,body{margin:0;height:100%;background:transparent}img{display:block;width:100%;height:100%;object-fit:contain}</style>
        </head><body><img alt="" src="data:image/svg+xml;base64,\(svg.base64EncodedString())"></body></html>
        """
    }

    static func makeConfiguration() -> WKWebViewConfiguration {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        configuration.preferences.javaScriptCanOpenWindowsAutomatically = false
        return configuration
    }

    /// Only the document loaded from a string.
    nonisolated static func allows(_ url: URL?) -> Bool { url?.absoluteString == "about:blank" }

    private final class Policy: NSObject, WKNavigationDelegate {
        func webView(
            _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
            decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void
        ) {
            decisionHandler(ThreadSafeSVG.allows(navigationAction.request.url) ? .allow : .cancel)
        }
    }

    /// The web view holds its delegate weakly; the policy has no state, so one serves them all.
    private static let policy = Policy()

    static func makeWebView() -> WKWebView {
        let view = WKWebView(frame: .zero, configuration: makeConfiguration())
        view.navigationDelegate = policy
        #if canImport(UIKit)
        view.isOpaque = false
        view.backgroundColor = .clear
        view.scrollView.backgroundColor = .clear
        #endif
        return view
    }

    /// The bytes of a local SVG within the size bound, read off the main thread.
    static func read(_ url: URL) async -> Data? {
        await Task.detached(priority: .userInitiated) { () -> Data? in
            guard url.isFileURL, let size = (try? url.resourceValues(forKeys: [.fileSizeKey]))?.fileSize,
                  size <= ThreadDataImage.maxSVGBytes,
                  let data = try? Data(contentsOf: url), looksLikeSVG(data) else { return nil }
            return data
        }.value
    }
}

/// The viewer's page for a workspace or `data:` SVG, on the app's surface so dark strokes stay visible. It pinches to zoom.
struct ThreadSafeSVGPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let url: URL?
    let failed: Bool
    let onRetry: () -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Group {
            if let url {
                ThreadSafeSVGImage(url: url)
            } else if failed {
                VStack(spacing: 8) {
                    Text(MediaL10n.previewFailed(locale: effectiveLocale)).bold()
                    Button(MediaL10n.retry(locale: effectiveLocale), action: onRetry)
                }
            } else {
                ProgressView(MediaL10n.preparingPreview(locale: effectiveLocale))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.screen.color)
        .padding(.top, 56)
    }
}

/// A local SVG file drawn by `ThreadSafeSVG`, scaled to fit.
struct ThreadSafeSVGImage: View {
    let url: URL
    var onLoaded: () -> Void = {}
    var onFailed: () -> Void = {}
    @State private var document: String?
    @State private var failed = false

    var body: some View {
        Group {
            if let document {
                ThreadSafeSVGWebView(document: document)
            } else if failed {
                ThreadMarkdownImageUnavailableView(retrying: false, fillsFrame: true)
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .task(id: url) {
            failed = false
            if let data = await ThreadSafeSVG.read(url) {
                document = ThreadSafeSVG.document(data)
                onLoaded()
            } else if !Task.isCancelled {
                document = nil
                failed = true
                onFailed()
            }
        }
    }
}

#if canImport(UIKit)
private struct ThreadSafeSVGWebView: UIViewRepresentable {
    let document: String
    func makeCoordinator() -> Loaded { Loaded() }
    func makeUIView(context: Context) -> WKWebView { ThreadSafeSVG.makeWebView() }
    func updateUIView(_ view: WKWebView, context: Context) { context.coordinator.show(document, in: view) }
}
#else
private struct ThreadSafeSVGWebView: NSViewRepresentable {
    let document: String
    func makeCoordinator() -> Loaded { Loaded() }
    func makeNSView(context: Context) -> WKWebView { ThreadSafeSVG.makeWebView() }
    func updateNSView(_ view: WKWebView, context: Context) { context.coordinator.show(document, in: view) }
}
#endif

/// Loads a document once, not on every SwiftUI update.
@MainActor
private final class Loaded {
    private var document: String?
    func show(_ next: String, in view: WKWebView) {
        guard document != next else { return }
        document = next
        view.loadHTMLString(next, baseURL: nil)
    }
}
