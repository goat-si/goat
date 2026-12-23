#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The real feed in a window: what the reader's scrolling loads (Build 26 I12). Needs a simulator.
@MainActor
final class Build26ScrollUpFeedTests: XCTestCase {
    private struct Screen: View {
        @Bindable var viewModel: ThreadDetailViewModel
        @State private var row: String?
        var body: some View {
            if let detail = viewModel.feedDetail {
                ThreadFeedScrollView(viewModel: viewModel, detail: detail, scrolledRowID: $row).environment(\.goatPalette, .light)
            }
        }
    }

    private let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))

    private func show(_ log: PagedLog) async throws -> ThreadDetailViewModel {
        let host = try await SlowNetHost()
        host.bridge.inner.rpcStructuredResponder = { log.answer($0, $1) }
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        try await show(vm)
        return vm
    }

    private func show(_ vm: ThreadDetailViewModel) async throws {
        window.rootViewController = UIHostingController(rootView: Screen(viewModel: vm))
        window.makeKeyAndVisible()
        addTeardownBlock { @MainActor [window] in
            window.isHidden = true
            window.rootViewController = nil
        }
        try await settle(1)
    }

    /// Questions and answers, each pair a run of its own, so nothing folds.
    private static func conversation(_ count: Int) -> [[String: Any]] {
        (1...count).map { seq in
            var line = SlowNetHost.message(seq, user: !seq.isMultiple(of: 2))
            line["runId"] = "run-\((seq + 1) / 2)"
            return line
        }
    }

    private func settle(_ seconds: TimeInterval) async throws {
        // discipline-allow: test-fixed-sleep real UIKit layout and scrolling; no child process or deadline
        try await Task.sleep(for: .seconds(seconds))
    }

    private var scrollView: UIScrollView? {
        func all(_ view: UIView) -> [UIScrollView] { ((view as? UIScrollView).map { [$0] } ?? []) + view.subviews.flatMap(all) }
        return window.rootViewController.map { all($0.view) }?
            .filter { !($0 is UITextView) && $0.bounds.width > 300 && $0.bounds.height > 200 }
            .max { $0.contentSize.height < $1.contentSize.height }
    }

    /// One scroll of the reader. UIKit has no screen to advance the animation here, so the test moves the offset.
    private func scrollToTop() async throws { try await scroll(to: -XCTUnwrap(scrollView).adjustedContentInset.top) }

    private func scroll(to top: CGFloat) async throws {
        let scroll = try XCTUnwrap(scrollView)
        let start = scroll.contentOffset.y
        scroll.setContentOffset(CGPoint(x: 0, y: top), animated: true)
        for step in 1...6 {
            scroll.contentOffset.y = start + (top - start) * CGFloat(step) / 6
            try await settle(0.03)
        }
        scroll.delegate?.scrollViewDidEndScrollingAnimation?(scroll)
    }

    func testEveryScrollToTheTopGoesFurtherUntilTheFirstMessage() async throws {
        let vm = try await show(PagedLog(Self.conversation(900)))
        let feed = try XCTUnwrap(scrollView)
        XCTAssertGreaterThan(feed.contentSize.height, feed.bounds.height * 2, "the feed scrolls")
        var positions: [UInt64] = []
        for _ in 0..<30 where vm.hasMoreHistory {
            try await scrollToTop()
            try await settle(0.7)
            positions.append(vm.oldestHistorySeq ?? 0)
        }
        XCTAssertFalse(vm.hasMoreHistory, "stopped at \(positions)")
        XCTAssertEqual(vm.messages.count, 900)
        XCTAssertEqual(vm.messages.first?.body, "Message 1")
    }

    /// The owner's thread: above the screen is one long folded turn. The reader scrolls up once and waits.
    func testALongFoldedTurnAboveTheScreenDoesNotStopTheReader() async throws {
        let answer = (1...80).map { "Line \($0) of a long answer." }.joined(separator: "\n\n")
        let vm = try await show(PagedLog(PagedLog.longTurn(answer: answer)))
        XCTAssertTrue(vm.hasMoreHistory)
        try await scrollToTop()
        await eventually("The messages before the turn load") { vm.messages.first?.body == "Message 1" }
        XCTAssertFalse(vm.hasMoreHistory)
        XCTAssertFalse(vm.isLoadingOlderHistory)
    }

    /// The rows on screen by ID, with their distance from the top of the feed.
    private func rowsOnScreen() throws -> [String: CGFloat] {
        let scroll = try XCTUnwrap(scrollView)
        func all(_ view: UIView) -> [ThreadFeedRowMarkerView] { ((view as? ThreadFeedRowMarkerView).map { [$0] } ?? []) + view.subviews.flatMap(all) }
        var tops: [String: CGFloat] = [:]
        for marker in all(scroll) where marker.places?.isShown(marker.rowID) == true {
            let frame = marker.convert(marker.bounds, to: scroll)
            if frame.intersects(scroll.bounds) { tops[marker.rowID] = frame.minY - scroll.contentOffset.y }
        }
        return tops
    }

    /// The reader scrolled to the top, and the older page is still on its way.
    private func showWithAPageOnItsWay() async throws -> (SlowNetHost, ThreadDetailViewModel) {
        let host = try await SlowNetHost()
        host.client.threadOpens.timing.pageTimeout = .seconds(20)
        host.bridge.setLog(Self.conversation(900))
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        try await show(vm)
        host.bridge.holdsOlderPages = true
        try await scrollToTop()
        await eventually("The older page is asked for") { vm.isLoadingOlderHistory }
        return (host, vm)
    }

    func testAReaderWhoWentBackToTheEndStaysThere() async throws {
        let (host, vm) = try await showWithAPageOnItsWay()
        let feed = try XCTUnwrap(scrollView)
        func end() -> CGFloat { feed.contentSize.height + feed.adjustedContentInset.bottom - feed.bounds.height }
        // The feed learns its real height only while it scrolls, so one scroll can stop short of the end.
        for _ in 0..<5 where end() - feed.contentOffset.y > 4 {
            try await scroll(to: end())
            try await settle(0.3)
        }
        XCTAssertLessThanOrEqual(end() - feed.contentOffset.y, 4, "the reader is at the end")
        host.bridge.answerHeldPages()
        await eventually("The older page arrives") { vm.messages.count == 200 }
        try await settle(1)
        XCTAssertNotNil(try rowsOnScreen()["m900"], "the newest message is on screen")
        // The app scrolls to the marker above the feed's bottom padding, and counts 48 pt as the end.
        XCTAssertLessThanOrEqual(end() - feed.contentOffset.y, 48)
    }

    func testAReaderWhoScrolledOnKeepsTheRowOnScreen() async throws {
        let (host, vm) = try await showWithAPageOnItsWay()
        try await scroll(to: 1_500)
        try await settle(0.3)
        let before = try rowsOnScreen()
        XCTAssertGreaterThan(before.count, 2)
        host.bridge.answerHeldPages()
        await eventually("The older page arrives") { vm.messages.count == 200 }
        try await settle(1)
        let after = try rowsOnScreen()
        XCTAssertEqual(Set(after.keys), Set(before.keys), "the same rows are on screen")
        for (row, top) in before { XCTAssertEqual(after[row] ?? .infinity, top, accuracy: 1.5, row) }
        XCTAssertEqual(vm.messages.count, 200, "a reader who left the top loads nothing more")
    }

    func testTheRowBeingReadStaysWhenOlderOnesArrive() async throws {
        let vm = try await show(PagedLog(Self.conversation(900)))
        try await scrollToTop()
        try await settle(1)
        let scroll = try XCTUnwrap(scrollView)
        XCTAssertGreaterThan(scroll.contentOffset.y, 200, "the older rows are above, and the feed did not jump to them")
        let loaded = vm.messages.count
        try await settle(1.5)
        XCTAssertEqual(vm.messages.count, loaded, "a reader who does nothing loads nothing more")
        XCTAssertTrue(vm.hasMoreHistory)
    }
}
#endif
