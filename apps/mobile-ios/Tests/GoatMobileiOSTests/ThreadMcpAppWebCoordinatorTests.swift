#if canImport(WebKit)
import WebKit
import XCTest
@testable import GoatMobileiOSCore

/// Independent review of #6703: the configured web view and the coordinator's WebKit entry points, inspected without a
/// simulator (the same WebKit types on macOS).
@MainActor
final class ThreadMcpAppWebCoordinatorTests: XCTestCase {
    func testDeclaredPermissionsAreScoped() {
        let camera = GoatMcpAppPermissions(camera: true, geolocation: true, clipboardWrite: true)
        XCTAssertEqual(ThreadMcpAppDocument.allowAttribute(camera), "camera; clipboard-write")
        XCTAssertEqual(ThreadMcpAppWebCoordinator.mediaDecision(.camera, permissions: camera), .prompt)
        XCTAssertEqual(ThreadMcpAppWebCoordinator.mediaDecision(.microphone, permissions: camera), .deny)
        XCTAssertEqual(ThreadMcpAppWebCoordinator.mediaDecision(.cameraAndMicrophone, permissions: camera), .deny)
        XCTAssertEqual(ThreadMcpAppDocument.allowAttribute(nil), "")
    }
    private let asset = URL(string: "https://host.test/assets/app.html?token=one")!

    private final class Events {
        var messages: [(Data, Bool)] = []
        var loaded = 0, failed = 0, navigated = 0
        var rejected: [(String, ThreadMcpAppHost.Rejection)] = []
    }

    private func coordinator(generation: Int = 1, events: Events = Events()) -> ThreadMcpAppWebCoordinator {
        ThreadMcpAppWebCoordinator(asset: asset, secret: "secret", generation: generation,
                                   onMessage: { events.messages.append(($0, $1)) }, onNavigated: { events.navigated += 1 },
                                   onTerminated: {}, onLoaded: { events.loaded += 1 }, onFailed: { events.failed += 1 },
                                   onRejected: { events.rejected.append(($0.map { String(describing: $0) } ?? "null", $1)) })
    }

    /// P0: a long-press link preview would fetch and open a link outside the navigation policy, the CSP and the link
    /// confirmation. RN's WebView keeps link previews off (react-native-webview `allowsLinkPreview` defaults to false).
    func testTheAppWebViewHasNoLinkPreviewAndCannotOpenWindows() {
        let view = coordinator().createWebView()
        XCTAssertFalse(view.allowsLinkPreview)
        XCTAssertFalse(view.configuration.preferences.javaScriptCanOpenWindowsAutomatically)
    }

    /// P1-1: a restarted document gets a new web view even when SwiftUI keeps the same view in the same frame; the dead
    /// document's view is released (RN keys the WebView by document and generation, `McpAppWebView.tsx:733`).
    func testANewDocumentReplacesTheWebViewInPlace() throws {
        let container = ThreadMcpAppWebContainer(frame: CGRect(x: 0, y: 0, width: 320, height: 200))
        let first = coordinator(generation: 1), second = coordinator(generation: 2)
        container.show(first)
        let firstView = try XCTUnwrap(first.webView)
        XCTAssertEqual(container.subviews.count, 1)
        XCTAssertTrue(container.subviews.first === firstView)
        container.show(first)
        XCTAssertTrue(first.webView === firstView, "the same document keeps its view and does not reload")
        container.show(second)
        XCTAssertEqual(container.subviews.count, 1)
        XCTAssertTrue(container.subviews.first === second.webView)
        XCTAssertNil(first.webView, "the dead document's view is released")
        XCTAssertNil(firstView.superview)
        XCTAssertNil(firstView.navigationDelegate, "a released view keeps no tie to its document")
        XCTAssertNil(firstView.uiDelegate)
        XCTAssertTrue(firstView.configuration.userContentController.userScripts.isEmpty)
        container.clear()
        XCTAssertTrue(container.subviews.isEmpty)
        XCTAssertNil(second.webView)
    }

    /// P1-4: an expired or refused asset (HTTP >= 400) or a body WebKit cannot show is cancelled and reported, so the screen
    /// offers Reload instead of a blank frame (RN `onHttpError` / `onError`, `McpAppWebView.tsx:756-757`).
    func testAFailedAssetResponseIsCancelledAndReported() {
        let events = Events()
        let document = coordinator(events: events)
        func response(_ status: Int) -> URLResponse {
            HTTPURLResponse(url: asset, statusCode: status, httpVersion: "HTTP/1.1", headerFields: nil)!
        }
        XCTAssertEqual(document.responsePolicy(response(200), canShowMIMEType: true), .allow)
        XCTAssertEqual(events.failed, 0)
        XCTAssertEqual(document.responsePolicy(response(403), canShowMIMEType: true), .cancel)
        XCTAssertEqual(document.responsePolicy(response(500), canShowMIMEType: true), .cancel)
        XCTAssertEqual(document.responsePolicy(response(200), canShowMIMEType: false), .cancel)
        XCTAssertEqual(events.failed, 3)
        let view = document.createWebView()
        document.webView(view, didFailProvisionalNavigation: nil, withError: URLError(.cannotFindHost))
        document.webView(view, didFail: nil, withError: URLError(.timedOut))
        XCTAssertEqual(events.failed, 5)
    }

    /// P1-5 and P1-6: the relay's envelope. Only the main frame, this secret and this generation pass; the app's message arrives
    /// as JSON text and is never re-encoded; an oversized one never crosses, the relay names its id for the error reply.
    func testTheRelayEnvelope() throws {
        let events = Events()
        let document = coordinator(generation: 3, events: events)
        let base: [String: Any] = ["secret": "secret", "generation": 3, "source": true]
        func envelope(_ extra: [String: Any]) -> [String: Any] { base.merging(extra) { $1 } }
        let json = #"{"jsonrpc":"2.0","id":1,"method":"ping"}"#
        document.receive(body: envelope(["json": json, "active": true]), isMainFrame: true)
        XCTAssertEqual(events.messages.count, 1)
        XCTAssertEqual(events.messages.first.map { String(decoding: $0.0, as: UTF8.self) }, json)
        XCTAssertEqual(events.messages.first?.1, true)
        document.receive(body: envelope(["json": json]), isMainFrame: false)
        document.receive(body: envelope(["json": json, "secret": "forged"]), isMainFrame: true)
        document.receive(body: envelope(["json": json, "generation": 2]), isMainFrame: true)
        document.receive(body: envelope(["json": json, "source": false]), isMainFrame: true)
        document.receive(body: envelope(["message": ["jsonrpc": "2.0", "method": "ping"]]), isMainFrame: true)
        let oversized = #"{"jsonrpc":"2.0","method":"x","params":{"p":""#
            + String(repeating: "a", count: ThreadMcpAppHost.maxMessageBytes) + #""}}"#
        document.receive(body: envelope(["json": oversized]), isMainFrame: true)
        XCTAssertEqual(events.messages.count, 1, "foreign, forged, stale, unsourced, re-encoded and oversized envelopes never reach the host")
        document.receive(body: envelope(["rejected": "too-large", "id": "big"]), isMainFrame: true)
        document.receive(body: envelope(["rejected": "not-json", "id": 9]), isMainFrame: true)
        document.receive(body: envelope(["rejected": "too-large", "id": true]), isMainFrame: true)
        // The oversized message and a rejection without a usable id are answered with `id: null` (#6703 fix-check P1-5).
        XCTAssertEqual(events.rejected.map(\.0), ["null", "big", "9", "null"])
        XCTAssertEqual(events.rejected.map(\.1), [.tooLarge, .tooLarge, .notJSON, .tooLarge])
        document.receive(body: envelope(["loaded": true]), isMainFrame: true)
        document.receive(body: envelope(["navigated": true]), isMainFrame: true)
        XCTAssertEqual(events.loaded, 1)
        XCTAssertEqual(events.navigated, 1)
    }

    /// P1-6: the navigation policy as WebKit asks it: only the outer blank document and the exact minted asset in the app's
    /// frame; no new windows, no downloads, no other page in the main frame.
    func testTheNavigationPolicy() {
        let document = coordinator()
        XCTAssertTrue(document.allowsNavigation(to: URL(string: "about:blank")!, mainFrame: true, newWindow: false, download: false))
        XCTAssertTrue(document.allowsNavigation(to: asset, mainFrame: false, newWindow: false, download: false))
        XCTAssertFalse(document.allowsNavigation(to: asset, mainFrame: true, newWindow: false, download: false))
        XCTAssertFalse(document.allowsNavigation(to: asset, mainFrame: false, newWindow: true, download: false))
        XCTAssertFalse(document.allowsNavigation(to: asset, mainFrame: false, newWindow: false, download: true))
        XCTAssertFalse(document.allowsNavigation(to: URL(string: "https://evil.test/")!, mainFrame: false, newWindow: false, download: false))
        XCTAssertFalse(document.allowsNavigation(to: URL(string: "https://host.test/assets/app.html?token=two")!, mainFrame: false,
                                                 newWindow: false, download: false))
    }
}
#endif
