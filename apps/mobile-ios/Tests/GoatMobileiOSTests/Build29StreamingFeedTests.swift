#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// A long reply streams into the real feed (Build 29). Every frame shows a row and drawn text, also when the reply is
/// replaced, sent again from its start, or handed over to the saved message. Needs a simulator.
@MainActor
final class Build29StreamingFeedTests: XCTestCase {
    private struct Screen: View {
        @Bindable var viewModel: ThreadDetailViewModel
        @State private var row: String?
        var body: some View {
            if let detail = viewModel.feedDetail {
                ThreadFeedScrollView(viewModel: viewModel, detail: detail, scrolledRowID: $row).environment(\.goatPalette, .light)
            }
        }
    }

    /// Looks at the feed once for each frame of the display.
    @MainActor
    private final class FrameWatch: NSObject {
        private(set) var frames = 0
        private(set) var blanks: [String] = []
        private(set) var emptyTails = 0
        private var link: CADisplayLink?
        private let look: () -> (isBlank: Bool, tail: CGFloat?, note: String)
        var phase = ""

        init(look: @escaping () -> (isBlank: Bool, tail: CGFloat?, note: String)) {
            self.look = look
            super.init()
            let link = CADisplayLink(target: self, selector: #selector(tick))
            link.add(to: .main, forMode: .common)
            self.link = link
        }

        @objc private func tick() {
            frames += 1
            let now = look()
            if now.isBlank { blanks.append("\(phase) frame \(frames): \(now.note)") }
            if let tail = now.tail, tail < 12 { emptyTails += 1 }
        }

        func stop() { link?.invalidate(); link = nil }
    }

    private var screen: Build23Screen?
    private var host: SlowNetHost?
    private var log = PagedLog()
    private static let at = "2026-12-22T01:00:00Z"
    private static let tailID = "streaming-tail"

    private func show() async throws -> (vm: ThreadDetailViewModel, watch: FrameWatch) {
        // Folds and tool calls show, whatever another test left in the settings.
        let settings = SettingsThreadBehaviorPageModel(preferences: .app), saved = settings.toolCallVisibility.rawValue
        settings.selectToolCall("showAll")
        addTeardownBlock { @MainActor in settings.selectToolCall(saved) }
        let host = try await SlowNetHost()
        var lines: [[String: Any]] = (1...40).map { seq in
            var line = SlowNetHost.message(
                seq, seq.isMultiple(of: 2) ? "Answer \(seq). " + String(repeating: "More words about it. ", count: 20) : "Question \(seq)",
                user: !seq.isMultiple(of: 2)
            )
            line["runId"] = "run-\((seq + 1) / 2)"
            return line
        }
        lines.append(["v": 1, "seq": 41, "type": "run.started", "runId": "live", "at": Self.at])
        lines.append(["v": 1, "seq": 42, "type": "item.completed", "runId": "live", "at": Self.at, "item": [
            "id": "ask", "type": "user_message", "messageId": "ask", "text": "Go on",
        ]])
        log = PagedLog(lines)
        let log = log
        host.bridge.inner.rpcStructuredResponder = { log.answer($0, $1) }
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        let screen = Build23Screen(Screen(viewModel: vm))
        self.screen = screen
        self.host = host
        try await settle(1)
        let watch = FrameWatch { [weak self] in self?.look() ?? (false, nil, "") }
        addTeardownBlock { @MainActor in
            watch.stop()
            screen.close()
        }
        return (vm, watch)
    }

    private func settle(_ seconds: TimeInterval) async throws {
        // discipline-allow: test-fixed-sleep real UIKit layout and display frames; no child process or deadline
        try await Task.sleep(for: .seconds(seconds))
    }

    // MARK: The screen

    private func all<View: UIView>(_ type: View.Type, in view: UIView) -> [View] {
        ((view as? View).map { [$0] } ?? []) + view.subviews.flatMap { all(type, in: $0) }
    }

    private var feed: UIScrollView? {
        screen?.window.rootViewController.map { all(UIScrollView.self, in: $0.view) }?
            .filter { !($0 is UITextView) && $0.bounds.width > 300 && $0.bounds.height > 200 }
            .max { $0.contentSize.height < $1.contentSize.height }
    }

    private func look() -> (isBlank: Bool, tail: CGFloat?, note: String) {
        guard let feed else { return (true, nil, "no feed") }
        let insets = feed.adjustedContentInset, height = feed.bounds.height - insets.top - insets.bottom
        var shown: [String] = [], tail: CGFloat?
        for marker in all(ThreadFeedRowMarkerView.self, in: feed) where marker.places?.isShown(marker.rowID) == true {
            let frame = marker.convert(marker.bounds, to: feed), top = frame.minY - feed.contentOffset.y - insets.top
            if marker.rowID == Self.tailID { tail = frame.height }
            // A row that only touches the edge shows nothing.
            if top + frame.height > 24, top < height - 24, frame.height > 1 { shown.append(marker.rowID) }
        }
        return (shown.isEmpty, tail, "offset \(Int(feed.contentOffset.y)) of \(Int(feed.contentSize.height)), tail \(tail.map { Int($0) } ?? -1)")
    }

    /// How many pixels of the visible feed are dark.
    private func ink() throws -> Int {
        let window = try XCTUnwrap(screen?.window), format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let picture = UIGraphicsImageRenderer(bounds: window.bounds, format: format).image { context in
            UIColor.white.setFill()
            context.fill(window.bounds)
            window.layer.render(in: context.cgContext)
        }
        let width = Int(window.bounds.width), height = Int(window.bounds.height)
        var pixels = [UInt8](repeating: 255, count: width * height)
        pixels.withUnsafeMutableBytes { buffer in
            let context = CGContext(
                data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue
            )
            if let image = picture.cgImage { context?.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height)) }
        }
        return pixels.count { $0 < 120 }
    }

    // MARK: The reply

    /// Headings, prose, Korean, lists, quotes, code and a table, of the asked length.
    private static func reply(_ length: Int) -> String {
        var text = "", part = 0
        while text.utf16.count < length {
            part += 1
            text += """
            ## Part \(part)

            The quick brown fox jumps over the lazy dog. 한국어 문장도 함께 나옵니다. **Bold** and `code` stay in one line of prose.

            - First point of part \(part)
            - Second point with more words than fit into one line of the phone screen
              - A nested point

            > A quote of part \(part) that is long enough to wrap.

            ```swift
            let part = \(part)
            print(part)
            ```

            | Name | Value |
            |---|---|
            | part | \(part) |


            """
        }
        return text
    }

    private var inks: [(phase: String, count: Int)] = []

    private func stream(_ text: String, item: String, from start: Int = 0, step: Int, into vm: ThreadDetailViewModel) async throws {
        let units = Array(text.utf16)
        var offset = start, count = 0
        while offset < units.count {
            let end = min(units.count, offset + step)
            vm.applyStreamingDelta(String(decoding: units[offset..<end], as: UTF16.self), offsetUTF16: UInt64(offset), itemID: item)
            offset = end
            count += 1
            try await settle(0.012)
            if count.isMultiple(of: 25) { inks.append(("\(item) at \(offset)", try ink())) }
        }
    }

    private func after(_ phase: String) async throws {
        for frame in 0..<12 {
            try await settle(0.017)
            inks.append(("\(phase) +\(frame)", try ink()))
        }
    }

    private func check(_ watch: FrameWatch, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertGreaterThan(watch.frames, 20, "the frames were looked at", file: file, line: line)
        XCTAssertEqual(watch.blanks.prefix(8), [], "\(watch.blanks.count) of \(watch.frames) frames without a row", file: file, line: line)
        XCTAssertEqual(watch.emptyTails, 0, "the reply never loses its height", file: file, line: line)
        let empty = inks.filter { $0.count < 200 }
        XCTAssertEqual(empty.prefix(8).map { "\($0.phase): \($0.count)" }, [], "\(empty.count) of \(inks.count) pictures are blank", file: file, line: line)
    }

    func testAReplyThatGrowsTo32KNeverLeavesTheScreenBlank() async throws {
        let (vm, watch) = try await show()
        watch.phase = "growing"
        try await stream(Self.reply(32_000), item: "a1", step: 97, into: vm)
        try await after("grown")
        check(watch)
    }

    /// The end of the feed moves by what the reply grew, and by nothing the lazy stack assumes about other rows.
    func testTheFeedGrowsByWhatTheReplyGrows() async throws {
        let (vm, _) = try await show()
        let text = Self.reply(20_000)
        try await stream(String(text.prefix(300)), item: "a1", step: 300, into: vm)
        try await settle(0.3)
        let feed = try XCTUnwrap(feed), height = feed.contentSize.height, tail = try XCTUnwrap(look().tail)
        try await stream(text, item: "a1", from: String(text.prefix(300)).utf16.count, step: 400, into: vm)
        try await settle(0.5)
        let grown = try XCTUnwrap(look().tail) - tail
        XCTAssertGreaterThan(grown, 5_000)
        XCTAssertEqual(feed.contentSize.height - height, grown, accuracy: 60)
    }

    /// A reader who scrolled up keeps the row they read while the reply grows below.
    func testAReaderAboveTheReplyKeepsTheirPlace() async throws {
        let (vm, watch) = try await show()
        let text = Self.reply(20_000)
        try await stream(String(text.prefix(4_000)), item: "a1", step: 400, into: vm)
        try await settle(0.3)
        try await scrollUp(by: 6_000)
        let before = try XCTUnwrap(topRow())
        watch.phase = "reading"
        try await stream(text, item: "a1", from: String(text.prefix(4_000)).utf16.count, step: 200, into: vm)
        try await settle(0.3)
        let after = try XCTUnwrap(topRow())
        XCTAssertEqual(after.id, before.id)
        XCTAssertEqual(after.top, before.top, accuracy: 2)
        check(watch)
    }

    private func topRow() -> (id: String, top: CGFloat)? {
        guard let feed else { return nil }
        return all(ThreadFeedRowMarkerView.self, in: feed).lazy.first?.places?.current.map { ($0.rowID, $0.top) }
    }

    /// Many turns with long replies: rows go to the lazy stack on the way.
    func testRowsThatJoinTheLazyStackNeverLeaveTheScreenBlank() async throws {
        let (vm, watch) = try await show()
        var seq = 42
        for turn in 1...16 {
            watch.phase = "turn \(turn)"
            let text = Self.reply(turn.isMultiple(of: 3) ? 8_000 : 500)
            try await stream(text, item: "t\(turn)", step: 900, into: vm)
            vm.finalizeStreamingTail()
            log.append([
                ["v": 1, "seq": seq + 1, "type": "item.completed", "runId": "live", "at": Self.at, "item": [
                    "id": "t\(turn)", "type": "assistant_message", "messageId": "t\(turn)", "text": text,
                ]],
                ["v": 1, "seq": seq + 2, "type": "item.completed", "runId": "live", "at": Self.at, "item": [
                    "id": "ask\(turn)", "type": "user_message", "messageId": "ask\(turn)", "text": "And then \(turn)?",
                ]],
            ])
            seq += 2
            await vm.refreshFromPull()
            await vm.waitForLiveRefreshIdle()
            try await settle(0.1)
            inks.append(("turn \(turn)", try ink()))
        }
        try await settle(0.5)
        check(watch)
        XCTAssertLessThan(mountedRows, 30, "most of the 36 new rows went to the lazy stack")
    }

    private var mountedRows: Int {
        feed.map { all(ThreadFeedRowMarkerView.self, in: $0).count { $0.places?.isShown($0.rowID) == true } } ?? 0
    }

    /// The top edge of a row in the visible area.
    private func top(_ rowID: String) -> CGFloat? {
        guard let feed else { return nil }
        return all(ThreadFeedRowMarkerView.self, in: feed).first { $0.rowID == rowID && $0.places?.isShown(rowID) == true }
            .map { $0.convert($0.bounds, to: feed).minY - feed.contentOffset.y - feed.adjustedContentInset.top }
    }

    /// A finger on the feed, for the feed's own bookkeeping.
    private func scrollUp(by distance: CGFloat) async throws {
        let feed = try XCTUnwrap(feed), start = feed.contentOffset.y
        feed.setContentOffset(CGPoint(x: 0, y: start - distance), animated: true)
        for step in 1...20 {
            feed.contentOffset.y = start - distance * CGFloat(step) / 20
            try await settle(0.02)
        }
        feed.delegate?.scrollViewDidEndScrollingAnimation?(feed)
        try await settle(0.5)
    }

    /// A finished long reply is read while many messages arrive below it.
    func testAReaderInAFinishedReplyKeepsTheirPlaceWhileRowsArrive() async throws {
        let (vm, watch) = try await show()
        let text = Self.reply(16_000)
        try await stream(text, item: "a1", step: 900, into: vm)
        vm.finalizeStreamingTail()
        log.append([["v": 1, "seq": 43, "type": "item.completed", "runId": "live", "at": Self.at, "item": [
            "id": "a1", "type": "assistant_message", "messageId": "a1", "text": text,
        ]]])
        await vm.refreshFromPull()
        await vm.waitForLiveRefreshIdle()
        try await settle(0.5)
        try await scrollUp(by: 5_000)
        let row = try XCTUnwrap(topRow()).id, before = try XCTUnwrap(top(row))
        XCTAssertLessThan(before, -1_000, "in the middle of the reply")
        watch.phase = "arriving"
        for seq in 44...83 {
            log.append([["v": 1, "seq": seq, "type": "item.completed", "runId": "live", "at": Self.at, "item": [
                "id": "m\(seq)", "type": seq.isMultiple(of: 2) ? "user_message" : "assistant_message", "messageId": "m\(seq)", "text": "Message \(seq)",
            ]]])
            await vm.refreshFromPull()
            await vm.waitForLiveRefreshIdle()
        }
        try await settle(0.5)
        XCTAssertGreaterThan(mountedRows, 40, "all of them wait below")
        // A row further up loses 30 pt meanwhile, in Build 28 too. A handed over row would move by thousands.
        XCTAssertEqual(try XCTUnwrap(top(row)), before, accuracy: 32)
        check(watch)
    }

    /// The next message of the same turn takes the row of the one before it.
    func testTheNextMessageOfTheTurnNeverLeavesTheScreenBlank() async throws {
        let (vm, watch) = try await show()
        for (index, length) in [32_000, 9_000, 400].enumerated() {
            watch.phase = "message \(index)"
            try await stream(Self.reply(length), item: "a\(index)", step: 700, into: vm)
            try await after("message \(index)")
        }
        check(watch)
    }

    /// A piece got lost, and the machine sends the text again from its start in pieces.
    func testAReplySentAgainFromItsStartNeverLeavesTheScreenBlank() async throws {
        let (vm, watch) = try await show()
        let text = Self.reply(24_000)
        try await stream(text, item: "a1", step: 700, into: vm)
        let height = try XCTUnwrap(look().tail)
        watch.phase = "again"
        try await stream(text, item: "a1", step: 700, into: vm)
        try await after("again")
        XCTAssertEqual(try XCTUnwrap(look().tail), height, accuracy: 1)
        check(watch)
    }

    /// The end of the reply: the saved message takes the place of the streamed row under another ID.
    func testTheSavedMessageTakesOverWithoutABlankFrame() async throws {
        let (vm, watch) = try await show()
        let text = Self.reply(32_000)
        try await stream(text, item: "a1", step: 900, into: vm)
        watch.phase = "final"
        vm.finalizeStreamingTail()
        try await after("final")
        watch.phase = "saved"
        log.append([
            ["v": 1, "seq": 43, "type": "item.completed", "runId": "live", "at": Self.at, "item": [
                "id": "a1", "type": "assistant_message", "messageId": "a1", "text": text,
            ]],
            ["v": 1, "seq": 44, "type": "run.finished", "runId": "live", "outcome": "completed", "at": "2026-12-22T01:09:00Z"],
        ])
        await vm.refreshFromPull()
        await vm.waitForLiveRefreshIdle()
        try await after("saved")
        try await settle(0.5)
        XCTAssertEqual(vm.messages.last?.body, text)
        check(watch)
    }
}
#endif
