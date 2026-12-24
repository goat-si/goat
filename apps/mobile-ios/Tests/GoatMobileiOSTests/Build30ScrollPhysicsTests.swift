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

    /// The reader is inside a running turn when it ends and folds up. They stay at that turn.
    func testARunThatEndsAndFoldsLeavesTheReaderAtIt() async throws {
        for turns in [0, 20] {
            let screen = try await Build30ThreadScreen(turns == 0 ? [SlowNetHost.message(1, "첫 질문", user: true)] : Build30ThreadScreen.conversation(turns))
            screen.add("run.started", run: "live")
            screen.add("item.completed", run: "live", item: ["id": "ask", "type": "user_message", "messageId": "ask", "text": "계속해 줘"])
            for step in 1...24 {
                screen.add("item.completed", run: "live", item: [
                    "id": "note\(step)", "type": "reasoning", "text": Build30ThreadScreen.reply(200), "summary": Build30ThreadScreen.reply(200),
                ])
                screen.add("item.completed", run: "live", item: [
                    "id": "call\(step)", "type": "command_execution", "command": "echo \(step)", "status": "completed", "aggregatedOutput": "ok", "exitCode": 0,
                ])
                screen.add("item.completed", run: "live", item: [
                    "id": "say\(step)", "type": "assistant_message", "messageId": "say\(step)", "text": "\(step)번째 단계를 확인했습니다.",
                ])
            }
            await screen.refresh()
            try await screen.settle(0.8)
            if turns > 0 { _ = try await screen.drag(by: -30, times: 25) } else { _ = try await screen.drag(by: -30, times: 12) }
            try await screen.settle(0.3)
            let feed = try XCTUnwrap(screen.feed), before = screen.look()
            screen.add("item.completed", run: "live", item: [
                "id": "answer", "type": "assistant_message", "messageId": "answer", "text": Build30ThreadScreen.reply(900),
            ])
            screen.add("run.finished", run: "live", extra: ["outcome": "completed", "at": "2026-12-24T01:09:00Z"])
            await screen.refresh()
            screen.vm.feedState.toggleRunFold("live")
            try await screen.settle(0.6)
            screen.vm.feedState.toggleRunFold("live")
            try await screen.settle(0.8)
            let after = screen.look()
            print("B30 fold \(turns) before=\(before.rows.keys.sorted()) after=\(after.rows.keys.sorted()) offset=\(feed.contentOffset.y) height=\(feed.contentSize.height)")
            XCTAssertTrue(after.rows.keys.contains { $0 == "ask" || $0 == "answer" || $0.hasPrefix("run-fold") }, "\(turns): \(after.rows.keys.sorted())")
            XCTAssertGreaterThanOrEqual(feed.contentOffset.y, -feed.adjustedContentInset.top - 1)
            XCTAssertGreaterThanOrEqual(screen.distanceFromEnd, -1)
            screen.close()
        }
    }

    /// The reader is at the tool rows of a turn when it ends, and a queued message starts the next one at once.
    func testTheNextTurnLeavesAReaderOfToolRowsWhereTheyAre() async throws {
        let screen = try await show(8)
        screen.add("run.started", run: "live")
        screen.add("item.completed", run: "live", item: ["id": "ask", "type": "user_message", "messageId": "ask", "text": "계속해 줘"])
        for step in 1...60 {
            screen.add("item.completed", run: "live", item: [
                "id": "call\(step)", "type": "command_execution", "command": "echo \(step)", "status": "completed", "aggregatedOutput": "ok", "exitCode": 0,
            ])
            screen.add("item.completed", run: "live", item: [
                "id": "say\(step)", "type": "assistant_message", "messageId": "say\(step)", "text": "\(step)번째 단계를 확인했습니다.",
            ])
        }
        await screen.refresh()
        try await screen.settle(0.8)
        _ = try await screen.drag(by: -30, times: 35)
        try await screen.settle(0.2)
        screen.add("item.completed", run: "live", item: [
            "id": "answer", "type": "assistant_message", "messageId": "answer", "text": Build30ThreadScreen.reply(4_000),
        ])
        screen.add("run.finished", run: "live", extra: ["outcome": "completed", "at": "2026-12-24T01:09:00Z"])
        await screen.refresh()
        try await screen.settle(0.4)
        let folded = screen.look()
        screen.add("run.started", run: "next")
        screen.add("item.completed", run: "next", item: ["id": "queued", "type": "user_message", "messageId": "queued", "text": "이어서 해 줘"])
        await screen.refresh()
        try await screen.settle(0.6)
        let after = screen.look()
        let moves = folded.rows.compactMap { row, top in after.rows[row].map { abs($0 - top) } }
        print("B30 next turn folded=\(folded.rows) after=\(after.rows)")
        XCTAssertLessThanOrEqual(try XCTUnwrap(moves.min(), "nothing the reader saw is left"), 2)
        XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom)
    }

    /// A long reply is read while it streams, and is saved under its own ID. The second time the next reply starts first.
    func testAReplyThatIsSavedKeepsItsReader() async throws {
        for startsNext in [false, true] {
            let screen = try await show(8), text = Build30ThreadScreen.reply(6_000), units = text.utf16.count
            screen.add("run.started", run: "live")
            screen.add("item.completed", run: "live", item: ["id": "ask", "type": "user_message", "messageId": "ask", "text": "계속해 줘"])
            await screen.refresh()
            screen.vm.applyStreamingDelta(text, offsetUTF16: 0, itemID: "a1")
            try await screen.settle(0.6)
            _ = try await screen.drag(by: -60, times: 50)
            try await screen.settle(0.3)
            let before = try XCTUnwrap(screen.look().rows["streaming-tail"])
            XCTAssertLessThan(before, -1_000, "in the middle of \(units) letters")
            if startsNext {
                screen.vm.applyStreamingDelta("다음 답변", offsetUTF16: 0, itemID: "a2")
                try await screen.settle(0.2)
            }
            screen.add("item.completed", run: "live", item: ["id": "a1", "type": "assistant_message", "messageId": "a1", "text": text])
            if !startsNext { screen.vm.finalizeStreamingTail() }
            await screen.refresh()
            try await screen.settle(0.5)
            print("B30 saved next=\(startsNext) before=\(before) after=\(screen.look().rows)")
            XCTAssertEqual(try XCTUnwrap(screen.look().rows["a1"], "\(startsNext)"), before, accuracy: 60, "\(startsNext)")
            XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom)
            screen.close()
        }
    }

    /// A finger rests on the feed at its end while the reply grows. Growth is no scroll, so the feed still follows.
    func testAReplyThatGrowsUnderTheFingerIsStillFollowed() async throws {
        let screen = try await show()
        let feed = try XCTUnwrap(screen.feed)
        feed.delegate?.scrollViewWillBeginDragging?(feed)
        try await screen.settle(0.1)
        let text = Build30ThreadScreen.reply(3_000)
        screen.vm.applyStreamingDelta(String(text.prefix(400)), offsetUTF16: 0, itemID: "reply")
        try await screen.settle(0.3)
        XCTAssertGreaterThan(screen.distanceFromEnd, 48, "nothing moves under the finger")
        feed.delegate?.scrollViewDidEndDragging?(feed, willDecelerate: false)
        try await screen.settle(0.4)
        XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1)
        XCTAssertTrue(screen.vm.scrollState.isPinnedToBottom)
        screen.vm.applyStreamingDelta(String(text.dropFirst(400)), offsetUTF16: 400, itemID: "reply")
        try await screen.settle(0.3)
        XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1, "and goes on following")
    }

    /// Find goes to a message far above that was never laid out.
    func testAJumpToAFarMessageShowsIt() async throws {
        let screen = try await show(45), keeper = try XCTUnwrap(screen.keeper)
        screen.vm.markFindReveal()
        try await screen.settle(0.1)
        keeper.show("m8", at: .bottom)
        try await screen.settle(0.5)
        XCTAssertNotNil(screen.look().rows["m8"], "\(screen.look().rows)")
        XCTAssertFalse(screen.vm.scrollState.isPinnedToBottom)
        screen.vm.markJumpedToBottom()
        try await screen.settle(0.5)
        XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1, "Latest")
    }

    /// A jump to a message the feed does not show moves nothing, and holds no later row back. No finger is on the feed (VoiceOver).
    func testAJumpToAMissingRowLeavesNoBlankFeed() async throws {
        let screen = try await show(45)
        let feed = try XCTUnwrap(screen.feed), keeper = try XCTUnwrap(screen.keeper)
        let start = feed.contentOffset.y
        keeper.show("no-such-row", at: .bottom)
        try await screen.settle(0.3)
        XCTAssertEqual(feed.contentOffset.y, start, accuracy: 1)
        for _ in 1...12 {
            feed.contentOffset.y -= 600
            try await screen.settle(0.05)
        }
        try await screen.settle(0.3)
        XCTAssertFalse(screen.look().rows.isEmpty)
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
