#if canImport(WebKit)
import WebKit
import XCTest
@testable import GoatMobileiOSCore

/// Independent review of #6703, P2 and P3 rows that touch the trust boundary, navigation, consent and limits.
@MainActor
final class ThreadMcpAppReviewP2Tests: XCTestCase {
    private let asset = URL(string: "https://host.test/assets/app.html?token=one")!

    /// P2-1: same-document fragments stay allowed and the minted asset must itself be a plain http(s) URL (RN
    /// `shouldAllowMcpAppNavigation` and `parseHttpUrl`, `McpAppWebView.tsx:85-98,120-144`).
    func testNavigationIgnoresFragmentsAndRefusesUnsafeAssets() {
        XCTAssertTrue(ThreadMcpAppDocument.allowsNavigation(URL(string: "https://host.test/assets/app.html?token=one#tab")!, asset: asset))
        XCTAssertTrue(ThreadMcpAppDocument.allowsNavigation(URL(string: "about:blank#top")!, asset: asset))
        let file = URL(string: "file:///private/var/app.html")!
        XCTAssertFalse(ThreadMcpAppDocument.allowsNavigation(file, asset: file))
        let credentials = URL(string: "https://user:pass@host.test/app.html")!
        XCTAssertFalse(ThreadMcpAppDocument.allowsNavigation(credentials, asset: credentials))
    }

    /// P2-2: the relay's generation is a number and its source flag a real boolean; WebKit bridges JavaScript booleans and
    /// numbers to the same NSNumber, so `true` must not pass as generation 1 or `1` as source.
    func testTheEnvelopeRefusesBooleanGenerationAndNumericSource() {
        var messages = 0
        let document = ThreadMcpAppWebCoordinator(asset: asset, secret: "secret", generation: 1,
                                                  onMessage: { _, _ in messages += 1 }, onNavigated: {}, onTerminated: {})
        let json = #"{"jsonrpc":"2.0","method":"ping","id":1}"#
        document.receive(body: ["secret": "secret", "generation": NSNumber(value: true), "source": NSNumber(value: true), "json": json],
                         isMainFrame: true)
        document.receive(body: ["secret": "secret", "generation": NSNumber(value: 1), "source": NSNumber(value: 1), "json": json],
                         isMainFrame: true)
        XCTAssertEqual(messages, 0)
        document.receive(body: ["secret": "secret", "generation": NSNumber(value: 1), "source": NSNumber(value: true), "json": json],
                         isMainFrame: true)
        XCTAssertEqual(messages, 1)
    }

    /// P2-4: media never plays without a tap (RN `mediaPlaybackRequiresUserAction`).
    func testMediaNeedsATap() {
        let document = ThreadMcpAppWebCoordinator(asset: asset, secret: "s", generation: 1,
                                                  onMessage: { _, _ in }, onNavigated: {}, onTerminated: {})
        let view = document.createWebView()
        XCTAssertEqual(view.configuration.mediaTypesRequiringUserActionForPlayback, .all)
    }

    /// P2-5: a file the app names "." or ".." is saved as "attachment" (RN `downloadFileName`, `attachmentDownload.ts:33`).
    func testADotOnlyDownloadNameIsSaved() throws {
        for name in [".", "..", "..."] {
            let file = try ThreadMediaShare.generatedFile(data: Data("x".utf8), name: name)
            defer { ThreadMediaShare.discard(file) }
            XCTAssertEqual(file.lastPathComponent, "attachment")
        }
    }

    /// P2-9: a document that goes away cancels the requests it still runs.
    func testDisposeCancelsRequestsInFlight() async {
        var cancelled = false
        let host = ThreadMcpAppHost(options: ThreadMcpAppHostOptions(
            hostVersion: "1", sandbox: [:], post: { _ in }, hostContext: { [:] },
            callTool: { _, _ in
                do { try await Task.sleep(for: .seconds(30)) } catch { cancelled = true; throw error }
                return [:]
            },
            readResource: { _ in [:] }, openLink: { _ in }, sendMessage: { _ in }, updateModelContext: { _, _ in },
            requestDisplayMode: { $0 }, downloadFile: { _ in }, onRequestTeardown: {}, onSizeChanged: { _, _ in }))
        host.receive(try! JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "id": 1, "method": "tools/call",
                                                                  "params": ["name": "slow", "arguments": [String: Any]()]]))
        await Task.yield()
        host.dispose()
        await host.settle()
        XCTAssertTrue(cancelled)
        XCTAssertEqual(host.retainedRequestCount, 0)
    }

    /// P3-1: `"arguments": null` is an empty argument object (RN `params.arguments ?? {}`, `host.ts:261`).
    func testNullToolArgumentsAreEmpty() async {
        var called: [String: Any]?
        var sent: [[String: Any]] = []
        let host = ThreadMcpAppHost(options: ThreadMcpAppHostOptions(
            hostVersion: "1", sandbox: [:], post: { sent.append((try? JSONSerialization.jsonObject(with: $0)) as? [String: Any] ?? [:]) },
            hostContext: { [:] }, callTool: { _, arguments in called = arguments; return ["content": [Any]()] },
            readResource: { _ in [:] }, openLink: { _ in }, sendMessage: { _ in }, updateModelContext: { _, _ in },
            requestDisplayMode: { $0 }, downloadFile: { _ in }, onRequestTeardown: {}, onSizeChanged: { _, _ in }))
        host.receive(Data(#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"read","arguments":null}}"#.utf8))
        await host.settle()
        XCTAssertNotNil(called)
        XCTAssertEqual(called?.count, 0)
        XCTAssertNil(sent.first?["error"])
    }

    /// P2-2: only the relay's own handler, from this document's web view and its blank outer page.
    /// P2-5: a share sheet the person closes without sharing still answers the download (RN `shareGeneratedAttachment` returns
    /// true once the sheet closes, `attachmentDownload.ts:343-358`); only no sheet at all is "not available", and a share
    /// error is the error.
    func testADownloadIsAnsweredByHowTheShareSheetClosed() throws {
        XCTAssertTrue(try ThreadMediaShareOutcome.completed.downloadShared())
        XCTAssertTrue(try ThreadMediaShareOutcome.dismissed.downloadShared())
        XCTAssertFalse(try ThreadMediaShareOutcome.unavailable.downloadShared())
        XCTAssertThrowsError(try ThreadMediaShareOutcome.failed("No access to the file.").downloadShared()) { error in
            XCTAssertEqual((error as? ThreadMcpAppHostRefusal)?.message, "No access to the file.")
        }
    }

    func testOnlyTheRelayOnItsOwnPageIsHeard() {
        let blank = URL(string: "about:blank")
        XCTAssertTrue(ThreadMcpAppWebCoordinator.acceptsSender(name: "mcpRelay", frameURL: blank, sameWebView: true))
        XCTAssertFalse(ThreadMcpAppWebCoordinator.acceptsSender(name: "other", frameURL: blank, sameWebView: true))
        XCTAssertFalse(ThreadMcpAppWebCoordinator.acceptsSender(name: "mcpRelay", frameURL: blank, sameWebView: false))
        XCTAssertFalse(ThreadMcpAppWebCoordinator.acceptsSender(name: "mcpRelay", frameURL: URL(string: "https://evil.test/"), sameWebView: true))
        XCTAssertFalse(ThreadMcpAppWebCoordinator.acceptsSender(name: "mcpRelay", frameURL: nil, sameWebView: true))
    }

    /// P2-1: an inline `data:` document is the demo client's alone; a live asset must be plain http(s).
    func testOnlyTheDemoMayLoadAnInlineDocument() {
        let inline = URL(string: "data:text/html;base64,PGgxPmhpPC9oMT4=")!
        XCTAssertTrue(ThreadMcpAppDocument.acceptsAsset(inline, allowsInlineDocument: true))
        XCTAssertFalse(ThreadMcpAppDocument.acceptsAsset(inline, allowsInlineDocument: false))
        XCTAssertTrue(ThreadMcpAppDocument.acceptsAsset(asset, allowsInlineDocument: false))
        XCTAssertFalse(ThreadMcpAppDocument.acceptsAsset(URL(string: "javascript:alert(1)")!, allowsInlineDocument: true))
        XCTAssertFalse(ThreadMcpAppDocument.acceptsAsset(URL(string: "file:///tmp/app.html")!, allowsInlineDocument: true))
        XCTAssertFalse(ThreadMcpAppDocument.acceptsAsset(URL(string: "https:///app.html")!, allowsInlineDocument: false))
    }
}
#endif
