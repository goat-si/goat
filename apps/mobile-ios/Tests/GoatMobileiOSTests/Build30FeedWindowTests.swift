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
