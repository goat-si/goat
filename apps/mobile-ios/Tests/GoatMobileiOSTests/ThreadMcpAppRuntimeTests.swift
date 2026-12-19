#if canImport(WebKit)
import XCTest
@testable import GoatMobileiOSCore

/// C4 review P1 on the inline MCP app: a replaced web view's late callbacks must not reach the new document
/// (RN guards the current host, `McpAppWebView.tsx:533-540`).
@MainActor
final class ThreadMcpAppRuntimeTests: XCTestCase {
    private final class Presenter: ThreadMcpAppConfirmationPresenter {
        var completion: (@MainActor (Bool) -> Void)?
        func present(_ request: ThreadMcpAppConfirmation, completion: @escaping @MainActor (Bool) -> Void) -> Bool {
            self.completion = completion; return true
        }
        var onDismiss: (() -> Void)?
        func dismiss(id: UUID) { onDismiss?() }
    }

    private final class DismissingPresenter: ThreadMcpAppConfirmationPresenter {
        var canPresent = true
        var answers: [Bool] = []

        func present(_ request: ThreadMcpAppConfirmation, completion: @escaping @MainActor (Bool) -> Void) -> Bool {
            guard canPresent else { return false }
            let reply = ThreadMcpAppAlertReply(id: request.id) { [weak self] answer in
                self?.answers.append(answer)
                completion(answer)
            }
            if request.action == "Send" {
                reply.finish(false)
                reply.finish(true)
            } else if request.action == "Allow" {
                reply.finish(true)
                reply.finish(false)
            }
            // Save drops the alert without any action or delegate callback.
            return true
        }
        func dismiss(id: UUID) {}
    }

    func testLostAlertDismissalAndUnavailableHostReleaseEachPendingRequest() async throws {
        let presenter = DismissingPresenter()
        let runtime = try await runtime()
        runtime.confirmationPresenter = presenter
        for action in ["Save", "Open", "Send", "Allow"] {
            presenter.canPresent = action != "Open"
            let answer = await runtime.ask(ThreadMcpAppConfirmation(title: "Preview", detail: "", action: action))
            XCTAssertEqual(answer, action == "Allow", action)
        }
        XCTAssertEqual(presenter.answers, [false, false, true])
    }

    func testConfirmationUsesPresenterAndStopDeclines() async {
        let presenter = Presenter()
        let client = PreviewGoatCoreClient()
        let model = ThreadDetailViewModel(threadID: "thread", client: client)
        let reference = GoatMcpAppReference(attachmentID: "asset", server: "server", tool: "tool", resourceURI: "ui://example", sourceThreadID: "source", itemID: "item")
        let runtime = ThreadMcpAppRuntime(client: client, viewModel: model, environmentID: nil, reference: reference,
            slotID: "presenter-test", openURL: { _ in false }, confirmationPresenter: presenter)
        let asking = Task { await runtime.ask(ThreadMcpAppConfirmation(title: "Title", detail: "Message", action: "Allow")) }
        for _ in 0..<100 where presenter.completion == nil { await Task.yield() }
        XCTAssertNotNil(presenter.completion)
        let stale = presenter.completion
        let second = await runtime.ask(ThreadMcpAppConfirmation(title: "Second", detail: "", action: "Allow"))
        XCTAssertFalse(second)
        // UIKit may deliver a previously selected action while the document is being torn down.
        presenter.onDismiss = { stale?(true) }
        runtime.stop()
        let answer = await asking.value
        XCTAssertFalse(answer)

        presenter.completion = nil
        var result: Bool?
        let next = Task { result = await runtime.ask(ThreadMcpAppConfirmation(title: "Next", detail: "", action: "Allow")) }
        for _ in 0..<100 where presenter.completion == nil { await Task.yield() }
        stale?(true)
        await Task.yield()
        XCTAssertNil(result, "a dismissed document cannot answer the new request")
        presenter.completion?(true)
        await next.value
        XCTAssertEqual(result, true)
    }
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
