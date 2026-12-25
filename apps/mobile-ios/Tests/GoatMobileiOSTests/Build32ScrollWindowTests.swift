import CoreGraphics
import XCTest
@testable import GoatMobileiOSCore

/// The window of laid out rows changes by a few rows in each display frame (Build 32, lane L8).
@MainActor
final class Build32ScrollWindowTests: XCTestCase {
    private typealias Window = ThreadFeedWindow

    private func rows(_ range: ClosedRange<Int>) -> [ThreadFeedRow] { range.map { .thinking(id: "r\($0)", label: "") } }

    /// A feed of rows of one height, and what its reader does.
    private struct Feed {
        var window = Window()
        let rows: [ThreadFeedRow]
        let height: CGFloat
        var range: Range<Int>
        var added = 0, removed = 0

        init(_ rows: [ThreadFeedRow], height: CGFloat = 100) {
            self.rows = rows
            self.height = height
            for row in rows { window.note(height: height, of: row.id) }
            range = window.resolve(rows, following: true, viewport: 700)
        }

        /// One frame with the top of the screen at `top`. Returns whether the window changed.
        mutating func frame(top: CGFloat, speed: CGFloat = 0, isMoving: Bool = true) -> Bool {
            let old = range
            let look = Window.Look(
                top: top, bottom: top + 700, edges: CGFloat(range.lowerBound) * height...CGFloat(range.upperBound) * height, speed: speed, isMoving: isMoving
            )
            guard window.advance(look, in: rows) else { return false }
            range = window.resolve(rows, following: false, viewport: 700)
            added = Set(range).subtracting(old).count
            removed = Set(old).subtracting(range).count
            return true
        }

        func covers(_ top: CGFloat) -> Bool { CGFloat(range.lowerBound) * height <= top && CGFloat(range.upperBound) * height >= top + 700 }
    }

    func testRowsComeAFewInEachFrame() {
        var feed = Feed(rows(1...400))
        var top: CGFloat = 39_300, most = 0
        while top > 2_000 {
            top -= 60
            if feed.frame(top: top, speed: -60) { most = max(most, feed.added) }
            XCTAssertTrue(feed.covers(top), "\(top)")
        }
        XCTAssertGreaterThan(most, 0)
        XCTAssertLessThanOrEqual(most, Window.rowsPerFastFrame)
    }

    /// It begins with one screen left and goes on until there are two, also when the reader stops.
    func testRowsGoOnComingUntilTwoScreensAreThere() {
        var feed = Feed(rows(1...400))
        let top = CGFloat(feed.range.lowerBound) * 100 + 600
        var frames = 0
        while feed.frame(top: top, isMoving: false) { frames += 1 }
        XCTAssertGreaterThan(frames, 1)
        XCTAssertLessThan(frames, 24)
        XCTAssertLessThanOrEqual(CGFloat(feed.range.lowerBound) * 100, top - 1_400)
        XCTAssertTrue(feed.window.work.isDone)
        XCTAssertFalse(feed.frame(top: top, isMoving: false), "and then nothing changes any more")
    }

    /// A fling that is faster than a few rows in each frame never gets to the end of the rows.
    func testAFastFlingIsNeverShortOfRows() {
        for speed: CGFloat in [200, 400, 650] {
            var feed = Feed(rows(1...900), height: 40)
            var top: CGFloat = 900 * 40 - 700
            while top > speed {
                top -= speed
                _ = feed.frame(top: top, speed: -speed)
                XCTAssertTrue(feed.covers(top), "\(speed) at \(top)")
            }
        }
    }

    /// The feed stands with just a screen of rows left, and then goes at any speed. The rows are there in the same frame, before it
    /// is drawn. It does not matter how many frames came before.
    func testASuddenFlingFindsItsRowsInTheSameFrame() {
        for height: CGFloat in [28, 100, 1_300] {
            for left in stride(from: CGFloat(0), through: 1_400, by: 100) {
                for speed in stride(from: CGFloat(40), through: 4_000, by: 120) {
                    var feed = Feed(rows(1...600), height: height)
                    let top = CGFloat(feed.range.lowerBound) * height + left - speed
                    guard top > 0, top <= 600 * height - 700 else { continue }
                    _ = feed.frame(top: top, speed: -speed)
                    XCTAssertTrue(feed.covers(top), "\(height) high, \(left) left, \(speed) a frame")
                }
            }
        }
    }

    func testAJumpTakesTheRowsAroundItsGoal() {
        var feed = Feed(rows(1...400))
        XCTAssertTrue(feed.frame(top: 5_000, speed: -34_000))
        XCTAssertTrue(feed.covers(5_000))
        XCTAssertLessThan(feed.range.count, 90)
        XCTAssertTrue(feed.window.work.isDone)
    }

    /// Before, 48 rows went in one frame, in the middle of a fling. Now none goes until so many are too many, and then a few at a time.
    func testRowsGoOnlyAFewAtATimeWhileTheReaderMoves() {
        var feed = Feed(rows(1...400))
        var top: CGFloat = 39_300, before = 0, removed = 0
        while top > 39_300 - 24_000 {
            top -= 100
            // Rows that are further below the screen than those that stay.
            let spare = feed.range.upperBound - Int((top + 700 * (1 + Window.keepMoving)) / 100)
            guard feed.frame(top: top, speed: -100) else { continue }
            if spare <= Window.mostSpare { before += feed.removed }
            removed += feed.removed
            XCTAssertLessThanOrEqual(feed.removed, Window.trimmedPerFrame)
            if feed.removed > 0, spare <= 3 * Window.mostSpare { XCTAssertEqual(feed.added, 0, "one thing in each frame") }
        }
        XCTAssertEqual(before, 0)
        XCTAssertGreaterThan(removed, 0)
    }

    /// The reader rests far from many rows. They go in small steps, and nothing on screen is touched.
    func testTheRestGoesInSmallStepsOnceTheReaderRests() {
        var feed = Feed(rows(1...400), height: 40)
        var top: CGFloat = 400 * 40 - 700
        while top > 6_000 { top -= 60; _ = feed.frame(top: top, speed: -60) }
        // The reader turns round, so that the rows on the other side are of no use any more.
        while top < 11_000 { top += 60; _ = feed.frame(top: top, speed: 60) }
        while feed.frame(top: top, isMoving: false) {
            XCTAssertLessThanOrEqual(feed.removed + feed.added, Window.trimmedPerFrame)
            XCTAssertTrue(feed.covers(top))
        }
        XCTAssertTrue(feed.window.work.isDone)
        XCTAssertLessThan(feed.range.count, 200)
    }

    /// A reader who never stops does not lay out the whole thread.
    func testAnEndlessFlingKeepsALimit() {
        for height: CGFloat in [28, 100, 900] {
            for speed: CGFloat in [120, 240, 400, 600] {
                var feed = Feed(rows(1...2_000), height: height)
                var top = 2_000 * height - 700, most = 0
                while top > 2_000 {
                    top -= speed
                    guard feed.frame(top: top, speed: -speed) else { continue }
                    most = max(most, feed.range.count)
                    XCTAssertLessThanOrEqual(feed.removed, max(Window.trimmedPerFrame, feed.added))
                    XCTAssertTrue(feed.covers(top))
                }
                XCTAssertLessThan(most, 220, "\(height) high, \(speed) a frame")
                print("B32 endless fling, rows of \(height), \(speed) a frame: at most \(most) laid out")
            }
        }
    }

    /// Up and down in the same place asks for nothing new.
    func testComingBackDoesNotFightWithGoing() {
        var feed = Feed(rows(1...400))
        for top in stride(from: CGFloat(39_300), to: 20_000, by: -100) { _ = feed.frame(top: top, speed: -100) }
        while feed.frame(top: 20_000, isMoving: false) {}
        let settled = feed.range
        var changes = 0
        for _ in 0..<20 {
            for top in [CGFloat(20_100), 20_200, 20_100, 20_000] where feed.frame(top: top, isMoving: false) { changes += 1 }
        }
        XCTAssertEqual(changes, 0)
        XCTAssertEqual(feed.range, settled)
    }

    func testTheCalmPartIsWhereNothingHasToBeDone() throws {
        var feed = Feed(rows(1...400))
        for top in stride(from: CGFloat(39_300), to: 30_000, by: -100) { _ = feed.frame(top: top, speed: -100) }
        while feed.frame(top: 30_000, isMoving: false) {}
        func look(_ top: CGFloat) -> Window.Look {
            Window.Look(top: top, bottom: top + 700, edges: CGFloat(feed.range.lowerBound) * 100...CGFloat(feed.range.upperBound) * 100, isMoving: true)
        }
        let calm = try XCTUnwrap(feed.window.calmTops(look(30_000)))
        XCTAssertTrue(calm.contains(30_000))
        for top in stride(from: calm.lowerBound, through: calm.upperBound, by: 50) {
            var window = feed.window
            XCTAssertFalse(window.advance(look(top), in: feed.rows), "\(top)")
        }
        var window = feed.window
        XCTAssertTrue(window.advance(look(CGFloat(feed.range.lowerBound) * 100 + 700 * Window.growsAt - 1), in: feed.rows))
    }

    func testBothEndsOfTheFeedAreCalm() throws {
        let feed = Feed(rows(1...5))
        let calm = try XCTUnwrap(feed.window.calmTops(.init(top: 0, bottom: 700, edges: 0...500)))
        XCTAssertTrue(calm.contains(-5_000) && calm.contains(5_000), "there is nothing to come")
    }

    /// Two screens of tool rows are many rows. They stop at a number, and the reader still never gets to the end of them.
    func testLowRowsStopAtANumber() {
        var feed = Feed(rows(1...900), height: 28)
        var top: CGFloat = 900 * 28 - 700, most = 0
        while top > 6_000 {
            top -= 20
            // It opens with more, and only what comes later counts.
            if feed.frame(top: top, speed: -20), feed.added > 0 { most = max(most, Int(top / 28) - feed.range.lowerBound) }
            XCTAssertTrue(feed.covers(top))
        }
        XCTAssertLessThanOrEqual(most, Window.mostAhead + Window.rowsPerFastFrame + 1)
        while feed.frame(top: top, isMoving: false) {}
        XCTAssertLessThan(feed.range.count, Window.mostAhead + 26 + Int(Window.keep * 25) + Window.spare, "those behind the reader stay longer")
    }

    // MARK: Messages of one line

    private func message(_ index: Int, _ text: String, _ role: ThreadMessageRole = .user, isLast: Bool = false) -> ThreadFeedRow {
        let item = ThreadMessageItem(id: "m\(index)", role: role, authorLabel: "", body: text, timestampLabel: "", isStreaming: false)
        return .message(ThreadFeedMessageRow(message: ThreadFeedMessage(item: item, runID: nil, createdAt: Date(timeIntervalSince1970: 0)), showsAssistantMeta: isLast))
    }

    /// The space of a row that is as high as the row leaves the rows below it where they are.
    func testTheHeightOfAMessageOfOneLineIsLearned() {
        let rows = (0..<40).map { message($0, $0.isMultiple(of: 2) ? "질문 \($0)" : "Answer \($0)", $0.isMultiple(of: 2) ? .user : .assistant, isLast: !$0.isMultiple(of: 2)) }
        var window = Window()
        let range = window.resolve(rows, following: true, viewport: 300)
        XCTAssertGreaterThan(range.lowerBound, 2)
        for index in range { window.note(height: index.isMultiple(of: 2) ? 91 : 63, of: rows[index].id) }
        window.learnLines(in: rows)
        XCTAssertEqual(window.height(of: rows[0]), 91)
        XCTAssertEqual(window.height(of: rows[1]), 63)
        window.note(width: 320)
        window.note(width: 390)
        XCTAssertNotEqual(window.height(of: rows[0]), 91, "another width")
    }

    func testOnlyPlainShortMessagesAreTakenForOneLine() {
        XCTAssertEqual(message(1, "Hello there").line, .question)
        XCTAssertEqual(message(1, "Done", .assistant).line, .answer)
        XCTAssertEqual(message(1, "Done", .assistant, isLast: true).line, .lastAnswer)
        for text in ["", "one\ntwo", "# Title", "- item", "1. item", "> quote", "`code`", "see https://goat.si", "[a](b)", String(repeating: "word ", count: 12), String(repeating: "가", count: 20)] {
            XCTAssertNil(message(1, text).line, text)
        }
        XCTAssertNil(message(1, "Hello", .system).line)
    }

    // MARK: What a row is compared by

    func testARowIsLeftAloneUntilTheFeedLooksAgain() {
        let model = ThreadDetailViewModel(threadID: "t", machineID: "m", client: PreviewGoatCoreClient())
        func actions() -> ThreadFeedRowActions {
            ThreadFeedRowActions(disclose: { $0() }, openThread: nil, openTurnDiff: nil, openArtifact: nil, loadDeferredWork: { _ in })
        }
        let one = actions(), row = ThreadFeedRow.thinking(id: "a", label: "Thinking")
        let host = ThreadFeedRowHost(row: row, viewModel: model, actions: one)
        XCTAssertEqual(host, ThreadFeedRowHost(row: row, viewModel: model, actions: one))
        XCTAssertNotEqual(host, ThreadFeedRowHost(row: row, viewModel: model, actions: actions()), "the feed was drawn again")
        XCTAssertNotEqual(host, ThreadFeedRowHost(row: .thinking(id: "a", label: "Reading"), viewModel: model, actions: one))
    }

    /// Equal is not enough for SwiftUI in the first thread of a process, so a row that stays the same gets the same object.
    func testARowThatStaysTheSameKeepsItsObject() {
        let model = ThreadDetailViewModel(threadID: "t", machineID: "m", client: PreviewGoatCoreClient())
        let actions = ThreadFeedRowActions(disclose: { $0() }, openThread: nil, openTurnDiff: nil, openArtifact: nil, loadDeferredWork: { _ in })
        func host(_ label: String) -> ThreadFeedRowHost { ThreadFeedRowHost(row: .thinking(id: "a", label: label), viewModel: model, actions: actions) }
        weak var gone: ThreadFeedRowInput?
        do {
            let first = host("Thinking")
            gone = first.input
            XCTAssertTrue(host("Thinking").input === first.input)
            let next = host("Reading")
            XCTAssertFalse(next.input === first.input)
            XCTAssertEqual(next.input.row, .thinking(id: "a", label: "Reading"))
            XCTAssertTrue(host("Reading").input === next.input)
        }
        XCTAssertNil(gone, "only a row that is shown keeps it")
    }

    /// Nobody observes the names of bots and other threads. A row that shows one is drawn again when the workspace has new ones.
    func testARowThatNamesABotFollowsTheWorkspace() {
        let model = ThreadDetailViewModel(threadID: "t", machineID: "m", client: PreviewGoatCoreClient())
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient())
        let actions = ThreadFeedRowActions(disclose: { $0() }, openThread: nil, openTurnDiff: nil, openArtifact: nil, loadDeferredWork: { _ in })
        func host(_ attribution: ThreadInputAttribution?, role: ThreadMessageRole = .user) -> ThreadFeedRowHost {
            let item = ThreadMessageItem(
                id: "m1", role: role, authorLabel: "", body: "Hello", timestampLabel: "", isStreaming: false, inputAttribution: attribution
            )
            let row = ThreadFeedMessageRow(message: ThreadFeedMessage(item: item, runID: nil, createdAt: Date(timeIntervalSince1970: 0)), showsAssistantMeta: false)
            return ThreadFeedRowHost(row: .message(row), viewModel: model, actions: actions, workspace: workspace)
        }
        let named = host(.agent), plain = host(nil), report = host(nil, role: .system)
        XCTAssertEqual(named, host(.agent))
        workspace.snapshotCommitGeneration += 1
        XCTAssertNotEqual(named, host(.agent))
        XCTAssertNotEqual(report, host(nil, role: .system), "reports name threads too")
        XCTAssertEqual(plain, host(nil))
    }

    /// The feed looks at itself again when a drag begins and ends. Its rows have nothing to do with that.
    func testRowsKeepTheirActionsWhileTheThreadIsTheSame() {
        let model = ThreadDetailViewModel(threadID: "t", machineID: "m", client: PreviewGoatCoreClient()), store = ThreadFeedRowActionsStore()
        let summary = ThreadSummary(id: "k", title: "Refactor keychain cutover", projectName: "goat", machineName: "m", previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "m")
        func ask(_ rows: [ThreadFeedRow], machine: String = "m", opens: [Bool] = [true]) -> ThreadFeedRowActions {
            store.actions(for: .init(
                rows: rows, detail: ThreadDetailSnapshot(summary: summary, messages: [], activeModelLabel: ""), thread: ObjectIdentifier(model), environmentID: machine,
                navigator: nil, opens: opens
            )) { ThreadFeedRowActions(disclose: { $0() }, openThread: nil, openTurnDiff: nil, openArtifact: nil, loadDeferredWork: { _ in }) }
        }
        let some = rows(1...20), first = ask(some)
        XCTAssertTrue(ask(some) === first)
        XCTAssertFalse(ask(rows(1...21)) === first, "a new row")
        let next = ask(some)
        XCTAssertFalse(ask(some, machine: "other") === next)
        let other = ask(some)
        XCTAssertFalse(ask(some, opens: [false]) === other, "a control that can no longer open anything")
    }

    // MARK: Replies in parts

    private func parts(_ count: Int) -> [ThreadMarkdownRenderSegment] { (0..<count).map { .block(.horizontalRule(id: $0)) } }

    func testALongReplyGrowsByAFewPartsUntilItIsComplete() {
        let build = ThreadFeedRowBuild(height: 4_000)
        var shown: [Int] = []
        while !build.isComplete {
            shown.append(build.shown(of: "text") { parts(10) }.count)
            build.addParts()
        }
        XCTAssertEqual(shown, [2, 4, 6, 8, 10])
        XCTAssertEqual(build.shown(of: "text") { parts(10) }.count, 10)
    }

    /// The parts are spread over the frames that are left until the reply comes on screen.
    func testAReplyIsCompleteInTheFramesThatAreLeft() {
        let build = ThreadFeedRowBuild(height: 4_000)
        var frames = 8, most = 0, before = ThreadFeedRowBuild.partsPerFrame
        while !build.isComplete, frames > -2 {
            let count = build.shown(of: "text") { parts(50) }.count
            most = max(most, count - before)
            before = count
            build.addParts(within: CGFloat(frames))
            frames -= 1
        }
        XCTAssertTrue(build.isComplete)
        XCTAssertGreaterThanOrEqual(frames, -1)
        XCTAssertLessThanOrEqual(most, 7, "48 parts in 8 frames")
    }

    func testAReplyThatComesNearIsCompletedAtOnce() {
        let build = ThreadFeedRowBuild(height: 4_000)
        XCTAssertEqual(build.shown(of: "text") { parts(50) }.count, ThreadFeedRowBuild.partsPerFrame)
        build.finish()
        XCTAssertEqual(build.shown(of: "text") { parts(50) }.count, 50)
        XCTAssertEqual(build.shown(of: "a new text") { parts(60) }.count, 60)
    }

    /// A row that shows its message in another way never says how many parts it has.
    func testARowWithoutPartsIsNotWaitedFor() {
        let build = ThreadFeedRowBuild(height: 100)
        for _ in 0..<5 { build.addParts() }
        XCTAssertTrue(build.isComplete)
    }
}
