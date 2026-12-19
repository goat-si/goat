#if canImport(WebKit)
import WebKit
import XCTest
@testable import GoatMobileiOSCore

/// Independent review of #6703: the configured web view and the coordinator's WebKit entry points, inspected without a
/// simulator (the same WebKit types on macOS).
@MainActor
final class ThreadMcpAppWebCoordinatorTests: XCTestCase {
    private let asset = URL(string: "https://host.test/assets/app.html?token=one")!

    private func coordinator(generation: Int = 1) -> ThreadMcpAppWebCoordinator {
        ThreadMcpAppWebCoordinator(asset: asset, secret: "secret", generation: generation,
                                   onMessage: { _, _ in }, onNavigated: {}, onTerminated: {})
    }

    /// P0: a long-press link preview would fetch and open a link outside the navigation policy, the CSP and the link
    /// confirmation. RN's WebView keeps link previews off (react-native-webview `allowsLinkPreview` defaults to false).
    func testTheAppWebViewHasNoLinkPreviewAndCannotOpenWindows() {
        let view = coordinator().createWebView()
        XCTAssertFalse(view.allowsLinkPreview)
        XCTAssertFalse(view.configuration.preferences.javaScriptCanOpenWindowsAutomatically)
    }
}
#endif
