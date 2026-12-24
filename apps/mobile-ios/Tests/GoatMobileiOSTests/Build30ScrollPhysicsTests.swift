#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Scrolling through replies of very different heights (Build 30, lane L4). Needs a simulator.
@MainActor
final class Build30ScrollPhysicsTests: XCTestCase {
    private func show(_ turns: Int = 30) async throws -> Build30ThreadScreen {
        let screen = try await Build30ThreadScreen(Build30ThreadScreen.conversation(turns))
        addTeardownBlock { @MainActor in screen.close() }
        return screen
    }

    /// A small upward scroll moves the rows by what the finger moved, and never by screens.
    func testScrollingUpMovesTheRowsByWhatTheFingerMoved() async throws {
        let screen = try await show()
        let feed = try XCTUnwrap(screen.feed)
        print("B30 start offset=\(feed.contentOffset.y) height=\(feed.contentSize.height) fromEnd=\(screen.distanceFromEnd)")
        let strays = try await screen.drag(by: -40, times: 400)
        for (index, stray) in strays.enumerated() where abs(stray) > 2 { print("B30 up frame \(index) stray=\(stray)") }
        print("B30 after offset=\(feed.contentOffset.y) height=\(feed.contentSize.height)")
        XCTAssertLessThanOrEqual(strays.map(abs).max() ?? .infinity, 2, "a row moved further than the finger")
    }

    /// A reader who scrolled up stays there while the running turn calls tools and writes (Bug 1B).
    func testAReaderWhoScrolledUpIsNeverTakenBackToTheEnd() async throws {
        for distance in [30, 90, 200] {
            let screen = try await show()
            screen.add("run.started", run: "live")
            screen.add("item.completed", run: "live", item: ["id": "ask", "type": "user_message", "messageId": "ask", "text": "계속해 줘"])
            await screen.refresh()
            try await screen.settle(0.6)
            _ = try await screen.drag(by: -40, times: distance)
            XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom, "\(distance): Latest shows")
            let before = screen.look()
            screen.watch()
            for call in 1...12 {
                screen.add("item.completed", run: "live", item: [
                    "id": "call\(call)", "type": "command_execution", "command": "echo \(call)", "status": "completed", "aggregatedOutput": "\(call)", "exitCode": 0,
                ])
                await screen.refresh()
                let text = "진행 상황 \(call). "
                screen.vm.applyStreamingDelta(text, offsetUTF16: UInt64((call - 1) * text.utf16.count), itemID: "reply")
                try await screen.settle(0.12)
            }
            screen.vm.finalizeStreamingTail()
            try await screen.settle(0.8)
            var worst: CGFloat = 0
            for frame in screen.stopWatching() {
                let moves = before.rows.compactMap { row, top in frame.rows[row].map { abs($0 - top) } }
                worst = max(worst, moves.min() ?? 100_000)
            }
            print("B30 reading \(distance) moved=\(worst) fromEnd=\(screen.distanceFromEnd) pinned=\(screen.vm.scrollState.isPinnedToBottom)")
            XCTAssertLessThanOrEqual(worst, 2, "\(distance): the reader was moved")
            XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom, "\(distance): Latest still shows")
            screen.close()
        }
    }

    /// Nothing runs. The reader drags up, lets go and reads on. At the end there is no empty space under the last message.
    func testAnIdleFeedStaysWhereTheFingerLeftIt() async throws {
        let screen = try await show()
        let resting = screen.look()
        XCTAssertLessThanOrEqual(abs(resting.feedBottom - (try XCTUnwrap(resting.end))), 60, "empty space under the last message")
        for distance in [1, 10, 60] {
            _ = try await screen.drag(by: -40, times: distance)
            let left = screen.look()
            screen.watch()
            try await screen.settle(0.8)
            let offsets = screen.stopWatching().map(\.offset)
            print("B30 idle \(distance) left=\(left.offset) range=\(offsets.min() ?? 0)...\(offsets.max() ?? 0)")
            XCTAssertEqual(offsets.min() ?? 0, left.offset, accuracy: 1, "\(distance)")
            XCTAssertEqual(offsets.max() ?? 0, left.offset, accuracy: 1, "\(distance)")
        }
        XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom, "Latest shows")
    }

    /// Flings from the end to the first message with a rest after each, and back. Long replies come and go on the way.
    func testFlingsThroughLongRepliesNeverJumpAndComeToRestWhereTheyEnd() async throws {
        let screen = try await show(45)
        var moved: [String] = [], rests: [String] = [], blanks = 0
        func fling(_ step: CGFloat, _ name: String) async throws {
            for (frame, stray) in try await screen.drag(by: step, times: 25).enumerated() where abs(stray) > 2 {
                moved.append("\(name) frame \(frame): \(Int(stray))")
            }
            let before = screen.look()
            screen.watch()
            try await screen.settle(0.45)
            for frame in screen.stopWatching() {
                if frame.rows.isEmpty { blanks += 1 }
                let shift = before.rows.compactMap { row, top in frame.rows[row].map { abs($0 - top) } }.min() ?? 10_000
                if shift > 2 { rests.append("\(name): \(Int(shift))"); break }
            }
        }
        for round in 1...10 { try await fling(-150, "up \(round)") }
        XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom)
        for round in 1...30 where screen.distanceFromEnd > 1 { try await fling(150, "down \(round)") }
        print("B30 flings moved=\(moved.count) \(moved.prefix(6)) rests=\(rests.count) \(rests.prefix(6)) blanks=\(blanks) fromEnd=\(screen.distanceFromEnd)")
        XCTAssertEqual(moved.prefix(6), [], "rows moved by something else than the finger")
        XCTAssertEqual(rests.prefix(6), [], "the feed moved after the finger was gone")
        XCTAssertEqual(blanks, 0)
        XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1)
        XCTAssertTrue(screen.vm.scrollState.isPinnedToBottom, "Latest hides at the end")
    }

    /// Back down to the newest message: no snap on the way, no bounce at the end, and Latest goes away.
    func testScrollingDownReachesTheEndAndStaysThere() async throws {
        let screen = try await show()
        _ = try await screen.drag(by: -40, times: 250)
        XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom, "Latest shows away from the end")
        let strays = try await screen.drag(by: 40, times: 700) { screen.distanceFromEnd < 1 }
        for (index, stray) in strays.enumerated() where abs(stray) > 2 { print("B30 down frame \(index) stray=\(stray)") }
        XCTAssertLessThanOrEqual(strays.map(abs).max() ?? .infinity, 2, "a row moved further than the finger")
        screen.watch()
        try await screen.settle(0.8)
        let ends = screen.stopWatching().compactMap(\.end)
        print("B30 end spread=\((ends.max() ?? 0) - (ends.min() ?? 0)) fromEnd=\(screen.distanceFromEnd) pinned=\(screen.vm.scrollState.isPinnedToBottom)")
        XCTAssertLessThanOrEqual((ends.max() ?? .infinity) - (ends.min() ?? 0), 1, "the end holds still")
        XCTAssertLessThanOrEqual(screen.distanceFromEnd, 20)
        XCTAssertTrue(screen.vm.scrollState.isPinnedToBottom, "Latest hides at the end")
    }
}
#endif
