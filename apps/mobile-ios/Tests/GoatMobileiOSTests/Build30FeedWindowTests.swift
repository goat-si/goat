import CoreGraphics
import XCTest
@testable import GoatMobileiOSCore

/// Which rows are laid out, and when the feed may go to its end by itself (Build 30, lane L4).
@MainActor
final class Build30FeedWindowTests: XCTestCase {
    private func rows(_ range: ClosedRange<Int>) -> [ThreadFeedRow] { range.map { .thinking(id: "r\($0)", label: "") } }

    /// A window over rows of one height, laid out at its end.
    private func window(_ rows: [ThreadFeedRow], height: CGFloat = 100) -> (window: ThreadFeedWindow, range: Range<Int>) {
        var window = ThreadFeedWindow()
        for row in rows { window.note(height: height, of: row.id) }
        let range = window.resolve(rows, following: true, viewport: 700)
        return (window, range)
    }

    func testAFeedOpensAtItsEnd() {
        let rows = rows(1...200), opened = window(rows)
        XCTAssertEqual(opened.range, 179..<200)
        XCTAssertEqual(opened.window.height(of: rows[..<opened.range.lowerBound]), 17_900, "the others keep their space")
        XCTAssertEqual(window(self.rows(1...3)).range, 0..<3)
    }

    func testRowsComeBeforeTheReaderGetsToThem() {
        let rows = rows(1...200)
        var (window, range) = window(rows)
        let start = CGFloat(range.lowerBound) * 100
        XCTAssertFalse(window.cover(top: 19_300, bottom: 20_000, edges: start...20_000, in: rows), "a screen is left above")
        XCTAssertTrue(window.cover(top: start + 500, bottom: start + 1_200, edges: start...20_000, in: rows))
        let next = window.resolve(rows, following: false, viewport: 700)
        XCTAssertLessThanOrEqual(CGFloat(next.lowerBound) * 100, start + 500 - 1_400)
        range = next
        XCTAssertEqual(range.upperBound, 200, "a few rows below stay")
    }

    func testAJumpFarAwayLeavesTheOldRowsBehind() {
        let rows = rows(1...400)
        var (window, range) = window(rows)
        XCTAssertTrue(window.cover(top: 5_000, bottom: 5_700, edges: CGFloat(range.lowerBound) * 100...40_000, in: rows))
        range = window.resolve(rows, following: false, viewport: 700)
        XCTAssertTrue(range.contains(50) && range.contains(56))
        XCTAssertLessThan(range.count, 90)
        XCTAssertFalse(window.reachesEnd)
    }

    func testNewRowsJoinAtTheEndAndOlderOnesWaitAbove() {
        var (window, range) = window(rows(101...200))
        let first = range.lowerBound
        range = window.resolve(rows(101...205), following: false, viewport: 700)
        XCTAssertEqual(range, first..<105, "new rows are laid out")
        range = window.resolve(rows(1...205), following: false, viewport: 700)
        XCTAssertEqual(range, first + 100..<205, "a page of older rows is not")
    }

    func testTheRowBeingReadStaysWhenManyArriveAboveIt() {
        let old = rows(1...40)
        var (window, _) = window(old)
        window.show(20, in: old, viewport: 700)
        _ = window.resolve(old, following: false, viewport: 700)
        let many = Array(old[..<16]) + (1...150).map { ThreadFeedRow.thinking(id: "new\($0)", label: "") } + Array(old[16...])
        let range = window.resolve(many, following: false, viewport: 700, reading: "r21")
        XCTAssertTrue(many[range].contains { $0.id == "r21" })
        XCTAssertTrue(many[range].contains { $0.id == "r28" }, "with the rest of the screen")
        XCTAssertLessThanOrEqual(range.count, ThreadFeedWindow.mostJoined)
    }

    /// The streamed reply is saved under another ID, and it was the only row laid out.
    func testARowThatGetsANewIDKeepsItsPlace() {
        var window = ThreadFeedWindow()
        let before = rows(1...10)
        for row in before { window.note(height: 100, of: row.id) }
        window.note(height: 90_000, of: "tail")
        _ = window.resolve(before + [.thinking(id: "tail", label: "")], following: true, viewport: 700)
        _ = window.cover(top: 80_000, bottom: 80_700, edges: 0...91_000, in: before + [.thinking(id: "tail", label: "")])
        XCTAssertEqual(window.ids.last, "tail")
        let range = window.resolve(before + [.thinking(id: "saved", label: ""), .thinking(id: "next", label: "")], following: true, viewport: 700)
        XCTAssertEqual(range.upperBound, 12)
        XCTAssertLessThanOrEqual(range.lowerBound, 10)
    }

    // MARK: The reader's place

    private func frames(_ rows: [(String, CGFloat)]) -> [ThreadFeedRowFrame] {
        var y: CGFloat = 0
        return rows.map { id, height in
            defer { y += height }
            return ThreadFeedRowFrame(rowID: id, minY: y, maxY: y + height)
        }
    }

    func testRowsThatChangeAboveMoveTheTopWithThem() {
        let before = frames([("a", 500), ("b", 300), ("c", 900)])
        XCTAssertEqual(ThreadFeedRowFrame.top(keeping: 600, viewport: 700, before: before, after: frames([("old", 4_000), ("a", 500), ("b", 300), ("c", 900)])), 4_600)
        XCTAssertEqual(ThreadFeedRowFrame.top(keeping: 600, viewport: 700, before: before, after: frames([("a", 200), ("b", 300), ("c", 900)])), 300)
        XCTAssertEqual(ThreadFeedRowFrame.top(keeping: 600, viewport: 700, before: before, after: frames([("a", 500), ("b", 300), ("c", 9_000)])), 600)
    }

    /// Everything on screen folds up. The answer far below used to stand for the place, and the feed went 2,120 pt up.
    func testAFoldThatTakesTheWholeScreenLeavesTheReaderAtIt() {
        let work = (1...20).map { ("w\($0)", CGFloat(108)) }
        let before = frames([("turn", 4_996), ("ask", 100)] + work + [("answer", 400)])
        let after = frames([("turn", 4_996), ("ask", 100), ("fold", 40), ("answer", 400)])
        let top = ThreadFeedRowFrame.top(keeping: 5_748, viewport: 700, before: before, after: after)
        XCTAssertEqual(top, 4_996, "the question, with the fold and the answer below it")
        let first = frames([("w0", 100)] + work + [("answer", 400)]), folded = frames([("fold", 40), ("answer", 400)])
        XCTAssertLessThanOrEqual(ThreadFeedRowFrame.top(keeping: 900, viewport: 700, before: first, after: folded), 0)
    }

    /// A long reply is read while it streams. When it is saved it has another ID, and nothing else on screen stays.
    func testASavedReplyKeepsItsReader() {
        let before = frames([("ask", 9_900), ("streaming-tail", 5_000)])
        for below in [[], [("thinking", CGFloat(28))]] {
            let place = ThreadFeedRowFrame.place(
                keeping: 12_500, viewport: 700, before: before, after: frames([("ask", 9_900), ("reply-1", 5_030)] + below), arrived: ["reply-1", "thinking"], lost: nil
            )
            XCTAssertEqual(place.top, 12_500)
            XCTAssertNil(place.lost)
        }
    }

    /// The next reply takes the streamed row before the first one is saved.
    func testAReaderReturnsToTheirReplyOnceItIsSaved() {
        let next = frames([("ask", 9_900), ("streaming-tail", 40)])
        let gone = ThreadFeedRowFrame.place(
            keeping: 12_500, viewport: 700, before: frames([("ask", 9_900), ("streaming-tail", 5_000)]), after: next, arrived: [], lost: nil
        )
        XCTAssertEqual(gone.lost, .init(into: 2_600, height: 5_000))
        let saved = ThreadFeedRowFrame.place(
            keeping: gone.top, viewport: 700, before: next, after: frames([("ask", 9_900), ("work", 48), ("reply-1", 5_000), ("streaming-tail", 60)]),
            arrived: ["work", "reply-1"], lost: gone.lost
        )
        XCTAssertEqual(saved.top, 9_948 + 2_600)
        XCTAssertNil(saved.lost)
    }

    /// The turn folds under a reader of its tool rows, and a queued message starts the next one. The new short row was taken for
    /// the tool row they had read, and they went past the whole answer.
    func testTheNextTurnDoesNotTakeAReaderOfToolRowsAlong() {
        let work = (1...30).map { ("w\($0)", CGFloat(28)) }
        let folded = frames([("ask", 9_900), ("run-fold:1", 40), ("answer", 4_000)])
        let gone = ThreadFeedRowFrame.place(
            keeping: 9_990, viewport: 700, before: frames([("ask", 9_900)] + work), after: folded, arrived: ["answer"], lost: nil
        )
        XCTAssertNil(gone.lost, "a tool row does not come back under another ID")
        let next = ThreadFeedRowFrame.place(
            keeping: gone.top, viewport: 700, before: folded, after: frames([("ask", 9_900), ("run-fold:1", 40), ("answer", 4_000), ("run-fold:2", 32)]),
            arrived: ["run-fold:2"], lost: gone.lost
        )
        XCTAssertEqual(next.top, gone.top)
    }

    func testAFoldedTurnIsNotTakenForTheRowThatWasRead() {
        let place = ThreadFeedRowFrame.place(
            keeping: 2_500, viewport: 700, before: frames([("ask", 1_000), ("work", 3_000)]), after: frames([("ask", 1_000), ("fold", 48), ("answer", 900)]),
            arrived: ["fold", "answer"], lost: nil
        )
        XCTAssertEqual(place.top, 650, "the end of the question, the fold and the answer")
    }

    func testARowThatFoldsUpAboveTheReaderTakesThemToItsEnd() {
        let top = ThreadFeedRowFrame.top(
            keeping: 2_500, viewport: 700, before: frames([("a", 1_000), ("group", 3_000), ("b", 200)]), after: frames([("a", 1_000), ("group", 48), ("b", 200)])
        )
        XCTAssertEqual(top, 1_000)
    }

    // MARK: Who may go to the end

    /// The third recording. A gap under the last row pulled everybody down each time the finger was lifted.
    func testAGapUnderTheLastRowNeverMovesAReaderWhoLeft() {
        XCTAssertFalse(ChatFeedTailPlacement.aboveEmptySpace.isStranded(following: false, pastEnd: false))
        XCTAssertTrue(ChatFeedTailPlacement.aboveEmptySpace.isStranded(following: true, pastEnd: false))
        XCTAssertTrue(ChatFeedTailPlacement.aboveEmptySpace.isStranded(following: false, pastEnd: true), "past the content nothing can be read")
    }

    private func state(near: Bool, at: Bool) -> ThreadFeedCoarseScrollState {
        ThreadFeedCoarseScrollState(
            nearBottom: near, nearTop: false, contentFits: false, topFadeBucket: 2, roundedContentHeight: 9_000, roundedViewportHeight: 700, atBottom: at
        )
    }

    /// The second recording. The content measured shorter for a moment, and that counted as a return to the end.
    func testOnlyTheReaderReturnsToTheEnd() {
        let tracker = ThreadFeedScrollTracker()
        _ = tracker.endFollow.begin(key: "t:filled")
        tracker.userScrolling = true
        tracker.handleGeometryChange(state(near: false, at: false))
        tracker.userScrolling = false
        tracker.handleGeometryChange(state(near: true, at: true))
        XCTAssertFalse(tracker.endFollow.isFollowing, "no finger was on it")
        tracker.userScrolling = true
        tracker.handleGeometryChange(state(near: true, at: false))
        XCTAssertFalse(tracker.endFollow.isFollowing, "almost there")
        tracker.handleGeometryChange(state(near: true, at: true))
        XCTAssertTrue(tracker.endFollow.isFollowing)
        tracker.handleGeometryChange(state(near: true, at: false))
        XCTAssertFalse(tracker.endFollow.isFollowing, "the first points up leave it again")
        tracker.endFollow.jumpedToEnd()
        XCTAssertTrue(tracker.endFollow.isFollowing, "Latest")
    }
}
