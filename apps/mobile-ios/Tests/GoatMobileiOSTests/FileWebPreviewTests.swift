import XCTest
import WebKit
import SwiftUI
#if canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

@MainActor
final class FileWebPreviewTests: XCTestCase {
    #if canImport(AppKit)
    func testLinkedPDFKeepsWebViewMounted() async throws {
        let initial = try XCTUnwrap(URL(string: "https://preview.invalid/api/assets/doc.html"))
        let host = NSHostingView(rootView: FileWebPreview(url: initial, fixtureHTML: "<p>Document</p>"))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 600),
                              styleMask: [.titled], backing: .buffered, defer: false)
        // ARC owns the window: closing must not release it a second time, and no open animation may outlive the test
        // (it crashed a later suite's run loop in the full run).
        window.isReleasedWhenClosed = false
        window.animationBehavior = .none
        window.contentView = host
        window.makeKeyAndOrderFront(nil)
        defer { window.close() }
        host.layoutSubtreeIfNeeded()
        let webView = try XCTUnwrap(descendant(host, WKWebView.self))
        let coordinator = try XCTUnwrap(webView.navigationDelegate as? FileWebView.Coordinator)
        let action = PDFNavigationAction(url: try XCTUnwrap(URL(string: "https://preview.invalid/api/assets/report.pdf")))
        coordinator.webView(webView, decidePolicyFor: action) { _ in }
        for _ in 0..<20 {
            // discipline-allow: test-fixed-sleep Allow SwiftUI to reconcile the navigation state.
            try await Task.sleep(for: .milliseconds(25))
            host.layoutSubtreeIfNeeded()
        }
        XCTAssertTrue(descendant(host, WKWebView.self) === webView, "Document web view was unmounted")
    }

    private func descendant<T: NSView>(_ root: NSView, _ type: T.Type) -> T? {
        if let match = root as? T { return match }
        for child in root.subviews {
            if let match = descendant(child, type) { return match }
        }
        return nil
    }

    private final class PDFNavigationAction: WKNavigationAction {
        let url: URL
        init(url: URL) { self.url = url; super.init() }
        override var request: URLRequest { URLRequest(url: url) }
        override var targetFrame: WKFrameInfo? { nil }
    }
    #endif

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
