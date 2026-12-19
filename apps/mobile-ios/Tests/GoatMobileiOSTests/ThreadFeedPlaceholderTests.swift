import XCTest
@testable import GoatMobileiOSCore

/// P4-LEAD-01: an empty thread shows RN's feed placeholder (`ThreadFeed.tsx:965-984`), never an invented card.
@MainActor
final class ThreadFeedPlaceholderTests: XCTestCase {
    private static var repoRoot: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
    }

    func testTheWordsAreRNs() throws {
        let feed = try String(
            contentsOf: Self.repoRoot.appendingPathComponent("apps/mobile/src/features/threads/ThreadFeed.tsx"), encoding: .utf8
        )
        for text in [ThreadFeedPlaceholderView.empty.title, ThreadFeedPlaceholderView.empty.detail,
                     ThreadFeedPlaceholderView.syncing.title, ThreadFeedPlaceholderView.syncing.detail] {
            XCTAssertTrue(feed.contains("\"\(text)\""), "\(text) is not in RN's ThreadFeed.tsx")
        }
    }

    func testOnlyAReadyEmptyThreadWithNoWorkShowsIt() async throws {
        let client = PreviewGoatCoreClient(snapshot: TestGoatCoreClient.sampleSnapshot, page2Threads: [], messagesByThreadID: [:])
        let model = ThreadDetailViewModel(threadID: "thr-keychain", client: client)
        await model.load()
        guard case .loaded(let empty) = model.loadState else { return XCTFail("thread did not load") }
        XCTAssertTrue(empty.messages.isEmpty)
        XCTAssertEqual(ThreadFeedPlaceholderView.loadedContent(for: empty)?.title, "No conversation yet")

        let working = ThreadDetailSnapshot(
            summary: empty.summary, messages: [], activeModelLabel: empty.activeModelLabel, composerConfig: empty.composerConfig,
            availableModels: empty.availableModels, autocompleteItems: empty.autocompleteItems, outboxEntries: empty.outboxEntries,
            isStreamingActive: true, isMachineOffline: empty.isMachineOffline, feed: empty.feed
        )
        XCTAssertNil(ThreadFeedPlaceholderView.loadedContent(for: working), "work already running shows the feed's live row")

        let withMessages = PreviewGoatCoreClient()
        let full = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: withMessages)
        await full.load()
        guard case .loaded(let filled) = full.loadState else { return XCTFail("thread did not load") }
        XCTAssertNil(ThreadFeedPlaceholderView.loadedContent(for: filled))
    }

    /// P5A1-01: RN tests the presented feed (ThreadFeed.tsx:965), so work with no messages keeps the feed.
    func testWorkWithoutMessagesKeepsTheFeed() async throws {
        let client = PreviewGoatCoreClient(snapshot: TestGoatCoreClient.sampleSnapshot, page2Threads: [], messagesByThreadID: [:])
        let model = ThreadDetailViewModel(threadID: "thr-keychain", client: client)
        await model.load()
        guard case .loaded(let empty) = model.loadState else { return XCTFail("thread did not load") }
        let work = ThreadFeedSource(entries: [.activity(ThreadFeedActivity(
            id: "t1", createdAt: Date(), runID: "r1", kind: .commandExecution, lifecycle: .completed,
            action: .command, label: "Ran swift test"
        ))])
        let withWork = ThreadDetailSnapshot(
            summary: empty.summary, messages: [], activeModelLabel: empty.activeModelLabel, composerConfig: empty.composerConfig,
            availableModels: empty.availableModels, autocompleteItems: empty.autocompleteItems, outboxEntries: empty.outboxEntries,
            isStreamingActive: false, isMachineOffline: empty.isMachineOffline, feed: work
        )
        XCTAssertNil(ThreadFeedPlaceholderView.loadedContent(for: withWork), "a feed with work stays visible")
        let emptyFeed = ThreadDetailSnapshot(
            summary: empty.summary, messages: [], activeModelLabel: empty.activeModelLabel, composerConfig: empty.composerConfig,
            availableModels: empty.availableModels, autocompleteItems: empty.autocompleteItems, outboxEntries: empty.outboxEntries,
            isStreamingActive: false, isMachineOffline: empty.isMachineOffline, feed: ThreadFeedSource(entries: [])
        )
        XCTAssertEqual(ThreadFeedPlaceholderView.loadedContent(for: emptyFeed)?.title, "No conversation yet")
    }
}
