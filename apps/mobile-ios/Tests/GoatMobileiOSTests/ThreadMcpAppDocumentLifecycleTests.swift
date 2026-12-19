#if canImport(WebKit)
import XCTest
@testable import GoatMobileiOSCore

/// Independent review of #6703: confirmations resolve after their sheet is gone (P1-2), a document shows as loading until its
/// frame loads and fails visibly with Reload (P1-4), and the download path reaches the share sheet only then (P1-6).
@MainActor
final class ThreadMcpAppDocumentLifecycleTests: XCTestCase {
    private final class Shares { var files: [(Data, String, String?)] = []; var answer = true }

    private func runtime(shares: Shares = Shares()) async throws -> ThreadMcpAppRuntime {
        let client = PreviewGoatCoreClient()
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
        await model.load()
        let detail = try await client.loadThreadDetail(threadID: "thr-ios-scaffold", machineID: nil)
        let reference = try XCTUnwrap(detail.feed?.entries.compactMap { entry -> GoatMcpAppReference? in
            guard case .item(let item) = entry, case .mcpApp(_, _, let reference) = item.content else { return nil }
            return reference
        }.first)
        return ThreadMcpAppRuntime(client: client, viewModel: model, environmentID: nil, reference: reference,
                                   slotID: "test-\(UUID().uuidString)", openURL: { _ in false },
                                   share: { bytes, name, mime in shares.files.append((bytes, name, mime)); return shares.answer },
                                   loadTimeout: .seconds(600))
    }

    private func post(_ runtime: ThreadMcpAppRuntime, _ message: [String: Any]) throws {
        let coordinator = try XCTUnwrap(runtime.coordinator)
        coordinator.onMessage(try JSONSerialization.data(withJSONObject: message), false)
    }

    private func initialize(_ runtime: ThreadMcpAppRuntime) throws {
        try post(runtime, ["jsonrpc": "2.0", "id": "init", "method": "ui/initialize", "params": [String: Any]()])
        try post(runtime, ["jsonrpc": "2.0", "method": "ui/notifications/initialized"])
    }

    private func until(_ condition: () -> Bool) async {
        for _ in 0..<2_000 where !condition() { await Task.yield() }
    }

    func testAnAnswerResolvesOnlyAfterTheSheetIsGone() async throws {
        let runtime = try await runtime()
        await runtime.start()
        var result: Bool?
        let asking = Task { result = await runtime.ask(ThreadMcpAppConfirmation(title: "Save a file from server?", detail: "a.txt", action: "Save")) }
        await until { runtime.confirmation != nil }
        XCTAssertNotNil(runtime.confirmation)
        let second = await runtime.ask(ThreadMcpAppConfirmation(title: "Open a link?", detail: "https://x.test", action: "Open"))
        XCTAssertFalse(second, "one confirmation at a time; a second request is declined")
        runtime.answer(true)
        XCTAssertNil(runtime.confirmation, "the button dismisses the sheet")
        for _ in 0..<50 { await Task.yield() }
        XCTAssertNil(result, "the app waits until the sheet has finished going away")
        runtime.sheetDismissed()
        await asking.value
        XCTAssertEqual(result, true)
    }

    func testSwipingTheSheetAwayDeclines() async throws {
        let runtime = try await runtime()
        await runtime.start()
        var result: Bool?
        let asking = Task { result = await runtime.ask(ThreadMcpAppConfirmation(title: "Send?", detail: "hi", action: "Send")) }
        await until { runtime.confirmation != nil }
        runtime.confirmation = nil
        runtime.sheetDismissed()
        await asking.value
        XCTAssertEqual(result, false)
    }

    func testADownloadReachesTheShareSheetOnlyAfterTheConfirmationIsGone() async throws {
        let shares = Shares()
        let runtime = try await runtime(shares: shares)
        await runtime.start()
        try initialize(runtime)
        try post(runtime, ["jsonrpc": "2.0", "id": "dl", "method": "ui/download-file", "params": [
            "contents": [["type": "resource", "resource": ["uri": "file:///report.txt", "mimeType": "text/plain", "text": "hello"]]],
        ]])
        await until { runtime.confirmation != nil }
        XCTAssertEqual(runtime.confirmation?.action, "Save")
        runtime.answer(true)
        for _ in 0..<50 { await Task.yield() }
        XCTAssertTrue(shares.files.isEmpty, "the share sheet must not be presented over the closing confirmation")
        runtime.sheetDismissed()
        await until { !shares.files.isEmpty }
        XCTAssertEqual(shares.files.first?.1, "report.txt")
        XCTAssertEqual(shares.files.first?.2, "text/plain")
        XCTAssertEqual(shares.files.first.map { String(decoding: $0.0, as: UTF8.self) }, "hello")
    }

    func testADeclinedDownloadSharesNothing() async throws {
        let shares = Shares()
        let runtime = try await runtime(shares: shares)
        await runtime.start()
        try initialize(runtime)
        try post(runtime, ["jsonrpc": "2.0", "id": "dl", "method": "ui/download-file", "params": [
            "contents": [["type": "resource", "resource": ["uri": "file:///report.txt", "text": "hello"]]],
        ]])
        await until { runtime.confirmation != nil }
        runtime.answer(false)
        runtime.sheetDismissed()
        for _ in 0..<200 { await Task.yield() }
        XCTAssertTrue(shares.files.isEmpty)
    }

    func testTheDocumentIsLoadingUntilItsFrameLoads() async throws {
        let runtime = try await runtime()
        await runtime.start()
        XCTAssertEqual(runtime.status, .ready)
        XCTAssertFalse(runtime.loaded, "the web view is mounted but shows the loading state")
        try XCTUnwrap(runtime.coordinator).onLoaded()
        XCTAssertTrue(runtime.loaded)
    }

    func testAFailedLoadOffersReload() async throws {
        let runtime = try await runtime()
        await runtime.start()
        let failed = try XCTUnwrap(runtime.coordinator)
        failed.onFailed()
        XCTAssertEqual(runtime.status, .failed("Unable to load the Preview app"))
        XCTAssertNil(runtime.coordinator)
        failed.onFailed()
        await runtime.reload()
        XCTAssertEqual(runtime.status, .ready)
        XCTAssertFalse(runtime.coordinator === failed)
    }

    /// A frame that never starts the app (a failed load WebKit does not report for a subframe) fails at its load deadline; a
    /// replaced document's deadline and a started app's deadline change nothing.
    func testAnAppThatNeverInitializesFailsAtItsLoadDeadline() async throws {
        let runtime = try await runtime()
        await runtime.start()
        runtime.loadDeadlinePassed(generation: runtime.generation - 1)
        XCTAssertEqual(runtime.status, .ready, "an older document's deadline does nothing")
        runtime.loadDeadlinePassed(generation: runtime.generation)
        XCTAssertEqual(runtime.status, .failed("Unable to load the Preview app"))
        let started = try await self.runtime()
        await started.start()
        try initialize(started)
        started.loadDeadlinePassed(generation: started.generation)
        XCTAssertEqual(started.status, .ready, "an app that initialized keeps running")
    }
}
#endif
