import XCTest
import WebKit
import SwiftUI
@testable import GoatMobileiOSCore

@MainActor
final class FileWebPreviewTests: XCTestCase {
    func testConfigurationDisablesPersistentDataAndAutomaticWindows() {
        let config = FileWebPreview.makeConfiguration()
        XCTAssertFalse(config.websiteDataStore.isPersistent)
        XCTAssertFalse(config.preferences.javaScriptCanOpenWindowsAutomatically)
        #if os(iOS)
        for (object, key) in [(config.preferences as NSObject, "_allowFileAccessFromFileURLs"),
                              (config as NSObject, "_allowUniversalAccessFromFileURLs")] {
            guard object.responds(to: NSSelectorFromString(key)) else {
                XCTFail("WebKit does not expose \(key) for verification")
                continue
            }
            XCTAssertFalse((object.value(forKey: key) as? Bool) ?? true, key)
        }
        XCTAssertTrue(config.allowsInlineMediaPlayback)
        #endif
    }

    #if os(iOS)
    func testRealWebViewRoutesExternalLinkAndBlocksHostPath() async throws {
        var opened: URL?
        let open = OpenURLAction { url in opened = url; return .handled }
        let initial = try XCTUnwrap(URL(string: "https://preview.invalid/api/assets/doc.html"))
        let html = "<html><body>Document<img src='http://insecure.example/a.png'><iframe src='https://outside.example/frame'></iframe></body></html>"
        let preview = FileWebView(url: initial, fixtureHTML: html,
                                  progress: .constant(0), error: .constant(nil), linkedPDF: .constant(nil), openURL: open)
        let coordinator = preview.makeCoordinator()
        let webView = preview.makeWebView(coordinator: coordinator)
        // discipline-allow: test-fixed-sleep Allow the embedded frame and image requests to enter WebKit's navigation pipeline.
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(opened)
        _ = try await webView.evaluateJavaScript("location.href = 'https://preview.invalid/api/admin/private'")
        // discipline-allow: test-fixed-sleep Allow the rejected navigation to settle; no child process is timed here.
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNotEqual(webView.url?.path, "/api/admin/private")
        _ = try await webView.evaluateJavaScript("location.href = 'https://outside.example/guide'")
        // discipline-allow: test-fixed-sleep Bounded polling for an asynchronous WebKit delegate callback.
        for _ in 0..<50 where opened == nil { try await Task.sleep(for: .milliseconds(50)) }
        XCTAssertEqual(opened?.host, "outside.example")
        XCTAssertNotEqual(webView.url?.host, "outside.example")
    }

    func testProcessTerminationShowsFailure() throws {
        var failure: String?
        let binding = Binding<String?>(get: { failure }, set: { failure = $0 })
        let initial = try XCTUnwrap(URL(string: "https://preview.invalid/api/assets/doc.html"))
        let preview = FileWebView(url: initial, fixtureHTML: "<html></html>", progress: .constant(0),
                                  error: binding, linkedPDF: .constant(nil), openURL: OpenURLAction { _ in .handled })
        let coordinator = preview.makeCoordinator()
        let webView = preview.makeWebView(coordinator: coordinator)
        coordinator.webViewWebContentProcessDidTerminate(webView)
        XCTAssertEqual(failure, "The preview process stopped.")
    }

    func testBlankTargetRoutesThroughPolicy() throws {
        var opened: URL?
        let initial = try XCTUnwrap(URL(string: "https://preview.invalid/api/assets/doc.html"))
        let preview = FileWebView(url: initial, fixtureHTML: "<html></html>", progress: .constant(0), error: .constant(nil),
                                  linkedPDF: .constant(nil), openURL: OpenURLAction { url in opened = url; return .handled })
        let coordinator = preview.makeCoordinator()
        let webView = preview.makeWebView(coordinator: coordinator)
        let action = NewWindowNavigationAction(url: try XCTUnwrap(URL(string: "https://outside.example/blank")))
        let created = coordinator.webView(webView, createWebViewWith: FileWebPreview.makeConfiguration(),
                                          for: action, windowFeatures: WKWindowFeatures())
        XCTAssertNil(created)
        XCTAssertEqual(opened?.absoluteString, "https://outside.example/blank")
    }

    private final class NewWindowNavigationAction: WKNavigationAction {
        let url: URL
        init(url: URL) { self.url = url; super.init() }
        override var request: URLRequest { URLRequest(url: url) }
        override var targetFrame: WKFrameInfo? { nil }
    }
    #endif
}
