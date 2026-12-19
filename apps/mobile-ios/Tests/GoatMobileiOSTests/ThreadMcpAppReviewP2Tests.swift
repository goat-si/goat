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
                // Never answers on its own; only cancellation ends it.
                let (stream, continuation) = AsyncStream.makeStream(of: Int.self)
                for await _ in stream {}
                withExtendedLifetime(continuation) {}
                cancelled = Task.isCancelled
                throw CancellationError()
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
    /// P1-5 fix-check: an oversized relay message or an oversized id never reaches the host; the rejection carries no id.
    func testOversizedRelayMessagesAndIdsAreRejectedWithoutTheirId() {
        var messages = 0
        var rejected: [(Any?, ThreadMcpAppHost.Rejection)] = []
        let document = ThreadMcpAppWebCoordinator(asset: asset, secret: "s", generation: 1,
                                                  onMessage: { _, _ in messages += 1 }, onNavigated: {}, onTerminated: {},
                                                  onRejected: { rejected.append(($0, $1)) })
        let base: [String: Any] = ["secret": "s", "generation": NSNumber(value: 1), "source": NSNumber(value: true)]
        let hugeID = String(repeating: "x", count: 4 * 1024 * 1024)
        document.receive(body: base.merging(["json": #"{"jsonrpc":"2.0","method":"ping","id":""# + hugeID + #""}"#]) { $1 }, isMainFrame: true)
        document.receive(body: base.merging(["rejected": "too-large", "id": hugeID]) { $1 }, isMainFrame: true)
        document.receive(body: base.merging(["rejected": "not-json", "id": "ok-id"]) { $1 }, isMainFrame: true)
        XCTAssertEqual(messages, 0)
        guard rejected.count == 3 else { return XCTFail("expected three rejections, got \(rejected.count)") }
        XCTAssertNil(rejected[0].0)
        XCTAssertEqual(rejected[0].1, .tooLarge)
        XCTAssertNil(rejected[1].0, "an id over 256 characters is dropped, not echoed")
        XCTAssertEqual(rejected[2].0 as? String, "ok-id")
    }

    /// Fix-check P2: a load WebKit cancels (a newer load replacing it) is not a failure.
    func testACancelledLoadIsNotAFailure() {
        var failed = 0
        let document = ThreadMcpAppWebCoordinator(asset: asset, secret: "s", generation: 1, onMessage: { _, _ in },
                                                  onNavigated: {}, onTerminated: {}, onFailed: { failed += 1 })
        let view = document.createWebView()
        document.webView(view, didFailProvisionalNavigation: nil, withError: URLError(.cancelled))
        document.webView(view, didFail: nil, withError: URLError(.cancelled))
        XCTAssertEqual(failed, 0)
        document.webView(view, didFail: nil, withError: URLError(.notConnectedToInternet))
        XCTAssertEqual(failed, 1)
    }

    /// P2-3: the pool lets a slot go when its view leaves, empties in the background, keeps one under memory pressure and
    /// A lazy list can show a view's new copy before the old copy disappears; the old copy's release must not free the slot
    /// the new copy holds (seen once on the simulator as "App paused." on first arrival).
    func testAnOldViewCopyLeavingKeepsTheNewCopysSlot() {
        let pool = LiveHtmlWebViewPoolCoordinator()
        let old = UUID(), new = UUID()
        pool.acquire(slotID: "mcp", holder: old)
        pool.acquire(slotID: "mcp", holder: new)
        pool.release(slotID: "mcp", holder: old)
        XCTAssertEqual(pool.activeSlotIDs, ["mcp"])
        pool.release(slotID: "mcp", holder: new)
        XCTAssertTrue(pool.activeSlotIDs.isEmpty)
        pool.transition(to: .background)
        pool.transition(to: .normal)
        XCTAssertTrue(pool.activeSlotIDs.isEmpty, "a slot with no holder left does not come back")
    }

    /// Final-check P2: a memory warning while the app is in the background mounts nothing; the background cap stays 0 (RN
    /// `widgetWebViewLru.ts:99-103,393-399`). Returning to the foreground gives the on-screen slots back.
    func testAMemoryWarningInTheBackgroundMountsNothing() {
        let pool = LiveHtmlWebViewPoolCoordinator()
        pool.acquire(slotID: "a")
        pool.acquire(slotID: "b")
        pool.transition(to: .background)
        pool.transition(to: .memoryWarning)
        XCTAssertTrue(pool.activeSlotIDs.isEmpty)
        XCTAssertEqual(pool.poolState, .background)
        pool.transition(to: .normal)
        XCTAssertEqual(pool.activeSlotIDs, ["a", "b"])
    }

    /// gives the on-screen slots back when the app returns (RN `widgetWebViewLru.ts:393-404,459`, `unregisterSlot`).
    func testThePoolFollowsTheViewsAndTheApp() {
        let pool = LiveHtmlWebViewPoolCoordinator()
        pool.acquire(slotID: "a")
        pool.acquire(slotID: "b")
        XCTAssertEqual(pool.activeSlotIDs, ["a", "b"])
        pool.transition(to: .background)
        XCTAssertTrue(pool.activeSlotIDs.isEmpty)
        pool.transition(to: .normal)
        XCTAssertEqual(pool.activeSlotIDs, ["a", "b"], "the slots still on screen come back")
        pool.transition(to: .memoryWarning)
        XCTAssertEqual(pool.activeSlotIDs, ["b"], "the most recent one stays")
        pool.transition(to: .normal)
        pool.release(slotID: "a")
        XCTAssertEqual(pool.activeSlotIDs, ["b"])
        pool.transition(to: .background)
        pool.transition(to: .normal)
        XCTAssertEqual(pool.activeSlotIDs, ["b"], "a released slot does not come back")
    }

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
