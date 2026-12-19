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
        .navigationTitle(SettingsRouteName.settingsLegal.title)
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

    private func error(_ detail: String) -> some View {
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
            Button(model.tryAgainTitle) { model.tryAgain() }
                .buttonStyle(.borderedProminent)
                .tint(palette.foreground.color)
            Button(model.openInBrowserTitle) { model.openInBrowser() }
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(32)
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
    let model: SettingsLegalViewModel

    func makeCoordinator() -> Coordinator { Coordinator(model: model) }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        let webView = WKWebView(frame: .zero, configuration: configuration)
        webView.navigationDelegate = context.coordinator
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
            if navigationAction.navigationType == .other || model.shouldStartLoad(url) {
                decisionHandler(.allow)
            } else {
                decisionHandler(.cancel)
            }
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            model.loadFinished(url: webView.url ?? model.documentURL)
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: any Error) {
            model.loadFailed(description: error.localizedDescription)
        }

        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: any Error) {
            model.loadFailed(description: error.localizedDescription)
        }

        func webView(_ webView: WKWebView, decidePolicyFor navigationResponse: WKNavigationResponse, decisionHandler: @escaping @MainActor @Sendable (WKNavigationResponsePolicy) -> Void) {
            if let http = navigationResponse.response as? HTTPURLResponse, let url = navigationResponse.response.url {
                model.loadHTTPError(status: http.statusCode, url: url)
                if http.statusCode >= 400 && LegalDocumentURL.isAllowed(url) {
                    decisionHandler(.cancel)
                    return
                }
            }
            decisionHandler(.allow)
        }
    }
}
#endif
