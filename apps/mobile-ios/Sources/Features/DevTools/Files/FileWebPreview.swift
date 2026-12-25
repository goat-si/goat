import SwiftUI
import WebKit
#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

/// Pre-warmed clean standby pool of `WKWebView` instances for `FileWebPreview`.
/// Holds only fresh, never-navigated web views created with `FileWebPreview.makeConfiguration()` so:
/// 1. Opening a file preview avoids cold WebContent process launch latency.
/// 2. Previously navigated web views are NEVER recycled, guaranteeing zero `backForwardList`,
///    JS global, or `.nonPersistent()` `WKWebsiteDataStore` cross-file leakage.
@MainActor
final class FileWebViewPool {
    static let shared = FileWebViewPool(maxIdleCount: 2)

    let maxIdleCount: Int
    private var idleWebViews: [WKWebView] = []
    private var refillTask: Task<Void, Never>?
    #if canImport(UIKit) && !os(macOS)
    nonisolated(unsafe) private var memoryObserver: (any NSObjectProtocol)?
    nonisolated(unsafe) private var backgroundObserver: (any NSObjectProtocol)?
    #endif

    init(maxIdleCount: Int = 2) {
        self.maxIdleCount = max(1, maxIdleCount)
        #if canImport(UIKit) && !os(macOS)
        self.memoryObserver = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.drain() }
        }
        self.backgroundObserver = NotificationCenter.default.addObserver(
            forName: UIApplication.didEnterBackgroundNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.drain() }
        }
        #endif
    }

    deinit {
        #if canImport(UIKit) && !os(macOS)
        if let memoryObserver { NotificationCenter.default.removeObserver(memoryObserver) }
        if let backgroundObserver { NotificationCenter.default.removeObserver(backgroundObserver) }
        #endif
    }

    var idleCount: Int { idleWebViews.count }

    /// Ensures up to `count` clean standby web views are pre-warmed (bounded by `maxIdleCount`).
    func prewarm(count: Int = 1) {
        let target = min(maxIdleCount, max(0, count))
        while idleWebViews.count < target {
            idleWebViews.append(makeFreshWebView())
        }
    }

    /// Checks out a clean pre-warmed `WKWebView` (or creates one if empty) and schedules standby refill.
    func checkout() -> WKWebView {
        let webView: WKWebView
        if !idleWebViews.isEmpty {
            webView = idleWebViews.removeLast()
        } else {
            webView = makeFreshWebView()
        }
        scheduleStandbyRefill()
        return webView
    }

    /// Tears down a dismissed `WKWebView` cleanly (stops loading, strips delegates/scripts, purges
    /// non-persistent storage, discards dirty `backForwardList`) and tops up one clean standby view.
    func release(_ webView: WKWebView) {
        webView.navigationDelegate = nil
        webView.uiDelegate = nil
        webView.stopLoading()
        webView.configuration.userContentController.removeAllUserScripts()
        webView.configuration.userContentController.removeAllScriptMessageHandlers()
        webView.loadHTMLString("", baseURL: nil)
        let store = webView.configuration.websiteDataStore
        store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast) {}
        scheduleStandbyRefill()
    }

    /// Releases all idle standby web views (called on memory warning / backgrounding).
    func drain() {
        refillTask?.cancel()
        refillTask = nil
        for webView in idleWebViews {
            webView.navigationDelegate = nil
            webView.uiDelegate = nil
            webView.stopLoading()
        }
        idleWebViews.removeAll()
    }

    private func scheduleStandbyRefill() {
        guard idleWebViews.count < maxIdleCount, refillTask == nil else { return }
        refillTask = Task { @MainActor [weak self] in
            await Task.yield()
            guard let self, !Task.isCancelled else { return }
            self.refillTask = nil
            if self.idleWebViews.count < self.maxIdleCount {
                self.idleWebViews.append(self.makeFreshWebView())
            }
        }
    }

    private func makeFreshWebView() -> WKWebView {
        WKWebView(frame: .zero, configuration: FileWebPreview.makeConfiguration())
    }
}

/// Native equivalent of WorkspaceFileWebPreview. Navigation is gated for every frame.
struct FileWebPreview: View {
    @Environment(\.locale) private var locale
    let url: URL
    var fixtureHTML: String? = nil
    @State private var error: String?
    @State private var progress: Double = 0
    @State private var linkedPDF: URL?
    @State private var generation = 0
    @Environment(\.openURL) private var openURL

    private func localizedError(_ message: String) -> String {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        switch message {
        case "The preview URL is unavailable.": return GoatL10n.sourceText("The preview URL is unavailable.", locale: language)
        case "The preview process stopped.": return GoatL10n.sourceText("The preview process stopped.", locale: language)
        default: return message
        }
    }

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
                        Text(GoatL10n.sourceText("Preview failed", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))).bold()
                        Text(localizedError(error))
                        Button(GoatL10n.sourceText("Retry", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { self.error = nil; generation += 1 }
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
                    Button(GoatL10n.sourceText("Back to document", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { self.linkedPDF = nil }.padding()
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
    var pool: FileWebViewPool = .shared

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    func makeWebView(coordinator: Coordinator) -> WKWebView {
        let webView = pool.checkout()
        webView.navigationDelegate = coordinator
        webView.uiDelegate = coordinator
        webView.allowsBackForwardNavigationGestures = true
        coordinator.watchTaps(in: webView.configuration.userContentController)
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

    static func dismantle(_ webView: WKWebView, coordinator: Coordinator) {
        coordinator.observation?.invalidate()
        coordinator.observation = nil
        coordinator.parent.pool.release(webView)
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler {
        var parent: FileWebView
        var observation: NSKeyValueObservation?
        init(parent: FileWebView) { self.parent = parent }

        /// A page's own click on a link has the same navigation type as a touch, so the two are told apart where they
        /// happen. This script runs before the page's and in a world the page cannot reach. isTrusted is false for every
        /// click a script makes.
        private static let tapScript = """
        window.addEventListener('click', event => {
          if (!event.isTrusted) return;
          const link = event.composedPath().find(node => node.localName === 'a' || node.localName === 'area');
          if (!link || !link.href) return;
          const href = typeof link.href === 'string' ? link.href : new URL(link.href.baseVal, link.baseURI).href;
          webkit.messageHandlers.tappedLink.postMessage(href);
        }, true);
        """
        private var tap: (link: String, at: ContinuousClock.Instant)?

        func watchTaps(in controller: WKUserContentController) {
            let world = WKContentWorld.world(name: "goat.file-preview")
            controller.add(self, contentWorld: world, name: "tappedLink")
            controller.addUserScript(WKUserScript(
                source: Self.tapScript, injectionTime: .atDocumentStart, forMainFrameOnly: false, in: world
            ))
        }

        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            if let link = message.body as? String { tap = (link, .now) }
        }

        /// A tap opens its own link once, and only right away: the page may have stopped it and could click the link later.
        private func takeTap(on target: URL) -> Bool {
            guard let tap, tap.link == target.absoluteString else { return false }
            self.tap = nil
            return tap.at.duration(to: .now) < .seconds(1)
        }

        private func decide(_ action: WKNavigationAction) -> WKNavigationActionPolicy {
            guard let target = action.request.url else { return .cancel }
            let top = action.targetFrame?.isMainFrame ?? true
            switch FileNavigationPolicy.evaluate(
                target.absoluteString, initial: parent.url.absoluteString, isTopFrame: top,
                isTap: action.navigationType == .linkActivated && takeTap(on: target)
            ) {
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
    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) { dismantle(view, coordinator: coordinator) }
}
#elseif canImport(AppKit)
extension FileWebView: NSViewRepresentable {
    func makeNSView(context: Context) -> WKWebView { makeWebView(coordinator: context.coordinator) }
    func updateNSView(_ view: WKWebView, context: Context) { context.coordinator.parent = self }
    static func dismantleNSView(_ view: WKWebView, coordinator: Coordinator) { dismantle(view, coordinator: coordinator) }
}
#endif
