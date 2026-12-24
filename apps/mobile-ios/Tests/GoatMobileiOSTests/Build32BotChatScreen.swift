#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// A bot chat in a window, looked at in every display frame (Build 32, lane L4).
@MainActor
final class Build32BotChatScreen {
    struct Frame {
        /// The rows on screen: how far their top edge is from the top of the visible area.
        let rows: [String: CGFloat]
        /// Every row that is laid out.
        let mounted: Set<String>
        let offset: CGFloat
        let height: CGFloat
    }

    let model: GoatBotFullViewModel
    let screen: Build23Screen
    private var link: CADisplayLink?
    private(set) var frames: [Frame] = []

    init(_ model: GoatBotFullViewModel) async throws {
        self.model = model
        screen = Build23Screen(GoatBotChatView(viewModel: model))
        try await settle(1)
    }

    /// Questions with short, long and very long answers. The very long ones are opened, so they are many screens high.
    static func conversation(_ turns: Int) async -> GoatBotFullViewModel {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.briefing = nil
        model.approvals = []
        model.replaceRows((0..<turns * 2).map { index in
            let turn = index / 2 + 1, isUser = index.isMultiple(of: 2)
            let length = turn.isMultiple(of: 5) ? 6_000 : turn.isMultiple(of: 3) ? 2_500 : 60
            return GoatBotChatRow(
                id: "r\(index)", kind: isUser ? .user : .bot, text: isUser ? "Question \(turn)" : Build30ThreadScreen.reply(length),
                createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(Double(index) * 60)
            )
        })
        for turn in stride(from: 5, through: turns, by: 5) { model.isDetailOpen("r\(turn * 2 - 1)").wrappedValue = true }
        return model
    }

    func close() {
        link?.invalidate()
        link = nil
        model.cancelAllTasks()
        screen.close()
    }

    func settle(_ seconds: TimeInterval) async throws {
        // discipline-allow: test-fixed-sleep real UIKit layout and display frames; no child process or deadline
        try await Task.sleep(for: .seconds(seconds))
    }

    // MARK: Views

    var feed: UIScrollView? {
        Build30StreamingFeedTests.all(ChatFeedTailMarkerView.self, in: screen.window).lazy.compactMap(\.enclosingFeed).first
    }

    var keeper: GoatBotFeedOffsetKeeper? {
        Build30StreamingFeedTests.all(GoatBotFeedLayoutProbeView.self, in: screen.window).first?.keeper
    }

    var distanceFromEnd: CGFloat {
        guard let feed else { return .infinity }
        return feed.contentSize.height + feed.adjustedContentInset.bottom - feed.bounds.height - feed.contentOffset.y
    }

    func look() -> Frame {
        guard let feed else { return Frame(rows: [:], mounted: [], offset: 0, height: 0) }
        let mounted = Build30StreamingFeedTests.mounted(in: feed)
        let height = feed.bounds.height - feed.adjustedContentInset.top - feed.adjustedContentInset.bottom
        return Frame(
            rows: mounted.filter { $0.value.maxY > 0 && $0.value.minY < height && $0.value.height > 1 }.mapValues(\.minY),
            mounted: Set(mounted.keys), offset: feed.contentOffset.y, height: feed.contentSize.height
        )
    }

    func topRow() throws -> (id: String, top: CGFloat) {
        let row = try XCTUnwrap(look().rows.min { $0.value < $1.value }, "a blank chat")
        return (row.key, row.value)
    }

    func watch() {
        frames = []
        link?.invalidate()
        let link = CADisplayLink(target: self, selector: #selector(tick))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    @discardableResult
    func stopWatching() -> [Frame] {
        link?.invalidate()
        link = nil
        return frames
    }

    @objc private func tick() { frames.append(look()) }

    // MARK: The reader's finger

    /// Moves the chat by `step` in each frame, as a finger does. Returns how far the rows moved more than that, for each frame. The keeper is
    /// told of a `hand` as UIKit tells of a real one. Without one only the delegate says it, a moment later.
    func drag(
        by step: CGFloat, times: Int, hand: GoatBotFeedOffsetKeeper.Hand? = .finger, until stop: () -> Bool = { false }
    ) async throws -> [CGFloat] {
        guard let feed else { return [] }
        var strays: [CGFloat] = []
        let keeper = keeper
        keeper?.handForTesting = hand
        defer { keeper?.handForTesting = nil }
        feed.delegate?.scrollViewWillBeginDragging?(feed)
        for _ in 0..<times where !stop() {
            let before = look()
            let top = -feed.adjustedContentInset.top
            let end = max(top, feed.contentSize.height + feed.adjustedContentInset.bottom - feed.bounds.height)
            let target = min(end, max(top, feed.contentOffset.y + step)), moved = target - feed.contentOffset.y
            feed.contentOffset.y = target
            try await settle(0.017)
            let after = look()
            let shared = before.rows.compactMap { row, y in after.rows[row].map { y - $0 - moved } }
            // No row in common means that the chat went further than a whole screen.
            strays.append(shared.max { abs($0) < abs($1) } ?? feed.bounds.height)
        }
        keeper?.handForTesting = nil
        feed.delegate?.scrollViewDidEndDragging?(feed, willDecelerate: false)
        return strays
    }

    /// How far the message at the top of `before` moved at most, in the frames since. The day above it belongs to another one once older
    /// messages are there.
    static func drift(of before: Frame, in frames: [Frame]) -> CGFloat {
        guard let top = before.rows.filter({ !$0.key.hasPrefix("day:") }).min(by: { $0.value < $1.value }) else { return .infinity }
        return frames.map { frame in frame.rows[top.key].map { abs($0 - top.value) } ?? .infinity }.max() ?? .infinity
    }

    // MARK: The reply

    func write(_ text: String, as id: String, from offset: Int = 0) {
        if offset == 0 {
            model.apply(.insertRow(GoatBotChatRow(
                id: id, kind: .bot, text: "", createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(90_000), isStreaming: true
            )))
        }
        model.apply(.appendText(rowID: id, offset: offset, text: text))
    }

    func edit(_ id: String, adding text: String) {
        model.replaceRows(model.rows.map { row in
            guard row.id == id else { return row }
            var changed = row
            changed.text += text
            return changed
        })
    }
}
#endif
