import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadMcpAppBridgeTests: XCTestCase {
    private final class BindingState { var value: String? = "old"; var opened = false }
    func testToolInfoMustBeCallable() async throws {
        let client = TestMcpClient()
        let bridge = ThreadMcpAppBridge(client: client, target: .init(threadID: "source", itemID: "item", environmentID: nil),
                                        server: "server", conversationID: "conversation", binding: { "binding" },
                                        confirm: { _ in true }, send: { _ in }, open: { _ in true }, share: { _, _, _ in true })
        do { _ = try await bridge.callTool("tool", arguments: [:]); XCTFail("tool must be refused") }
        catch { XCTAssertEqual((error as? ThreadMcpAppHostRefusal)?.message, "This app cannot call that tool.") }
        let calls = await client.calls()
        XCTAssertEqual(calls, [.toolInfo(name: "tool")])
    }

    func testNumericToolPermissionsAreRejected() async throws {
        let client = TestMcpClient(info: "{\"callable\":1,\"readOnly\":1}")
        let bridge = ThreadMcpAppBridge(client: client, target: .init(threadID: "source", itemID: "item", environmentID: nil),
                                        server: "server", conversationID: "conversation", binding: { "binding" },
                                        confirm: { _ in true }, send: { _ in }, open: { _ in true }, share: { _, _, _ in true })
        do { _ = try await bridge.callTool("tool", arguments: [:]); XCTFail("numeric permission must be rejected") }
        catch { XCTAssertEqual((error as? ThreadMcpAppHostRefusal)?.message, "Invalid tool information.") }
        let calls = await client.calls()
        XCTAssertEqual(calls, [.toolInfo(name: "tool")])
    }

    func testToolCannotRunAfterDocumentChangesDuringConfirmation() async throws {
        let client = TestMcpClient(info: "{\"callable\":true,\"readOnly\":false}")
        let state = BindingState()
        let bridge = ThreadMcpAppBridge(client: client, target: .init(threadID: "source", itemID: "item", environmentID: nil),
            server: "server", conversationID: "conversation", binding: { state.value },
            confirm: { _ in state.value = "new"; return true }, send: { _ in }, open: { _ in true }, share: { _, _, _ in true })
        do { _ = try await bridge.callTool("tool", arguments: [:]); XCTFail("stale document must be refused") } catch { }
        let calls = await client.calls()
        XCTAssertEqual(calls, [.toolInfo(name: "tool")])
    }

    func testLinkCannotOpenAfterDocumentChangesDuringConfirmation() async {
        let state = BindingState()
        let bridge = ThreadMcpAppBridge(client: TestMcpClient(), target: .init(threadID: "source", itemID: "item", environmentID: nil),
            server: "server", conversationID: "conversation", binding: { state.value },
            confirm: { _ in state.value = "new"; return true }, send: { _ in },
            open: { _ in state.opened = true; return true }, share: { _, _, _ in true })
        do { try await bridge.openLink("https://example.test"); XCTFail("stale document must be refused") } catch { }
        XCTAssertFalse(state.opened)
    }

    func testRevisionlessToolCallRefreshesUntilResult() async throws {
        let client = TestMcpClient()
        let model = ThreadDetailViewModel(threadID: "conversation", client: PreviewGoatCoreClient())
        let reference = GoatMcpAppReference(attachmentID: "asset", server: "server", tool: "tool",
            resourceURI: "ui://example", sourceThreadID: "source", itemID: "item")
        let runtime = ThreadMcpAppRuntime(client: client, viewModel: model, environmentID: nil, reference: reference,
                                         slotID: "test", openURL: { _ in true })
        await runtime.start()
        await runtime.refresh(reference: reference)
        let beforeResult = await client.toolCallCount()
        XCTAssertEqual(beforeResult, 2)
        await client.provideResult()
        await runtime.refresh(reference: reference)
        await runtime.refresh(reference: reference)
        let afterResult = await client.toolCallCount()
        XCTAssertEqual(afterResult, 3)
        await runtime.requestedTeardown(generation: runtime.generation - 1)
        XCTAssertEqual(runtime.status, .ready, "an older document's request tears nothing down")
        await runtime.requestedTeardown(generation: runtime.generation)
        XCTAssertEqual(String(describing: runtime.status), "closed")
    }

    private func revisionlessRuntime(_ client: TestMcpClient) -> ThreadMcpAppRuntime {
        let model = ThreadDetailViewModel(threadID: "conversation", client: PreviewGoatCoreClient())
        let reference = GoatMcpAppReference(attachmentID: "asset", server: "server", tool: "tool",
            resourceURI: "ui://example", sourceThreadID: "source", itemID: "item")
        return ThreadMcpAppRuntime(client: client, viewModel: model, environmentID: nil, reference: reference,
                                   slotID: "test-\(UUID().uuidString)", openURL: { _ in true })
    }

    /// Independent review P2-7: a result read while no host exists is not counted as delivered, so it is read again.
    func testAResultReadWithoutAHostIsReadAgain() async throws {
        let client = TestMcpClient()
        await client.provideResult()
        let runtime = revisionlessRuntime(client)
        let reference = GoatMcpAppReference(attachmentID: "asset", server: "server", tool: "tool",
            resourceURI: "ui://example", sourceThreadID: "source", itemID: "item")
        await runtime.refresh(reference: reference)
        await runtime.refresh(reference: reference)
        let reads = await client.toolCallCount()
        XCTAssertEqual(reads, 2)
    }

    /// Independent review P2-3: a stopped document is never `.ready` without a web view (a blank gap in the feed).
    func testAStoppedDocumentShowsLoading() async throws {
        let runtime = revisionlessRuntime(TestMcpClient())
        await runtime.start()
        XCTAssertEqual(runtime.status, .ready)
        runtime.stop()
        XCTAssertEqual(runtime.status, .loading)
        XCTAssertNil(runtime.coordinator)
    }
}

private actor TestMcpClient: GoatCoreMcpAppClient {
    private var requests: [GoatMcpAppRequest] = []
    private let info: String
    private var fetches = 0
    private var result: Data?
    init(info: String = "{\"callable\":false,\"readOnly\":true}") { self.info = info }
    func calls() -> [GoatMcpAppRequest] { requests }
    func toolCallCount() -> Int { fetches }
    func provideResult() { result = Data("{\"content\":[]}".utf8) }
    func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data {
        requests.append(request)
        return Data(info.utf8)
    }
    func mcpAppAssetURL(threadID: String, environmentID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL {
        GoatMcpAppAssetURL(url: URL(string: "https://example.test/app")!, expiresAt: .distantFuture)
    }
    func mcpAppToolCall(threadID: String, environmentID: String?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall {
        fetches += 1
        return GoatMcpAppToolCall(arguments: Data("{}".utf8), result: result)
    }
}
