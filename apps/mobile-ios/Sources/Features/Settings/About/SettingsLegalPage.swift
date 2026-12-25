import SwiftUI
#if os(iOS)
import WebKit
#endif

/// Legal document. RN SettingsLegalRouteScreen.tsx loads LEGAL_URL in SettingsLegalDocumentRouteScreen.tsx.
public struct SettingsLegalPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsLegalViewModel

    public init(model: SettingsLegalViewModel) { self.model = model }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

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
        .navigationTitle(SettingsRouteName.settingsLegal.localizedTitle(locale: effectiveLocale))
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

    private func localizedDetail(_ detail: String) -> String {
        if detail == "The page could not be loaded." {
            return GoatL10n.sourceText("The page could not be loaded.", locale: effectiveLocale)
        }
        let prefix = "The server returned status "
        if detail.hasPrefix(prefix), detail.hasSuffix(".") {
            let status = detail.dropFirst(prefix.count).dropLast()
            if !status.isEmpty && status.allSatisfy({ $0.isASCII && $0.isNumber }) {
                return GoatL10n.sourceText("The server returned status \(status).", locale: effectiveLocale)
            }
        }
        return detail
    }

    private func error(_ detail: String) -> some View {
        VStack(spacing: 16) {
            Image(systemName: "exclamationmark.triangle")
                .font(.largeTitle)
                .foregroundStyle(palette.icon.color)
            Text(GoatL10n.sourceText("Couldn't load \(SettingsRouteName.settingsLegal.localizedTitle(locale: effectiveLocale))", locale: effectiveLocale))
                .font(.title3.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(localizedDetail(detail))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .textSelection(.enabled)
            Button { model.tryAgain() } label: {
                // Ink on the inverted fill, so the label reads in Light and Dark.
                Text(GoatL10n.sourceText("Try again", locale: effectiveLocale)).foregroundStyle(palette.screen.color)
            }
            .buttonStyle(.borderedProminent)
            .tint(palette.foreground.color)
            Button(GoatL10n.sourceText("Open in browser", locale: effectiveLocale)) { model.openInBrowser() }
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(32)
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .cancellationAction) {
            Button { model.close() } label: { Image(systemName: "xmark") }
                .accessibilityLabel(GoatL10n.sourceText("Close legal document", locale: effectiveLocale))
        }
        ToolbarItem(placement: .primaryAction) {
            Button { model.openExternalFromHeader() } label: { Image(systemName: "safari") }
                .accessibilityLabel(GoatL10n.sourceText("Open legal documents in external browser", locale: effectiveLocale))
        }
    }
}

#if os(iOS)
struct LegalDocumentWebView: UIViewRepresentable {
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
    }

    final class Coordinator: NSObject, WKNavigationDelegate {
        let model: SettingsLegalViewModel
        var reloadGeneration = -1

        init(model: SettingsLegalViewModel) { self.model = model }

        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction, decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
            let url = navigationAction.request.url ?? model.documentURL
            if model.allowsNavigation(to: url) {
                decisionHandler(.allow)
            } else {
                decisionHandler(.cancel)
            }
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            model.loadFinished(url: webView.url ?? model.documentURL)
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
