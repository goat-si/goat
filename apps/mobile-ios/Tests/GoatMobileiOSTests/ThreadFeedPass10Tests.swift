import XCTest
@testable import GoatMobileiOSCore

/// Parity pass 10 rows for the feed (P10CD-05, P10T1-09) and the two fix-forward P2s from #6667's review.
@MainActor
final class ThreadFeedPass10Tests: XCTestCase {
    private func item(_ body: String) -> ThreadMessageItem {
        ThreadMessageItem(id: "m1", role: .assistant, authorLabel: "GOAT", body: body, timestampLabel: "", isStreaming: false)
    }

    private func mergedMessage(feedItem: ThreadMessageItem, latest: ThreadMessageItem) throws -> ThreadFeedMessage {
        let created = Date(timeIntervalSince1970: 1_800_000_000)
        let feed = ThreadFeedSource(entries: [.message(ThreadFeedMessage(
            item: feedItem, runID: "run-1", createdAt: created, updatedAt: created.addingTimeInterval(42), attachmentCount: 2
        ))])
        let source = ThreadFeedSourceResolver.resolve(feed: feed, messages: [latest], isStreamingActive: false).source
        guard case .message(let message) = try XCTUnwrap(source.entries.first) else { XCTFail("the entry is not a message"); throw CancellationError() }
        return message
    }

    /// P10CD-05: the footer formats the item's dates (RN renderMessageEntry.tsx:80); a typed feed message brings them even when
    /// the view model's copy of the item has none.
    func testTheFeedMessageDatesReachTheMergedItem() throws {
        let created = Date(timeIntervalSince1970: 1_800_000_000)
        let changed = try mergedMessage(feedItem: item("Draft"), latest: item("Draft, then the rest"))
        XCTAssertEqual(changed.item.body, "Draft, then the rest", "the latest text wins")
        XCTAssertEqual(changed.item.createdAt, created)
        XCTAssertEqual(changed.item.updatedAt, created.addingTimeInterval(42))
        XCTAssertEqual(changed.attachmentCount, 2, "the merge keeps the message's attachments")
        let unchanged = try mergedMessage(feedItem: item("Done"), latest: item("Done"))
        XCTAssertEqual(unchanged.item.createdAt, created)
        XCTAssertEqual(unchanged.item.updatedAt, created.addingTimeInterval(42))
    }

    /// The item's own dates, when it has them, are the host's and stay.
    func testAnItemsOwnDatesStay() throws {
        let own = Date(timeIntervalSince1970: 1_700_000_000)
        let dated = ThreadMessageItem(
            id: "m1", role: .assistant, authorLabel: "GOAT", body: "Done", timestampLabel: "", isStreaming: false,
            createdAt: own, updatedAt: own
        )
        let merged = try mergedMessage(feedItem: dated, latest: dated)
        XCTAssertEqual(merged.item.createdAt, own)
        XCTAssertEqual(merged.item.updatedAt, own)
    }

    /// P10T1-09: the demo side chat's first message carries real dates and no worded time.
    func testTheDemoSideChatPromptHasDates() async throws {
        let client = PreviewGoatCoreClient()
        let before = Date()
        let child = try await client.startSideChat(threadID: "thr-ios-scaffold", prompt: "Check the build")
        let detail = try await client.loadThreadDetail(threadID: child.id)
        let first = try XCTUnwrap(detail.messages.first { $0.body == "Check the build" })
        XCTAssertEqual(first.timestampLabel, "")
        let created = try XCTUnwrap(first.createdAt)
        XCTAssertGreaterThanOrEqual(created.timeIntervalSince(before), -1)
        XCTAssertNotNil(first.updatedAt)
    }

    /// #6667 review P2: find in thread marks its reveal, so the feed stops following even for a match near the end
    /// (RN ThreadFeed.tsx:430-433); a reveal is not a jump to the end.
    func testAFindRevealIsCountedApartFromJumps() {
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        viewModel.markFindReveal()
        XCTAssertEqual(viewModel.scrollState.findReveals, 1)
        XCTAssertEqual(viewModel.scrollState.latestJumps, 0)
        var follow = ThreadFeedEndFollow()
        _ = follow.begin(key: "t1:filled")
        follow.settled()
        XCTAssertFalse(follow.screenMoved(to: "r9", jumped: false, tailRowIDs: ["r8", "r9", "r10"]))
        follow.revealed()
        XCTAssertFalse(follow.shouldScrollToEnd(nearBottom: false, disclosing: false), "the match near the end stays in view")
    }
}
