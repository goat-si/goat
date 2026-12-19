#if canImport(WebKit)
import XCTest
@testable import GoatMobileiOSCore

/// C4 review P1 on the inline MCP app: a replaced web view's late callbacks must not reach the new document
/// (RN guards the current host, `McpAppWebView.tsx:533-540`).
@MainActor
final class ThreadMcpAppRuntimeTests: XCTestCase {
    private func runtime() async throws -> ThreadMcpAppRuntime {
        let client = PreviewGoatCoreClient()
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
        await model.load()
        let detail = try await client.loadThreadDetail(threadID: "thr-ios-scaffold", machineID: nil)
        let reference = try XCTUnwrap(detail.feed?.entries.compactMap { entry -> GoatMcpAppReference? in
            guard case .item(let item) = entry, case .mcpApp(_, _, let reference) = item.content else { return nil }
            return reference
        }.first)
        return ThreadMcpAppRuntime(client: client, viewModel: model, environmentID: nil, reference: reference,
                                   slotID: "test-\(UUID().uuidString)", openURL: { _ in false })
    }

    func testAReplacedWebViewsCallbacksDoNotReachTheNewDocument() async throws {
        let runtime = try await runtime()
        await runtime.start()
        let old = try XCTUnwrap(runtime.coordinator)
        await runtime.start()
        let current = try XCTUnwrap(runtime.coordinator)
        XCTAssertFalse(old === current)
        let heightBefore = runtime.height
        let size = try JSONSerialization.data(withJSONObject: ["jsonrpc": "2.0", "method": "ui/notifications/size-changed", "params": ["height": 111]])
        old.onMessage(size, false)
        XCTAssertEqual(runtime.height, heightBefore, "the old document's message is dropped")
        old.onNavigated()
        XCTAssertEqual(runtime.status, .ready, "the old document's navigation does not stop the new one")
        old.onTerminated()
        XCTAssertEqual(runtime.status, .ready)
        XCTAssertTrue(runtime.coordinator === current, "the old document's crash does not restart the new one")
        current.onMessage(size, false)
        XCTAssertEqual(runtime.height, 111, "the current document still reaches the host")
    }

    func testLoadFailureNamesTheServer() async throws {
        let runtime = try await runtime()
        await runtime.start()
        let coordinator = try XCTUnwrap(runtime.coordinator)
        coordinator.onFailed()
        guard case .failed(let message) = runtime.status else { return XCTFail("Expected a load failure") }
        XCTAssertTrue(message.hasPrefix("Unable to load the "))
        XCTAssertTrue(message.hasSuffix(" app"))
    }
}
#endif
