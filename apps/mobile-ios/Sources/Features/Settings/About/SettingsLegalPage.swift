import SwiftUI
#if os(iOS)
import WebKit
#endif

/// Legal document. RN SettingsLegalRouteScreen.tsx loads LEGAL_URL in SettingsLegalDocumentRouteScreen.tsx.
public struct SettingsLegalPage: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var model: SettingsLegalViewModel

    public init(model: SettingsLegalViewModel) { self.model = model }

    public var body: some View {
        Group {
            if let detail = model.errorDetail {
                error(detail)
            } else {
                web
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.screen.color)
        .navigationTitle(model.documentName)
        .modifier(SettingsDeviceIOSChrome())
        .toolbar { toolbar }
    }

    @ViewBuilder
    private var web: some View {
        ZStack(alignment: .top) {
            #if os(iOS)
            LegalDocumentWebView(model: model)
            #else
            ProgressView()
            #endif
            if model.showsProgress { ProgressView() }
        }
    }

    /// Scrolls, so that large text on a small phone keeps every button in reach.
    private func error(_ detail: String) -> some View {
        ViewThatFits(in: .vertical) {
            errorContent(detail)
            ScrollView { errorContent(detail) }
        }
    }

    private func errorContent(_ detail: String) -> some View {
        VStack(spacing: 16) {
            Image(systemName: "exclamationmark.triangle")
                .font(.largeTitle)
                .foregroundStyle(palette.icon.color)
            Text(model.errorTitle)
                .font(.title3.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(detail)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .textSelection(.enabled)
            Button { model.tryAgain() } label: {
                // Ink on the inverted fill, so the label reads in Light and Dark.
                Text(model.tryAgainTitle).foregroundStyle(palette.screen.color)
            }
            .buttonStyle(.borderedProminent)
            .tint(palette.foreground.color)
            quietButton(model.openInBrowserTitle) { model.openInBrowser() }
            // The address stays readable and can be copied: a phone without a mail app cannot open the button's link.
            Text(model.contactText)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .textSelection(.enabled)
                .padding(.top, 8)
            quietButton(model.contactTitle) { model.writeToContact() }
        }
        .padding(32)
    }

    private func quietButton(_ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .foregroundStyle(palette.foreground.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .cancellationAction) {
            Button { model.close() } label: { Image(systemName: "xmark") }
                .accessibilityLabel(model.closeAccessibilityLabel)
        }
        ToolbarItem(placement: .primaryAction) {
            Button { model.openExternalFromHeader() } label: { Image(systemName: "safari") }
                .accessibilityLabel(model.externalAccessibilityLabel)
        }
    }
}

#if os(iOS)
struct LegalDocumentWebView: UIViewRepresentable {
    /// For the whole page. WebKit alone waits a minute for each file, with only a spinner on screen.
    static let timeout: Duration = .seconds(20)
    let model: SettingsLegalViewModel

    func makeCoordinator() -> Coordinator { Coordinator(model: model) }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        let webView = WKWebView(frame: .zero, configuration: configuration)
        webView.navigationDelegate = context.coordinator
        // RN allowsBackForwardNavigationGestures (SettingsLegalDocumentRouteScreen.tsx:130).
        webView.allowsBackForwardNavigationGestures = true
        webView.isOpaque = false
        webView.backgroundColor = .clear
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        guard context.coordinator.reloadGeneration != model.reloadGeneration || webView.url == nil else { return }
        context.coordinator.reloadGeneration = model.reloadGeneration
        model.loadStarted()
        webView.load(URLRequest(url: model.documentURL))
        context.coordinator.limitLoad(of: webView)
    }

    static func dismantleUIView(_ webView: WKWebView, coordinator: Coordinator) { coordinator.deadline?.cancel() }

    final class Coordinator: NSObject, WKNavigationDelegate {
        let model: SettingsLegalViewModel
        var reloadGeneration = -1
        fileprivate(set) var deadline: Task<Void, Never>?

        init(model: SettingsLegalViewModel) { self.model = model }

        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction, decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
            let url = navigationAction.request.url ?? model.documentURL
            if model.allowsNavigation(to: url, isMainFrame: navigationAction.targetFrame?.isMainFrame ?? true) {
                decisionHandler(.allow)
            } else {
                decisionHandler(.cancel)
            }
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            model.loadFinished(url: webView.url ?? model.documentURL)
        }

        func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) { model.documentArrived() }

        /// Stopping the load shows what has arrived.
        func limitLoad(of webView: WKWebView) {
            deadline?.cancel()
            deadline = Task { [weak webView, model] in
                try? await Task.sleep(for: LegalDocumentWebView.timeout)
                guard !Task.isCancelled, let webView, model.showsProgress else { return }
                webView.stopLoading()
                model.loadTimedOut()
            }
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: any Error) {
            let nsError = error as NSError
            model.loadFailed(description: error.localizedDescription, domain: nsError.domain, code: nsError.code)
        }

        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: any Error) {
            let nsError = error as NSError
            model.loadFailed(description: error.localizedDescription, domain: nsError.domain, code: nsError.code)
        }

        func webView(_ webView: WKWebView, decidePolicyFor navigationResponse: WKNavigationResponse, decisionHandler: @escaping @MainActor @Sendable (WKNavigationResponsePolicy) -> Void) {
            if let http = navigationResponse.response as? HTTPURLResponse, let url = navigationResponse.response.url,
               !model.allowsResponse(status: http.statusCode, url: url, isMainFrame: navigationResponse.isForMainFrame) {
                decisionHandler(.cancel)
                return
            }
            decisionHandler(.allow)
        }
    }
}
#endif
