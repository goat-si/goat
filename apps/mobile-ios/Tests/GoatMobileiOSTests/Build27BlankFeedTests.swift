#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The real feed in a window: rows stay on screen whatever the run and the reader do (Build 27, blank feed). Needs a simulator.
@MainActor
final class Build27BlankFeedTests: XCTestCase {
    private struct Screen: View {
        @Bindable var viewModel: ThreadDetailViewModel
        @State private var row: String?
        var body: some View {
            if let detail = viewModel.feedDetail {
                ThreadFeedScrollView(viewModel: viewModel, detail: detail, scrolledRowID: $row).environment(\.goatPalette, .light)
            }
        }
    }

    private var screen: Build23Screen?
    private var window: UIWindow { screen?.window ?? UIWindow() }
    private var host: SlowNetHost?
    private var log = PagedLog()
    private var vm: ThreadDetailViewModel?
    /// The longest time in seconds with rows in the feed and none on screen, since the last `watch`.
    private var longestBlank: TimeInterval = 0
    private var watching: Task<Void, Never>?

    private static let at = "2026-12-22T01:00:00Z"

    // MARK: The thread

    private func show(_ lines: [[String: Any]]) async throws -> ThreadDetailViewModel {
        let host = try await SlowNetHost()
        log = PagedLog(lines)
        let log = log
        host.bridge.inner.rpcStructuredResponder = { log.answer($0, $1) }
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        let screen = Build23Screen(Screen(viewModel: vm))
        self.screen = screen
        addTeardownBlock { @MainActor [weak self] in
            self?.watching?.cancel()
            screen.close()
        }
        self.host = host
        self.vm = vm
        try await settle(1)
        return vm
    }

    /// Settled turns of one question and one long answer, 40 lines in all.
    private static var history: [[String: Any]] {
        (1...40).map { seq in
            var line = SlowNetHost.message(
                seq, seq.isMultiple(of: 2) ? "Answer \(seq). " + String(repeating: "More words about it. ", count: 20) : "Question \(seq)",
                user: !seq.isMultiple(of: 2)
            )
            line["runId"] = "run-\((seq + 1) / 2)"
            return line
        }
    }

    private static func started(_ seq: Int) -> [[String: Any]] {
        [
            ["v": 1, "seq": seq, "type": "run.started", "runId": "live", "at": at],
            ["v": 1, "seq": seq + 1, "type": "item.completed", "runId": "live", "at": at, "item": [
                "id": "ask", "type": "user_message", "messageId": "ask", "text": "Go on",
            ]],
        ]
    }

    private static func command(_ seq: Int) -> [String: Any] {
        ["v": 1, "seq": seq, "type": "item.completed", "runId": "live", "at": at, "item": [
            "id": "c\(seq)", "type": "command_execution", "command": "make \(seq)", "input": "make \(seq)", "status": "completed",
        ]]
    }

    private static func note(_ seq: Int) -> [String: Any] {
        ["v": 1, "seq": seq, "type": "item.completed", "runId": "live", "at": at, "item": [
            "id": "n\(seq)", "type": "assistant_message", "messageId": "n\(seq)",
            "text": "Step \(seq). " + String(repeating: "What I found so far. ", count: 25),
        ]]
    }

    private func arrive(_ lines: [[String: Any]]) async {
        log.append(lines)
        await vm?.refreshFromPull()
        await vm?.waitForLiveRefreshIdle()
    }

    // MARK: The screen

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

    /// The rows that reach into the visible area, by their top edge there.
    private var rowsOnScreen: [String: CGFloat] {
        guard let scroll = scrollView else { return [:] }
        func all(_ view: UIView) -> [ThreadFeedRowMarkerView] {
            ((view as? ThreadFeedRowMarkerView).map { [$0] } ?? []) + view.subviews.flatMap(all)
        }
        let insets = scroll.adjustedContentInset, height = scroll.bounds.height - insets.top - insets.bottom
        var rows: [String: CGFloat] = [:]
        for marker in all(scroll) where marker.places?.isShown(marker.rowID) == true {
            let frame = marker.convert(marker.bounds, to: scroll), top = frame.minY - scroll.contentOffset.y - insets.top
            if top + frame.height > 0, top < height { rows[marker.rowID] = top }
        }
        return rows
    }

    private func watch() {
        longestBlank = 0
        watching?.cancel()
        watching = Task { @MainActor [weak self] in
            var since: Date?
            while !Task.isCancelled {
                guard let self else { return }
                if self.rowsOnScreen.isEmpty {
                    let start = since ?? Date()
                    since = start
                    self.longestBlank = max(self.longestBlank, Date().timeIntervalSince(start))
                } else { since = nil }
                try? await Task.sleep(for: .milliseconds(8))  // discipline-allow: test-fixed-sleep samples the real layout
            }
        }
    }

    private func scroll(to top: CGFloat) async throws {
        let scroll = try XCTUnwrap(scrollView), start = scroll.contentOffset.y
        scroll.setContentOffset(CGPoint(x: 0, y: top), animated: true)
        for step in 1...6 {
            scroll.contentOffset.y = start + (top - start) * CGFloat(step) / 6
            try await settle(0.03)
        }
        scroll.delegate?.scrollViewDidEndScrollingAnimation?(scroll)
        try await settle(0.2)
    }

    private var places: ThreadFeedRowPlaces? {
        func first(_ view: UIView) -> ThreadFeedRowPlaces? {
            (view as? ThreadFeedRowMarkerView)?.places ?? view.subviews.lazy.compactMap(first).first
        }
        return scrollView.flatMap(first)
    }

    /// Scroll positions while `action` runs, one for each move.
    private func offsets(for seconds: Double) async throws -> [CGFloat] {
        let scroll = try XCTUnwrap(scrollView)
        var offsets = [scroll.contentOffset.y]
        let end = Date().addingTimeInterval(seconds)
        while Date() < end {
            if abs(scroll.contentOffset.y - (offsets.last ?? 0)) > 0.4 { offsets.append(scroll.contentOffset.y) }
            try await settle(0.004)
        }
        return offsets
    }

    // MARK: A blank viewport comes back

    func testABlankFeedBringsAReaderWhoLeftTheEndBackToTheirRow() async throws {
        _ = try await show(Self.history + Self.started(41) + (43...50).map(Self.command))
        let feed = try XCTUnwrap(scrollView), places = try XCTUnwrap(places)
        try await scroll(to: feed.contentSize.height * 0.4)
        let read = try XCTUnwrap(rowsOnScreen.min { $0.value < $1.value }), start = feed.contentOffset.y
        places.hidesRowsForTesting = true
        await arrive([Self.command(51)])
        let quick = try await offsets(for: 0.8)
        XCTAssertGreaterThan(quick.count, 3, "it moves although the reader left the end")
        XCTAssertLessThan(try XCTUnwrap(quick.map { abs($0 - start) }.max()), feed.bounds.height * 2.5, "no old message flashes by")
        let slow = try await offsets(for: 2.5)
        XCTAssertGreaterThan(slow.count, 3, "five tries were not the end")
        places.hidesRowsForTesting = false
        try await settle(1)
        let back = try XCTUnwrap(rowsOnScreen[read.key], "the row being read is back, not the newest one")
        XCTAssertEqual(back, read.value, accuracy: 2)
        let rest = try await offsets(for: 1)
        XCTAssertEqual(rest.count, 1, "and then it holds still")
    }

    /// The rows come back while the rescue is away from the reader's place. It still ends there.
    func testRowsThatShowOnTheWayDoNotBecomeTheReadersPlace() async throws {
        _ = try await show(Self.history + Self.started(41) + (43...50).map(Self.command))
        let feed = try XCTUnwrap(scrollView), places = try XCTUnwrap(places)
        try await scroll(to: feed.contentSize.height * 0.6)
        let read = try XCTUnwrap(rowsOnScreen.min { $0.value < $1.value }), start = feed.contentOffset.y
        places.hidesRowsForTesting = true
        await arrive([Self.command(51)])
        let limit = Date().addingTimeInterval(5)
        while abs(feed.contentOffset.y - start) < 100, Date() < limit { try await settle(0.002) }
        XCTAssertGreaterThan(abs(feed.contentOffset.y - start), 100, "it is away")
        places.hidesRowsForTesting = false
        try await settle(1)
        XCTAssertEqual(try XCTUnwrap(rowsOnScreen[read.key]), read.value, accuracy: 2)
    }

    func testABlankFeedThatFollowsTheEndReturnsToTheEnd() async throws {
        _ = try await show(Self.history + Self.started(41) + (43...50).map(Self.command))
        let feed = try XCTUnwrap(scrollView), places = try XCTUnwrap(places)
        places.hidesRowsForTesting = true
        await arrive([Self.command(51)])
        try await settle(2)
        places.hidesRowsForTesting = false
        try await settle(1)
        XCTAssertLessThanOrEqual(feed.contentSize.height + feed.adjustedContentInset.bottom - feed.bounds.height - feed.contentOffset.y, 48)
    }

    func testABlankFeedComesBackWhileAnOlderPageLoads() async throws {
        let vm = try await show((1...140).map { SlowNetHost.message($0, user: !$0.isMultiple(of: 2)) })
        XCTAssertTrue(vm.hasMoreHistory)
        let log = log, gate = HeldSendHost.Gate(), places = try XCTUnwrap(places)
        host?.bridge.inner.rpcStructuredResponder = { method, params in
            if method == "read_page", ((LiveGoatCoreClientProjections.parseJSONObject(params)?["before"] as? NSNumber)?.int64Value ?? .max) < 1_000 {
                gate.wait()
            }
            return log.answer(method, params)
        }
        defer { gate.open() }
        try await scroll(to: -XCTUnwrap(scrollView).adjustedContentInset.top)
        await eventually("the page is asked for") { vm.isLoadingOlderHistory }
        places.hidesRowsForTesting = true
        vm.upsertMessage(ThreadMessageItem(id: "new", role: .assistant, authorLabel: "GOAT", body: "New", timestampLabel: "", isStreaming: false))
        let moves = try await offsets(for: 0.8)
        places.hidesRowsForTesting = false
        XCTAssertTrue(vm.isLoadingOlderHistory, "the page has not come")
        XCTAssertGreaterThan(moves.count, 3, "the reader does not wait for the page")
    }

    // MARK: Rows stay

    func testFoldingATallTurnDuringARunKeepsRowsOnScreen() async throws {
        var lines = Self.history
        lines.append(["v": 1, "seq": 41, "type": "run.started", "runId": "live", "at": Self.at])
        lines += (42...101).map { $0.isMultiple(of: 2) ? Self.note($0) : Self.command($0) }
        lines.append(SlowNetHost.message(102, "Done").merging(["runId": "live"]) { $1 })
        lines.append(["v": 1, "seq": 103, "type": "run.finished", "runId": "live", "outcome": "completed", "at": "2026-12-22T01:09:00Z"])
        let vm = try await show(lines)
        // The rows are counted. The height of the feed is a guess about rows that are not laid out, and can be 4,000 pt off.
        func rows() throws -> Set<String> {
            let detail = try XCTUnwrap(vm.feedDetail)
            return Set(vm.feedState.rows(for: vm.feedState.resolved(for: detail, steerOrder: vm.turnControl.steerOrder)).map(\.id))
        }
        // The ones the feed on screen has laid out, on screen or near it.
        func mounted() -> Set<String> {
            func all(_ view: UIView) -> [ThreadFeedRowMarkerView] { ((view as? ThreadFeedRowMarkerView).map { [$0] } ?? []) + view.subviews.flatMap(all) }
            return Set((scrollView.map(all) ?? []).filter { $0.places?.isShown($0.rowID) == true }.map(\.rowID))
        }
        let folded = try rows()
        for round in 1...3 {
            vm.feedState.toggleRunFold("live")
            try await settle(0.6)
            let opened = try rows().subtracting(folded)
            XCTAssertEqual(opened.count, 30, "the work of 30 steps opened, between their notes")
            XCTAssertFalse(mounted().isDisjoint(with: opened), "and shows in the feed")
            watch()
            vm.feedState.toggleRunFold("live")
            try await settle(0.8)
            XCTAssertEqual(try rows(), folded, "round \(round)")
            XCTAssertTrue(mounted().isDisjoint(with: opened), "round \(round)")
            XCTAssertLessThan(longestBlank, 0.05, "round \(round)")
            XCTAssertFalse(rowsOnScreen.isEmpty, "round \(round)")
        }
    }

    func testTwoHundredToolEventsNeverLeaveAnEmptyViewport() async throws {
        _ = try await show(Self.history + Self.started(41))
        watch()
        for seq in 43...242 { await arrive([seq.isMultiple(of: 9) ? Self.note(seq) : Self.command(seq)]) }
        try await settle(0.5)
        XCTAssertLessThan(longestBlank, 0.05)
        XCTAssertFalse(rowsOnScreen.isEmpty)
    }

    func testTheEndOfATurnKeepsTheNewestRowOnScreen() async throws {
        let vm = try await show(Self.history + Self.started(41) + (43...90).map { $0.isMultiple(of: 3) ? Self.command($0) : Self.note($0) })
        watch()
        await arrive([
            SlowNetHost.message(91, "All done").merging(["runId": "live"]) { $1 },
            ["v": 1, "seq": 92, "type": "run.finished", "runId": "live", "outcome": "completed", "at": "2026-12-22T01:09:00Z"],
        ])
        try await settle(1)
        XCTAssertLessThan(longestBlank, 0.05)
        XCTAssertEqual(vm.messages.last?.body, "All done")
        XCTAssertNotNil(rowsOnScreen["m91"], "\(rowsOnScreen.keys.sorted())")
    }

    func testComingBackDuringAFlingShowsRows() async throws {
        let vm = try await show(Self.history)
        let feed = try XCTUnwrap(scrollView)
        // The scroll is under way when another screen covers the feed, and its end is never reported.
        feed.setContentOffset(CGPoint(x: 0, y: feed.contentSize.height * 0.4), animated: true)
        try await settle(0.03)
        let shown = window.rootViewController
        window.rootViewController = UIViewController()
        try await settle(0.3)
        window.rootViewController = shown
        try await settle(0.5)
        XCTAssertFalse(rowsOnScreen.isEmpty)
        try XCTUnwrap(places).hidesRowsForTesting = true
        vm.upsertMessage(ThreadMessageItem(id: "new", role: .assistant, authorLabel: "GOAT", body: "New", timestampLabel: "", isStreaming: false))
        let moves = try await offsets(for: 0.8)
        XCTAssertGreaterThan(moves.count, 3, "the scroll that never ended does not hold the rescue back")
    }
}
#endif
