#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The whole thread screen in a window, with a log that can grow. Every display frame is looked at (Build 30, lane L4).
@MainActor
final class Build30ThreadScreen {
    struct Frame {
        /// The rows on screen: how far their top edge is from the top of the window.
        let rows: [String: CGFloat]
        /// The bottom edge of the feed's last point, in the window.
        let end: CGFloat?
        let feedBottom: CGFloat
        let offset: CGFloat
        let editor: CGRect
        let editorOffset: CGFloat
    }

    static let at = "2026-12-24T01:00:00Z"
    let vm: ThreadDetailViewModel
    let log: PagedLog
    let screen: Build23Screen
    /// The header's model, for a screen whose test opens Find.
    let chrome: ThreadChromeViewModel
    private let host: SlowNetHost
    private var link: CADisplayLink?
    private(set) var frames: [Frame] = []
    private var seq: Int

    init(_ lines: [[String: Any]]) async throws {
        host = try await SlowNetHost()
        log = PagedLog(lines)
        seq = lines.compactMap { $0["seq"] as? Int }.max() ?? 0
        let log = log
        host.bridge.inner.rpcStructuredResponder = { log.answer($0, $1) }
        let vm = host.screen()
        self.vm = vm
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        let chrome = ThreadChromeViewModel(threadID: vm.threadID, client: vm.client)
        self.chrome = chrome
        screen = Build23Screen(NavigationStack { ThreadDetailView(viewModel: vm, destinations: .none, chrome: chrome) })
        try await settle(1.2)
    }

    /// A thread the test loaded itself, from a machine that can keep pages waiting.
    init(showing vm: ThreadDetailViewModel, of host: SlowNetHost) async throws {
        self.host = host
        self.vm = vm
        log = PagedLog()
        seq = 0
        let chrome = ThreadChromeViewModel(threadID: vm.threadID, client: vm.client)
        self.chrome = chrome
        screen = Build23Screen(NavigationStack { ThreadDetailView(viewModel: vm, destinations: .none, chrome: chrome) })
        try await settle(1.2)
    }

    func close() {
        link?.invalidate()
        link = nil
        screen.close()
    }

    func settle(_ seconds: TimeInterval) async throws {
        // discipline-allow: test-fixed-sleep real UIKit layout and display frames; no child process or deadline
        try await Task.sleep(for: .seconds(seconds))
    }

    // MARK: Views

    func all<View: UIView>(_ type: View.Type, in view: UIView) -> [View] {
        ((view as? View).map { [$0] } ?? []) + view.subviews.flatMap { all(type, in: $0) }
    }

    var feed: UIScrollView? { all(ChatFeedTailMarkerView.self, in: screen.window).lazy.compactMap(\.enclosingFeed).first }
    var editor: ComposerKeyTextView? { all(ComposerKeyTextView.self, in: screen.window).first }
    var keeper: ThreadFeedOffsetKeeper? { all(ThreadFeedLayoutProbeView.self, in: screen.window).first?.keeper }

    /// How far the feed is from its last point.
    var distanceFromEnd: CGFloat {
        guard let feed else { return .infinity }
        return feed.contentSize.height + feed.adjustedContentInset.bottom - feed.bounds.height - feed.contentOffset.y
    }

    func look() -> Frame {
        guard let feed else { return Frame(rows: [:], end: nil, feedBottom: 0, offset: 0, editor: .zero, editorOffset: 0) }
        var rows: [String: CGFloat] = [:]
        let visible = feed.convert(feed.bounds, to: nil)
        for marker in all(ThreadFeedRowMarkerView.self, in: feed) where marker.places?.isShown(marker.rowID) == true {
            let frame = marker.convert(marker.bounds, to: nil)
            if frame.intersects(visible) { rows[marker.rowID] = frame.minY }
        }
        let tail = all(ChatFeedTailMarkerView.self, in: feed).first
        return Frame(
            rows: rows, end: tail.map { $0.convert($0.bounds, to: nil).maxY }, feedBottom: visible.maxY, offset: feed.contentOffset.y,
            editor: editor.map { $0.convert($0.bounds, to: nil) } ?? .zero, editorOffset: editor?.contentOffset.y ?? 0
        )
    }

    func watch() {
        frames = []
        link?.invalidate()
        let link = CADisplayLink(target: self, selector: #selector(tick))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    func stopWatching() -> [Frame] {
        link?.invalidate()
        link = nil
        return frames
    }

    @objc private func tick() { frames.append(look()) }

    // MARK: The reader's finger

    /// Moves the feed by `step` in each frame, as a finger does. Returns how far the rows moved more than that, for each frame.
    func drag(by step: CGFloat, times: Int, until stop: () -> Bool = { false }) async throws -> [CGFloat] {
        guard let feed else { return [] }
        var strays: [CGFloat] = []
        feed.delegate?.scrollViewWillBeginDragging?(feed)
        for _ in 0..<times where !stop() {
            let before = look()
            let end = max(-feed.adjustedContentInset.top, feed.contentSize.height + feed.adjustedContentInset.bottom - feed.bounds.height)
            let target = min(end, max(-feed.adjustedContentInset.top, feed.contentOffset.y + step))
            let moved = target - feed.contentOffset.y
            feed.contentOffset.y = target
            try await settle(0.017)
            let after = look()
            let shared = before.rows.compactMap { row, top in after.rows[row].map { top - $0 - moved } }
            // No row in common means that the feed went further than a whole screen.
            strays.append(shared.max { abs($0) < abs($1) } ?? feed.bounds.height)
        }
        feed.delegate?.scrollViewDidEndDragging?(feed, willDecelerate: false)
        return strays
    }

    // MARK: The log

    func add(_ type: String, run: String, item: [String: Any]? = nil, extra: [String: Any] = [:]) {
        seq += 1
        var line: [String: Any] = ["v": 1, "seq": seq, "type": type, "runId": run, "at": Self.at]
        line["item"] = item
        line.merge(extra) { $1 }
        log.append([line])
    }

    func refresh() async {
        await vm.refreshFromPull()
        await vm.waitForLiveRefreshIdle()
    }

    /// Korean and English prose with lists and code, of about the asked length.
    static func reply(_ length: Int) -> String {
        var text = "", part = 0
        while text.utf16.count < length {
            part += 1
            text += """
            ## \(part)번째 정리

            스크롤을 조금만 올려도 화면이 크게 움직이지 않아야 합니다. The quick brown fox jumps over the lazy dog. **굵은 글씨**와 `code`가 함께 나옵니다.

            - 첫 번째 항목
            - 두 번째 항목은 한 줄보다 길어서 다음 줄로 넘어가는 문장입니다. More words than fit into one line.

            ```swift
            let part = \(part)
            ```


            """
        }
        return text
    }

    /// Questions with short, long and very long answers, each pair a run of its own.
    static func conversation(_ turns: Int) -> [[String: Any]] {
        (1...turns * 2).map { seq in
            let turn = (seq + 1) / 2, isUser = !seq.isMultiple(of: 2)
            let length = turn.isMultiple(of: 5) ? 9_000 : turn.isMultiple(of: 3) ? 2_500 : 60
            var line = SlowNetHost.message(seq, isUser ? "질문 \(turn)" : reply(length), user: isUser)
            line["runId"] = "run-\(turn)"
            return line
        }
    }
}

extension ChatFeedTailMarkerView {
    var enclosingFeed: UIScrollView? {
        sequence(first: superview, next: { $0?.superview }).lazy.compactMap { $0 as? UIScrollView }.first
    }
}
#endif
