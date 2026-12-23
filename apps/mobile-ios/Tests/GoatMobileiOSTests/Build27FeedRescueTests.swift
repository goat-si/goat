import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 27: when a feed counts as blank, how long the way back goes on, and which rows keep their place (audit 2.4).
@MainActor
final class Build27FeedRescueTests: XCTestCase {
    private func row(_ id: String) -> ThreadFeedRow { .thinking(id: id, label: id) }

    private func state(viewport: Int = 700, nearTop: Bool = false, pastEnd: Bool = false) -> ThreadFeedCoarseScrollState {
        ThreadFeedCoarseScrollState(
            nearBottom: false, nearTop: nearTop, contentFits: false, topFadeBucket: 2, roundedContentHeight: 9_000,
            roundedViewportHeight: viewport, pastEnd: pastEnd
        )
    }

    // MARK: Blank

    func testABlankViewportCountsWhateverTheEndMarkerAndTheReaderSay() {
        XCTAssertTrue(ChatFeedBlankRescue.isBlank(hasRows: true, viewport: 700, showsRow: false))
        XCTAssertFalse(ChatFeedBlankRescue.isBlank(hasRows: true, viewport: 700, showsRow: true))
        XCTAssertFalse(ChatFeedBlankRescue.isBlank(hasRows: false, viewport: 700, showsRow: false), "an empty thread")
        XCTAssertFalse(ChatFeedBlankRescue.isBlank(hasRows: true, viewport: 20, showsRow: false), "the keyboard and the cards leave no room")
    }

    // MARK: The way back

    /// Runs the rescue over a feed that stays blank for `seconds`, and returns the moves with their time.
    private func moves(whileBlankFor seconds: Double, rowsPerScreen: Int = 6) -> [(at: Double, move: ChatFeedBlankRescue.Move)] {
        var rescue = ChatFeedBlankRescue(), clock = 0.0
        var moves: [(Double, ChatFeedBlankRescue.Move)] = []
        while clock < seconds + 5 {
            clock += Double(rescue.pauseMs) / 1_000
            let move = rescue.next(isBlank: clock < seconds, rowsPerScreen: rowsPerScreen)
            if move == .finished { return moves }
            if move != .wait { moves.append((clock, move)) }
        }
        XCTFail("the rescue does not end once rows are back")
        return moves
    }

    func testTheRescueSlowsDownButNeverStopsWhileNothingIsOnScreen() {
        let all = moves(whileBlankFor: 30)
        XCTAssertGreaterThan(all.filter { $0.at > 25 }.count, 5, "still trying after 25 seconds")
        let away = all.filter { if case .away = $0.move { true } else { false } }.map(\.at)
        XCTAssertLessThan(away[3], 0.6, "quick at first")
        for (one, next) in zip(away.dropFirst(5), away.dropFirst(6)) { XCTAssertGreaterThanOrEqual(next - one, 0.5, "one try every half second") }
    }

    func testAStrayBlankSampleMovesNothing() {
        XCTAssertTrue(moves(whileBlankFor: 0.05).isEmpty, "rows can arrive a frame after the scroll")
    }

    func testTheFirstMoveIsOnePointAndTheNextOnesStayWithinAScreen() {
        let all = moves(whileBlankFor: 10, rowsPerScreen: 6).map(\.move)
        XCTAssertEqual(all.first, .nudge)
        XCTAssertEqual(all[1], .away(rows: 6))
        XCTAssertEqual(all[2], .back, "every move away has its way back")
        let far = all.compactMap { if case .away(let rows) = $0 { rows } else { nil } }
        XCTAssertEqual(far.prefix(4).max(), 6, "no old message flashes by")
        XCTAssertGreaterThan(far.last ?? 0, 500, "in the end from far away")
    }

    // MARK: The reader's place

    func testTheReaderReturnsToTheRowTheyWereAt() {
        let tracker = ThreadFeedScrollTracker(), rows = ["a", "b", "c", "d"].map(row)
        XCTAssertNil(tracker.placeToReturn(among: ["a"]), "nothing was read yet")
        let place = ThreadFeedReadingPlace(rowID: "c", top: -30, height: 100, viewport: 700)
        tracker.remember(place, in: rows, shown: 4)
        XCTAssertEqual(tracker.placeToReturn(among: ["x", "a", "b", "c"]), place)
        XCTAssertEqual(tracker.placeToReturn(among: ["a", "b", "d"])?.rowID, "b", "a fold took the row: the nearest one before it")
        XCTAssertEqual(tracker.placeToReturn(among: ["d"])?.rowID, "d")
        XCTAssertNil(tracker.placeToReturn(among: ["z"]))
    }

    func testTheWayAwayNeverEndsAtTheEndOfTheFeed() {
        func away(_ goal: Int, _ rows: Int) -> Int { ChatFeedBlankRescue.awayRow(from: goal, rowsAway: rows, rowsPerScreen: 6, count: 400) }
        XCTAssertEqual(away(100, 6), 94)
        XCTAssertEqual(away(100, 2_048), 0, "as far as the feed goes")
        XCTAssertEqual(away(2, 2_048), 8, "near the top it is a screen further down")
    }

    func testTheRescuesOwnScrollsAreNotTheReaders() {
        let tracker = ThreadFeedScrollTracker()
        tracker.endFollow.disclosed()
        tracker.blankRescue = Task {}
        let atEnd = ThreadFeedCoarseScrollState(
            nearBottom: true, nearTop: false, contentFits: false, topFadeBucket: 2, roundedContentHeight: 9_000, roundedViewportHeight: 700
        )
        tracker.handleGeometryChange(atEnd)
        XCTAssertFalse(tracker.endFollow.isFollowing, "passing the end is no wish to follow it")
        XCTAssertFalse(tracker.mayMoveReadingPlace)
        tracker.userScrolling = true
        XCTAssertTrue(tracker.mayMoveReadingPlace, "a finger is")
        tracker.userScrolling = false
        tracker.rescueEnded()
        XCTAssertNil(tracker.blankRescue)
        XCTAssertTrue(tracker.endFollow.isFollowing, "it ended at the end, and no later change has to say so")
    }

    // MARK: What holds the rescue back

    func testLoadingAnOlderPageDoesNotStopTheRescue() {
        let tracker = ThreadFeedScrollTracker()
        tracker.handleGeometryChange(state(nearTop: true, pastEnd: true))
        XCTAssertTrue(tracker.beginOlderHistoryLoad())
        XCTAssertFalse(tracker.foldSettling, "waiting for the network is no fold")
        XCTAssertTrue(tracker.isStranded(disclosing: tracker.foldSettling))
    }

    func testLeavingTheScreenEndsAScrollAndAFold() {
        let tracker = ThreadFeedScrollTracker()
        tracker.handleGeometryChange(state(pastEnd: true))
        tracker.userScrolling = true
        tracker.foldSettling = true
        tracker.leftScreen()
        tracker.isOnScreen = true
        XCTAssertFalse(tracker.userScrolling, "a push during a fling ends without an idle phase")
        XCTAssertFalse(tracker.foldSettling, "its timer was cancelled")
        XCTAssertTrue(tracker.isStranded(disclosing: tracker.foldSettling))
    }

    private func call(_ id: String, _ lifecycle: ThreadFeedLifecycle = .completed, kind: ThreadFeedItemKind = .commandExecution) -> ThreadFeedActivity {
        ThreadFeedActivity(
            id: id, createdAt: Date(timeIntervalSince1970: 1_001), runID: "r", kind: kind, lifecycle: lifecycle, action: .command,
            label: "Ran \(id)", callText: id
        )
    }

    /// Rows that join or leave the lazy stack in an animation can leave the viewport blank. Only the chevron may turn.
    func testFoldTogglesDoNotAnimateTheRows() throws {
        let sources = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Threads/Detail")
        func code(_ file: String) throws -> String { try String(contentsOf: sources.appendingPathComponent(file), encoding: .utf8) }
        for file in ["ThreadWorkLogHeaderViews.swift", "ThreadWorkActivityRowView.swift", "ThreadRunningToolRowView.swift"] {
            XCTAssertFalse(try code(file).contains("withAnimation"), file)
        }
        XCTAssertTrue(try code("ThreadWorkLogGlyphs.swift").contains(".animation(ThreadWorkLogMetrics.disclosureAnimation, value: isExpanded)"), "the chevron still turns")
    }

    // MARK: Nothing to show

    func testHidingEveryEntryShowsAPlaceholder() async throws {
        let client = PreviewGoatCoreClient(snapshot: TestGoatCoreClient.sampleSnapshot, page2Threads: [], messagesByThreadID: [:])
        let model = ThreadDetailViewModel(threadID: "thr-keychain", client: client)
        await model.load()
        guard case .loaded(let empty) = model.loadState else { return XCTFail("thread did not load") }
        let work = ThreadDetailSnapshot(
            summary: empty.summary, messages: [], activeModelLabel: empty.activeModelLabel, composerConfig: empty.composerConfig,
            availableModels: empty.availableModels, autocompleteItems: empty.autocompleteItems, outboxEntries: empty.outboxEntries,
            isStreamingActive: false, isMachineOffline: empty.isMachineOffline, feed: ThreadFeedSource(entries: [.activity(call("1"))])
        )
        let resolved = ThreadFeedSourceResolver.resolve(feed: work.feed, messages: [], isStreamingActive: false)
        func rows(_ visibility: SettingsToolCallVisibility) -> [ThreadFeedRow] {
            ThreadToolVisibilityPreference.rows(for: resolved, disclosure: ThreadFeedDisclosure(), visibility: visibility)
        }
        XCTAssertTrue(rows(.zen).isEmpty, "Zen leaves nothing of this thread")
        XCTAssertEqual(ThreadFeedPlaceholderView.hiddenContent(for: work, rows: rows(.zen))?.title, ThreadDetailCopy.workHidden())
        XCTAssertNil(ThreadFeedPlaceholderView.hiddenContent(for: work, rows: rows(.showAll)))
        XCTAssertNil(ThreadFeedPlaceholderView.hiddenContent(for: empty, rows: []), "an empty thread has its own words")
    }
}
