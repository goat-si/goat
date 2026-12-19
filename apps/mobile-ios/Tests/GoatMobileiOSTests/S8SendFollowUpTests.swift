import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Review P2s: the send follow-up runs only after a send went out, and a cancelled first load returns to idle.
@MainActor
final class S8SendFollowUpTests: XCTestCase {
    func testASendThatCouldNotGoOutDoesNotScrollOrCloseTheKeyboard() async {
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: TestGoatCoreClient())
        viewModel.draftText = "Not loaded yet"
        let sent = await viewModel.sendDraft()
        XCTAssertFalse(sent)
    }

    func testASendThatWentOutFollowsUp() async {
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: TestGoatCoreClient())
        await viewModel.load()
        viewModel.draftText = "Hello"
        let sent = await viewModel.sendDraft()
        XCTAssertTrue(sent)
    }

    /// Review round 2 P2: typing while the send is on its way must not cancel the follow-up of a send that went out.
    func testTypingWhileTheSendIsInFlightStillFollowsUp() async {
        let client = TestGoatCoreClient()
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
        await viewModel.load()
        viewModel.draftText = "First"
        client.pauseNextSend = true
        let send = Task { await viewModel.sendDraft() }
        await client.waitUntilSendPaused()
        viewModel.draftText = "Typed meanwhile"
        client.resumePausedSend()
        let sent = await send.value
        XCTAssertNil(viewModel.sendErrorMessage)
        XCTAssertEqual(viewModel.draftText, "Typed meanwhile")
        XCTAssertTrue(sent, "the send went out, so the feed follows the end")
    }

    /// A message queued because the host is offline went out to the outbox; RN follows up after the enqueue.
    func testAnOfflineQueuedSendFollowsUp() async {
        let client = TestGoatCoreClient()
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
        await viewModel.load()
        client.simulateOfflineForThreadIDs = ["thr-ios-scaffold"]
        viewModel.draftText = "Later"
        let sent = await viewModel.sendDraft()
        XCTAssertTrue(sent)
        XCTAssertEqual(viewModel.outboxEntries.count, 1)
    }

    func testACancelledFirstLoadReturnsToIdle() async {
        let client = TestGoatCoreClient()
        client.detailLoadError = CancellationError()
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
        await viewModel.load()
        guard case .idle = viewModel.loadState else { return XCTFail("stuck in \(viewModel.loadState)") }
    }
}
