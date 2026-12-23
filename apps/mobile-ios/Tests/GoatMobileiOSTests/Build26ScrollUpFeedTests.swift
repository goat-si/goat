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
        window.rootViewController = UIHostingController(rootView: Screen(viewModel: vm))
        window.makeKeyAndVisible()
        addTeardownBlock { @MainActor [window] in
            window.isHidden = true
            window.rootViewController = nil
        }
        try await settle(1)
        return vm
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

    /// One scroll of the reader to the top. UIKit has no screen to advance the animation here, so the test moves the offset.
    private func scrollToTop() async throws {
        let scroll = try XCTUnwrap(scrollView)
        let start = scroll.contentOffset.y, top = -scroll.adjustedContentInset.top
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
