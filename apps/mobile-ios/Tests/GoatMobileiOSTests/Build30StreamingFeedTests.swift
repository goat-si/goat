#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 30: a long bot reply never leaves the chat blank, and a long turn of short messages keeps few rows mounted. Needs a
/// simulator.
@MainActor
final class Build30StreamingFeedTests: XCTestCase {
    /// Looks at the feed once for each frame of the display.
    @MainActor
    final class FrameWatch: NSObject {
        private(set) var frames = 0
        private(set) var blanks: [String] = []
        private(set) var mostMounted = 0
        private var link: CADisplayLink?
        private let feed: () -> UIScrollView?

        init(feed: @escaping () -> UIScrollView?) {
            self.feed = feed
            super.init()
            let link = CADisplayLink(target: self, selector: #selector(tick))
            link.add(to: .main, forMode: .common)
            self.link = link
        }

        @objc private func tick() {
            frames += 1
            guard let feed = feed() else { return blanks.append("no feed") }
            let rows = mounted(in: feed)
            mostMounted = max(mostMounted, rows.count)
            let height = feed.bounds.height - feed.adjustedContentInset.top - feed.adjustedContentInset.bottom
            // A row that only touches the edge shows nothing.
            if !rows.values.contains(where: { $0.maxY > 24 && $0.minY < height - 24 && $0.height > 1 }) {
                blanks.append("frame \(frames): offset \(Int(feed.contentOffset.y)) of \(Int(feed.contentSize.height))")
            }
        }

        func stop() { link?.invalidate(); link = nil }
    }

    var screen: Build23Screen?

    func settle(_ seconds: TimeInterval) async throws {
        // discipline-allow: test-fixed-sleep real UIKit layout and display frames; no child process or deadline
        try await Task.sleep(for: .seconds(seconds))
    }

    static func all<View: UIView>(_ type: View.Type, in view: UIView) -> [View] {
        ((view as? View).map { [$0] } ?? []) + view.subviews.flatMap { all(type, in: $0) }
    }

    /// The frames of the laid out rows in the visible area.
    static func mounted(in feed: UIScrollView) -> [String: CGRect] {
        var rows: [String: CGRect] = [:]
        for marker in all(ThreadFeedRowMarkerView.self, in: feed) where marker.places?.isShown(marker.rowID) == true {
            rows[marker.rowID] = marker.convert(marker.bounds, to: feed)
                .offsetBy(dx: 0, dy: -feed.contentOffset.y - feed.adjustedContentInset.top)
        }
        return rows
    }

    var feed: UIScrollView? {
        screen?.window.rootViewController.map { Self.all(UIScrollView.self, in: $0.view) }?
            .filter { !($0 is UITextView) && $0.bounds.width > 300 && $0.bounds.height > 200 }
            .max { $0.contentSize.height < $1.contentSize.height }
    }

    func watch(_ view: some View) async throws -> FrameWatch {
        let screen = Build23Screen(view)
        self.screen = screen
        try await settle(1)
        let watch = FrameWatch { [weak self] in self?.feed }
        addTeardownBlock { @MainActor in
            watch.stop()
            screen.close()
        }
        return watch
    }

    private func check(_ watch: FrameWatch, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertGreaterThan(watch.frames, 20, "the frames were looked at", file: file, line: line)
        XCTAssertEqual(watch.blanks.prefix(8), [], "\(watch.blanks.count) of \(watch.frames) frames without a row", file: file, line: line)
    }

    // MARK: The bot chat

    private static func reply(_ length: Int) -> String {
        var text = "", part = 0
        while text.utf16.count < length {
            part += 1
            text += """
            ## Part \(part)

            The quick brown fox jumps over the lazy dog. 한국어 문장도 함께 나옵니다. **Bold** and more words in one line of prose.

            - First point of part \(part)
            - Second point with more words than fit into one line of the phone screen

            | Name | Value |
            |---|---|
            | part | \(part) |


            """
        }
        return text
    }

    private func chat() async throws -> (model: GoatBotFullViewModel, watch: FrameWatch) {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.briefing = nil
        model.approvals = []
        model.replaceRows((0..<40).map { index in
            GoatBotChatRow(
                id: "r\(index)", kind: index.isMultiple(of: 2) ? .user : .bot,
                text: index.isMultiple(of: 2) ? "Question \(index)" : String(repeating: "More words about it. ", count: (index * 7) % 40 + 4),
                createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(Double(index) * 60)
            )
        })
        return (model, try await watch(GoatBotChatView(viewModel: model)))
    }

    private func stream(_ text: String, as id: String, step: Int, into model: GoatBotFullViewModel) async throws {
        model.apply(.insertRow(GoatBotChatRow(
            id: id, kind: .bot, text: "", createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(3_000), isStreaming: true
        )))
        let units = Array(text.utf16)
        for offset in stride(from: 0, to: units.count, by: step) {
            let piece = String(decoding: units[offset..<min(units.count, offset + step)], as: UTF16.self)
            model.apply(.appendText(rowID: id, offset: offset, text: piece))
            try await settle(0.012)
        }
    }

    func testALongBotReplyNeverLeavesTheChatBlank() async throws {
        let (model, watch) = try await chat()
        let text = Self.reply(32_000)
        try await stream(text, as: "live", step: 160, into: model)
        XCTAssertEqual(model.rows.last?.text, text)
        model.apply(.finishRow(rowID: "live"))
        try await settle(0.5)
        check(watch)
        XCTAssertLessThanOrEqual(try distanceFromEnd(), 48, "it followed the reply")
    }

    private func grow(_ model: GoatBotFullViewModel, pieces: Int, each: () throws -> Void = {}) async throws {
        var offset = try XCTUnwrap(model.rows.last?.text.utf16.count)
        for _ in 0..<pieces {
            let piece = Self.reply(400)
            model.apply(.appendText(rowID: "live", offset: offset, text: piece))
            offset += piece.utf16.count
            try await settle(0.02)
            try each()
        }
    }

    private func distanceFromEnd() throws -> CGFloat {
        let feed = try XCTUnwrap(feed)
        return feed.contentSize.height + feed.adjustedContentInset.bottom - feed.bounds.height - feed.contentOffset.y
    }

    /// A reply that grows with every frame does not run away from the chat that follows it.
    func testTheChatStaysAtTheEndOfAFastReply() async throws {
        let (model, watch) = try await chat()
        try await stream(Self.reply(2_000), as: "live", step: 400, into: model)
        try await settle(0.3)
        var far = 0
        // One piece is about 600 pt high.
        try await grow(model, pieces: 40) { if try distanceFromEnd() > 2_500 { far += 1 } }
        XCTAssertEqual(far, 0, "of 40 looks")
        try await settle(0.5)
        XCTAssertLessThanOrEqual(try distanceFromEnd(), 48)
        check(watch)
    }

    func scrollUp(by distance: CGFloat) async throws {
        let feed = try XCTUnwrap(feed), start = feed.contentOffset.y
        feed.setContentOffset(CGPoint(x: 0, y: start - distance), animated: true)
        for step in 1...20 {
            feed.contentOffset.y = start - distance * CGFloat(step) / 20
            try await settle(0.02)
        }
        feed.delegate?.scrollViewDidEndScrollingAnimation?(feed)
        try await settle(0.5)
    }

    func topRow() throws -> (id: String, top: CGFloat) {
        let row = try XCTUnwrap(Self.mounted(in: XCTUnwrap(feed)).filter { $0.value.maxY > 0 }.min { $0.value.minY < $1.value.minY })
        return (row.key, row.value.minY)
    }

    /// A reader who scrolled up keeps the line they read while the reply grows below, in the reply and above it.
    func testAReaderOfTheBotChatKeepsTheirPlace() async throws {
        for distance: CGFloat in [900, 3_000, 9_000] {
            let (model, watch) = try await chat()
            try await stream(Self.reply(5_000), as: "live", step: 400, into: model)
            try await settle(0.5)
            try await scrollUp(by: distance)
            let before = try topRow()
            var moved: CGFloat = 0
            try await grow(model, pieces: 30) {
                let now = try topRow()
                moved = max(moved, now.id == before.id ? abs(now.top - before.top) : .infinity)
            }
            XCTAssertLessThanOrEqual(moved, 2, "\(distance) pt up, at \(before.id)")
            check(watch)
            watch.stop()
            screen?.close()
        }
    }

    /// Build 31: the place is known from the moment the finger lifts, not only after the first change that follows.
    func testAReaderWhoDraggedUpKeepsTheirPlace() async throws {
        let (model, watch) = try await chat()
        try await stream(Self.reply(5_000), as: "live", step: 400, into: model)
        try await settle(0.5)
        let feed = try XCTUnwrap(feed)
        feed.delegate?.scrollViewWillBeginDragging?(feed)
        for _ in 0..<30 {
            feed.contentOffset.y -= 60
            try await settle(0.017)
        }
        feed.delegate?.scrollViewDidEndDragging?(feed, willDecelerate: false)
        try await settle(0.3)
        let before = try topRow()
        for round in 1...3 {
            model.replaceRows(model.rows.map { row in
                guard row.id == "r\(30 - round)" else { return row }
                var changed = row
                changed.text += String(repeating: " Edited in round \(round).", count: 12)
                return changed
            })
            try await settle(0.2)
            let now = try topRow()
            XCTAssertEqual(now.id, before.id, "round \(round)")
            XCTAssertEqual(now.top, before.top, accuracy: 2, "round \(round)")
        }
        check(watch)
    }

    /// Scrolling up to the first message loads the ones before it, without a tap.
    func testScrollingUpLoadsEarlierBotMessages() async throws {
        let (model, _) = try await chat()
        model.hasMoreHistory = true
        model.oldestSeq = 500
        try await settle(0.5)
        XCTAssertTrue(model.hasMoreHistory, "not while the chat stands at its end")
        try await scrollUp(by: XCTUnwrap(feed).contentOffset.y + 200)
        let feed = try XCTUnwrap(feed)
        // The height of the rows above was a guess, so the top can be a little further.
        for _ in 0..<20 where model.hasMoreHistory {
            feed.contentOffset.y = -feed.adjustedContentInset.top
            try await settle(0.05)
        }
        XCTAssertFalse(model.hasMoreHistory, "the last page was loaded")
    }

    /// Build 31: an older message changes while the reader is inside the reply. The lazy stack above is laid out again then and
    /// guesses the height of its rows anew.
    func testAReaderOfTheReplyKeepsTheirPlaceWhenAnOlderMessageChanges() async throws {
        for distance: CGFloat in [900, 3_000] {
            let (model, watch) = try await chat()
            try await stream(Self.reply(5_000), as: "live", step: 400, into: model)
            try await settle(0.5)
            try await scrollUp(by: distance)
            let before = try topRow()
            XCTAssertEqual(before.id, "live")
            for round in 1...4 {
                model.replaceRows(model.rows.map { row in
                    guard row.id == "r\(30 - round)" else { return row }
                    var changed = row
                    changed.text += String(repeating: " Edited in round \(round).", count: 12)
                    return changed
                })
                try await settle(0.2)
                let now = try topRow()
                XCTAssertEqual(now.id, before.id, "\(distance) pt up, round \(round)")
                XCTAssertEqual(now.top, before.top, accuracy: 2, "\(distance) pt up, round \(round)")
            }
            check(watch)
            watch.stop()
            screen?.close()
        }
    }

    /// A long reply the reader opened stays open when newer rows push it into the lazy stack.
    func testAnOpenedReplyStaysOpenInTheLazyStack() async throws {
        let (model, _) = try await chat()
        model.apply(.insertRow(GoatBotChatRow(
            id: "long", kind: .bot, text: Self.reply(4_000), createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(3_000)
        )))
        try await settle(0.3)
        let folded = try XCTUnwrap(Self.mounted(in: XCTUnwrap(feed))["long"]).height
        model.isDetailOpen("long").wrappedValue = true
        try await settle(0.3)
        let open = try XCTUnwrap(Self.mounted(in: XCTUnwrap(feed))["long"]).height
        XCTAssertGreaterThan(open, folded + 500)
        // A row below the lazy stack is always laid out. The stack can lay this one out again at any time, so once without it is enough.
        var wasAway = false
        for index in 0..<40 {
            model.apply(.insertRow(GoatBotChatRow(
                id: "n\(index)", kind: index.isMultiple(of: 2) ? .user : .bot, text: "Short \(index)",
                createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(4_000 + Double(index))
            )))
            try await settle(0.03)
            if Self.mounted(in: try XCTUnwrap(feed))["long"] == nil { wasAway = true }
        }
        try await settle(0.3)
        XCTAssertTrue(wasAway, "it went to the lazy stack")
        try await scrollUp(by: 1_000)
        let feed = try XCTUnwrap(feed)
        for _ in 0..<80 where Self.mounted(in: feed)["long"] == nil {
            feed.contentOffset.y -= 200
            try await settle(0.03)
        }
        XCTAssertEqual(try XCTUnwrap(Self.mounted(in: feed)["long"]).height, open, accuracy: 2)
    }

    // MARK: A long turn of short messages

    private struct Thread: View {
        @Bindable var viewModel: ThreadDetailViewModel
        @State private var row: String?
        var body: some View {
            if let detail = viewModel.feedDetail {
                ThreadFeedScrollView(viewModel: viewModel, detail: detail, scrolledRowID: $row)
            }
        }
    }

    /// The same in a thread whose messages differ in height.
    func testAReaderOfAThreadKeepsTheirPlace() async throws {
        for distance: CGFloat in [900, 3_000, 9_000] {
            let host = try await SlowNetHost()
            var lines = (1...40).map { seq in
                SlowNetHost.message(seq, String(repeating: "More words about it. ", count: seq.isMultiple(of: 2) ? (seq * 7) % 40 + 4 : 1), user: !seq.isMultiple(of: 2))
            }
            lines.append(["v": 1, "seq": 41, "type": "run.started", "runId": "live", "at": "2026-12-22T01:00:00Z"])
            let log = PagedLog(lines)
            host.bridge.inner.rpcStructuredResponder = { log.answer($0, $1) }
            let model = host.screen()
            await model.load()
            await model.waitForLiveRefreshIdle()
            let watch = try await watch(Thread(viewModel: model))
            var offset = 0
            func grow(_ text: String) async throws {
                model.applyStreamingDelta(text, offsetUTF16: UInt64(offset), itemID: "a1")
                offset += text.utf16.count
                try await settle(0.02)
            }
            for _ in 0..<12 { try await grow(Self.reply(400)) }
            try await settle(0.5)
            try await scrollUp(by: distance)
            let before = try topRow()
            var moved: CGFloat = 0
            for _ in 0..<30 {
                try await grow(Self.reply(400))
                let now = try topRow()
                moved = max(moved, now.id == before.id ? abs(now.top - before.top) : .infinity)
            }
            XCTAssertLessThanOrEqual(moved, 2, "\(distance) pt up, at \(before.id)")
            check(watch)
            watch.stop()
            screen?.close()
        }
    }

    func testALongTurnOfShortMessagesKeepsFewRowsMounted() async throws {
        let host = try await SlowNetHost(), at = "2026-12-22T01:00:00Z"
        var lines = (1...40).map { SlowNetHost.message($0, "Message \($0)", user: !$0.isMultiple(of: 2)) }
        lines.append(["v": 1, "seq": 41, "type": "run.started", "runId": "live", "at": at])
        let log = PagedLog(lines)
        host.bridge.inner.rpcStructuredResponder = { log.answer($0, $1) }
        let model = host.screen()
        await model.load()
        await model.waitForLiveRefreshIdle()
        let watch = try await watch(Thread(viewModel: model))
        for seq in 42...221 {
            log.append([["v": 1, "seq": seq, "type": "item.completed", "runId": "live", "at": at, "item": [
                "id": "n\(seq)", "type": "assistant_message", "messageId": "n\(seq)", "text": "Step \(seq).",
            ]]])
            await model.refreshFromPull()
            await model.waitForLiveRefreshIdle()
            try await settle(0.017)
        }
        try await settle(0.5)
        check(watch)
        let feed = try XCTUnwrap(feed), heights = Self.mounted(in: feed).values.map(\.height).sorted()
        let twoScreens = Int(2 * feed.bounds.height / max(1, heights[heights.count / 2]))
        XCTAssertLessThan(watch.mostMounted, twoScreens + 3 * ThreadFeedEagerRows.batch, "of 180 new rows")
        XCTAssertLessThan(twoScreens + 3 * ThreadFeedEagerRows.batch, 150, "the bound says something")
    }
}

@MainActor
private func mounted(in feed: UIScrollView) -> [String: CGRect] { Build30StreamingFeedTests.mounted(in: feed) }
#endif
