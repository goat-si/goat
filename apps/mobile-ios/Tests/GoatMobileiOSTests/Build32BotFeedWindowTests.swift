import CoreGraphics
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: which rows of a bot chat are laid out, how many come in one frame, and when they go.
final class Build32BotFeedWindowTests: XCTestCase {
    private typealias Window = GoatBotFeedWindow

    private func rows(_ range: ClosedRange<Int>) -> [GoatBotChatListItem] { range.map { row("r\($0)") } }

    private func row(_ id: String, _ text: String = "Hi", kind: GoatBotChatRowKind = .bot) -> GoatBotChatListItem {
        .row(GoatBotChatRow(id: id, kind: kind, text: text, createdAt: Date(timeIntervalSince1970: 0)), .single)
    }

    private func window(_ rows: [GoatBotChatListItem], height: CGFloat = 100) -> Window {
        var window = Window()
        for row in rows { window.note(height: height, of: row.id) }
        _ = window.resolve(rows, following: true, viewport: 700)
        return window
    }

    /// One look at a chat whose rows are 100 pt high, from a screen of 700 pt.
    private func cover(_ window: inout Window, _ rows: [GoatBotChatListItem], top: CGFloat, isMoving: Bool = false, mayStep: Bool = true) -> (changed: Bool, more: Bool) {
        let edges = CGFloat(window.range.lowerBound) * 100...CGFloat(window.range.upperBound) * 100
        return window.cover(top: top, bottom: top + 700, edges: edges, in: rows, isMoving: isMoving, mayStep: mayStep)
    }

    func testAChatOpensWithFewRowsAndTheOthersFollow() {
        let rows = rows(1...200)
        var window = window(rows)
        XCTAssertEqual(window.range, 189..<200)
        XCTAssertEqual(window.height(of: rows[..<189]), 18_900, "the others keep their space")
        var steps = 0, count = window.range.count
        while cover(&window, rows, top: 19_300).more {
            XCTAssertLessThanOrEqual(window.range.count - count, Window.stepRows)
            count = window.range.count
            steps += 1
            XCTAssertLessThan(steps, 30, "it comes to an end")
        }
        XCTAssertEqual(window.range, 179..<200)
        XCTAssertFalse(cover(&window, rows, top: 19_300).changed)
    }

    func testRowsNextToTheScreenNeverWait() {
        let rows = rows(1...200)
        var window = window(rows)
        XCTAssertFalse(cover(&window, rows, top: 19_250, mayStep: false).changed, "this frame had its rows")
        XCTAssertTrue(cover(&window, rows, top: 18_950, isMoving: true, mayStep: false).changed, "a gap would show soon")
        XCTAssertLessThanOrEqual(CGFloat(window.range.lowerBound) * 100, 18_950 - 700 * Window.urgent + 100)
    }

    /// A tap on the status bar, or a scroll by code. What is between is not laid out.
    func testAJumpFarAwayLaysOutOnlyWhatIsThere() {
        let rows = rows(1...400)
        for (from, top) in [(CGFloat(39_300), CGFloat(5_000)), (0, 30_000)] {
            var window = window(rows)
            if from == 0 { window.show(3, in: rows, viewport: 700) }
            XCTAssertTrue(cover(&window, rows, top: top, isMoving: true).changed)
            XCTAssertTrue(window.range.contains(Int(top / 100)) && window.range.contains(Int(top / 100) + 6), "\(window.range)")
            XCTAssertLessThan(window.range.count, 30)
        }
    }

    func testFarRowsGoOnlyWhenTheChatRests() {
        let rows = rows(1...200)
        var window = window(rows), top: CGFloat = 19_300
        while top > 12_000 {
            top -= 60
            let before = window.range
            _ = cover(&window, rows, top: top, isMoving: true)
            XCTAssertEqual(window.range.upperBound, before.upperBound, "none goes under the finger")
        }
        XCTAssertGreaterThan(window.range.count, 70)
        var steps = 0
        while cover(&window, rows, top: top).more { steps += 1; XCTAssertLessThan(steps, 40) }
        XCTAssertLessThanOrEqual(window.range.count, 7 + 14 + 26)
        XCTAssertFalse(window.reachesEnd)
        XCTAssertGreaterThan(steps, 1, "not all in one frame")
    }

    /// One fling after the other, without a rest.
    func testThereIsAnEndToTheRowsOfALongFling() {
        let rows = rows(1...1_000)
        var window = window(rows), top: CGFloat = 99_300
        while top > 10_000 { top -= 200; _ = cover(&window, rows, top: top, isMoving: true) }
        XCTAssertLessThanOrEqual(window.range.count, Window.most + Window.stepRows)
        XCTAssertTrue(window.range.contains(Int(top / 100)))
    }

    func testOlderAndNewerMessagesWaitForTheReader() {
        let old = rows(101...200)
        var window = window(old)
        let first = window.range.lowerBound
        XCTAssertEqual(window.resolve(rows(1...200), following: false, viewport: 700), first + 100..<200, "a page of older rows is not laid out")
        XCTAssertEqual(window.resolve(rows(1...201), following: true, viewport: 700), first + 100..<201, "the newest one is, at the end")
        XCTAssertEqual(window.resolve(rows(1...260), following: false, viewport: 700).upperBound, 201 + Window.stepRows, "further up a few are enough")
    }

    /// The chat goes back to its end while the rows above are laid out.
    func testAChatThatFollowsAgainHasItsLastRows() {
        let rows = rows(1...200)
        var window = window(rows)
        window.show(20, in: rows, viewport: 700)
        XCTAssertFalse(window.reachesEnd)
        XCTAssertEqual(window.resolve(rows, following: true, viewport: 700), 189..<200)
    }

    func testTheRowBeingReadStaysWhenManyArriveAroundIt() {
        let old = rows(1...40)
        var window = window(old)
        window.show(20, in: old, viewport: 700)
        let many = Array(old[..<16]) + (1...150).map { row("new\($0)") } + Array(old[16...])
        let range = window.resolve(many, following: false, viewport: 700, reading: "r21")
        XCTAssertTrue(many[range].contains { $0.id == "r21" } && many[range].contains { $0.id == "r28" })
        XCTAssertLessThanOrEqual(range.count, Window.mostJoined)
    }

    func testARowThatGetsANewIDKeepsItsPlace() {
        let old = rows(1...10)
        var window = window(old + [row("live")])
        window.note(height: 90_000, of: "live")
        window.show(10, in: old + [row("live")], viewport: 700)
        let range = window.resolve(old + [row("saved"), row("next")], following: true, viewport: 700)
        XCTAssertEqual(range.upperBound, 12)
        XCTAssertLessThanOrEqual(range.lowerBound, 10)
    }

    func testAnotherWidthForgetsTheHeights() {
        let rows = rows(1...3)
        var window = window(rows, height: 900)
        window.note(width: 390)
        XCTAssertEqual(window.height(of: rows[...]), 2_700)
        window.note(width: 800)
        XCTAssertLessThan(window.height(of: rows[...]), 900)
    }

    /// Only the scroll bar depends on it, but it should not be off by screens.
    func testTheGuessKnowsThatALongReplyIsFolded() {
        let long = String(repeating: "More words about it. ", count: 400)
        XCTAssertLessThan(row("a", long).likelyHeight, 400)
        XCTAssertGreaterThan(row("b", long, kind: .user).likelyHeight, 3_000)
        XCTAssertGreaterThan(row("c", String(repeating: "가", count: 200), kind: .user).likelyHeight, row("d", String(repeating: "a", count: 200), kind: .user).likelyHeight)
    }
}
