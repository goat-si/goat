#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The whole thread screen while a turn runs and pages arrive late (Build 31, lane L4). Needs a simulator.
@MainActor
final class Build31HistoryOscillationFeedTests: XCTestCase {
    /// One turn that runs: some calls and a short message, again and again.
    private static func run(_ head: Int, messageEvery step: Int = 4) -> [[String: Any]] {
        (1...head).map { seq in
            var line: [String: Any] = ["v": 1, "seq": seq, "type": "item.completed", "runId": "live", "at": Build30ThreadScreen.at]
            if seq == 1 {
                line["type"] = "run.started"
            } else if seq == 2 {
                line["item"] = ["id": "ask", "type": "user_message", "messageId": "ask", "text": "계속해 줘"]
            } else if seq.isMultiple(of: step) {
                line["item"] = ["id": "say\(seq)", "type": "assistant_message", "messageId": "say\(seq)", "text": "\(seq)번째 단계를 확인했습니다. " + String(repeating: "다음을 봅니다. ", count: seq % 7)]
            } else {
                line["item"] = ["id": "call\(seq)", "type": "command_execution", "command": "echo \(seq)", "status": "completed", "exitCode": 0]
            }
            return line
        }
    }

    private func open(_ head: Int, messageEvery step: Int = 4) async throws -> (SlowNetHost, Build30ThreadScreen) {
        let host = try await SlowNetHost()
        host.client.threadOpens.timing.gapWait = .milliseconds(50)
        host.client.threadOpens.timing.pageTimeout = .seconds(20)
        host.sendCard(["status": "running", "activeRunId": "live"])
        host.bridge.setLog(Self.run(head, messageEvery: step))
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        let screen = try await Build30ThreadScreen(showing: vm, of: host)
        addTeardownBlock { @MainActor in screen.close() }
        return (host, screen)
    }

    /// How far the rows the reader saw moved, in the worst frame. No row left counts as a jump. "Working" is always the first row of the turn,
    /// so it says nothing about the place.
    private func worstMove(from before: Build30ThreadScreen.Frame, in frames: [Build30ThreadScreen.Frame]) -> CGFloat {
        let read = before.rows.filter { !$0.key.hasPrefix("run-fold:") }
        return frames.map { frame in read.compactMap { row, top in frame.rows[row].map { abs($0 - top) } }.min() ?? 100_000 }.max() ?? .infinity
    }

    /// The report: a first open, one drag of 150 pt, and pages that come and go while the turn runs.
    func testADragOnAFirstOpenHoldsWhilePagesArrive() async throws {
        let (host, screen) = try await open(400)
        let strays = try await screen.drag(by: -15, times: 10)
        XCTAssertLessThanOrEqual(strays.map(abs).max() ?? .infinity, 2)
        XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom)
        let before = screen.look()
        screen.watch()
        for head in stride(from: 600, through: 1_200, by: 200) {
            host.bridge.setLog(Self.run(head))
            host.bridge.holdsOlderPages = true
            await screen.vm.refreshInPlace(afterSave: false, isAsked: true)
            try await screen.settle(0.3)
            host.bridge.holdsOlderPages = false
            host.bridge.answerHeldPages()
            try await screen.settle(0.4)
        }
        let worst = worstMove(from: before, in: screen.stopWatching())
        print("B31 drag moved=\(worst) fromEnd=\(screen.distanceFromEnd) oldest=\(screen.vm.oldestHistorySeq ?? 0) rows=\(screen.look().rows.keys.sorted())")
        XCTAssertLessThanOrEqual(worst, 2, "the reader was moved")
        XCTAssertNil(screen.look().rows["ask"], "not at the first message")
        XCTAssertGreaterThan(screen.distanceFromEnd, 100, "not at the end")
        XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom)
    }

    /// The reader goes up to the top. The older page arrives above them, with newest pages in between. It brings more rows than are laid
    /// out at once.
    func testAnOlderPageLeavesTheRowAtTheTopWhereItIs() async throws {
        let (host, screen) = try await open(900, messageEvery: 2)
        for round in 1...3 {
            host.bridge.holdsOlderPages = true
            let feed = try XCTUnwrap(screen.feed)
            _ = try await screen.drag(by: -60, times: 400) { feed.contentOffset.y <= -feed.adjustedContentInset.top + 1 }
            await eventually("\(round): the older page is asked for") { screen.vm.isLoadingOlderHistory }
            try await screen.settle(0.3)
            let before = screen.look(), oldest = try XCTUnwrap(screen.vm.oldestHistorySeq)
            screen.watch()
            host.bridge.setLog(Self.run(900 + round * 150, messageEvery: 2))
            await screen.vm.refreshInPlace(afterSave: false, isAsked: true)
            try await screen.settle(0.2)
            host.bridge.holdsOlderPages = false
            host.bridge.answerHeldPages()
            await eventually("\(round): the older page arrives") { (screen.vm.oldestHistorySeq ?? .max) < oldest }
            try await screen.settle(0.4)
            let worst = worstMove(from: before, in: screen.stopWatching())
            print("B31 older \(round) moved=\(worst) oldest=\(oldest)->\(screen.vm.oldestHistorySeq ?? 0) offset=\(feed.contentOffset.y) before=\(before.rows) after=\(screen.look().rows)")
            XCTAssertLessThanOrEqual(worst, 2, "\(round): the reader was moved")
            XCTAssertNil(screen.look().rows["ask"], "\(round): not at the first message")
            XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom, "\(round)")
        }
    }

    /// Nobody scrolled. The feed follows the end through every gap.
    func testAFollowedFeedStaysAtItsEndThroughGaps() async throws {
        let (host, screen) = try await open(400)
        for head in stride(from: 600, through: 1_000, by: 200) {
            host.bridge.setLog(Self.run(head))
            host.bridge.holdsOlderPages = true
            await screen.vm.refreshInPlace(afterSave: false, isAsked: true)
            try await screen.settle(0.3)
            XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1, "\(head) during the gap")
            host.bridge.holdsOlderPages = false
            host.bridge.answerHeldPages()
            try await screen.settle(0.4)
            XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1, "\(head) after it")
        }
        XCTAssertTrue(screen.vm.scrollState.isPinnedToBottom)
    }
}
#endif
