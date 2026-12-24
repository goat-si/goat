#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: a bot chat scrolls by what the finger moved, and nothing else moves it. Needs a simulator.
@MainActor
final class Build32BotScrollTests: XCTestCase {
    private func show(_ turns: Int = 45) async throws -> Build32BotChatScreen {
        let screen = try await Build32BotChatScreen(Build32BotChatScreen.conversation(turns))
        addTeardownBlock { @MainActor in screen.close() }
        return screen
    }

    // MARK: Scrolling

    func testScrollingUpMovesTheRowsByWhatTheFingerMoved() async throws {
        let screen = try await show()
        XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 48, "it opens at its end")
        screen.watch()
        let strays = try await screen.drag(by: -40, times: 400)
        let blanks = screen.stopWatching().count { $0.rows.isEmpty }
        let far = strays.enumerated().filter { abs($0.element) > 2 }.map { "frame \($0.offset): \(Int($0.element))" }
        print("B32 up strays=\(far.count) \(far.prefix(8)) blanks=\(blanks)")
        XCTAssertEqual(far.prefix(6), [], "a row moved further than the finger")
        XCTAssertEqual(blanks, 0)
    }

    /// Flings from the end to the first message with a rest after each, and back. Tall replies come and go on the way.
    func testFlingsThroughTallRepliesNeverJump() async throws {
        let screen = try await show()
        var moved: [String] = [], rests: [String] = [], blanks = 0
        func fling(_ step: CGFloat, _ name: String, _ hand: GoatBotFeedOffsetKeeper.Hand?) async throws {
            screen.watch()
            for (frame, stray) in try await screen.drag(by: step, times: 25, hand: hand).enumerated() where abs(stray) > 2 {
                moved.append("\(name) frame \(frame): \(Int(stray))")
            }
            blanks += screen.stopWatching().count { $0.rows.isEmpty }
            let before = screen.look()
            screen.watch()
            try await screen.settle(0.45)
            let frames = screen.stopWatching()
            blanks += frames.count { $0.rows.isEmpty }
            let drift = Build32BotChatScreen.drift(of: before, in: frames)
            if drift > 0.5 { rests.append("\(name): \(Int(drift))") }
        }
        for round in 1...12 { try await fling(-150, "up \(round)", [.finger, .fling, nil][round % 3]) }
        for round in 1...40 where screen.distanceFromEnd > 1 { try await fling(150, "down \(round)", [.finger, .fling, nil][round % 3]) }
        print("B32 flings moved=\(moved.count) \(moved.prefix(6)) rests=\(rests.count) \(rests.prefix(6)) blanks=\(blanks) fromEnd=\(screen.distanceFromEnd)")
        XCTAssertEqual(moved.prefix(6), [], "rows moved by something else than the finger")
        XCTAssertEqual(rests.prefix(6), [], "the chat moved after the finger was gone")
        XCTAssertEqual(blanks, 0)
        XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1)
    }

    /// Nothing runs. The reader drags up a little or a lot, lets go and reads on.
    func testAnIdleChatStaysWhereTheFingerLeftIt() async throws {
        let screen = try await show()
        for distance in [1, 10, 60] {
            _ = try await screen.drag(by: -30, times: distance)
            let left = screen.look()
            screen.watch()
            try await screen.settle(0.8)
            let drift = Build32BotChatScreen.drift(of: left, in: screen.stopWatching())
            print("B32 idle \(distance) drift=\(drift)")
            XCTAssertLessThanOrEqual(drift, 0.5, "\(distance)")
        }
    }

    /// VoiceOver brings the message it reads to the screen, and no finger and no phase tells of it.
    func testAMoveWithoutAFingerIsTheReadersToo() async throws {
        let screen = try await show(), feed = try XCTUnwrap(screen.feed)
        feed.contentOffset.y -= 200
        let left = screen.look()
        screen.write(Build30ThreadScreen.reply(900), as: "live")
        screen.watch()
        try await screen.settle(0.5)
        XCTAssertLessThanOrEqual(Build32BotChatScreen.drift(of: left, in: screen.stopWatching()), 0.5)
        feed.contentOffset.y += screen.distanceFromEnd
        try await screen.settle(0.2)
        screen.write(Build30ThreadScreen.reply(900), as: "live", from: try XCTUnwrap(screen.model.rows.last).text.utf16.count)
        try await screen.settle(0.5)
        XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1, "back at the end it follows")
    }

    /// Rows are built a few at a time, and none goes away while the chat moves.
    func testAFlingBuildsFewRowsInOneFrame() async throws {
        let model = await Build32BotChatScreen.conversation(0)
        model.replaceRows((0..<240).map { index in
            GoatBotChatRow(id: "r\(index)", kind: index.isMultiple(of: 2) ? .user : .bot, text: "Short \(index)",
                           createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(Double(index) * 60))
        })
        let screen = try await Build32BotChatScreen(model)
        defer { screen.close() }
        screen.watch()
        let strays = try await screen.drag(by: -60, times: 90)
        let frames = screen.stopWatching()
        let steps = zip(frames, frames.dropFirst())
        let most = steps.map { $1.mounted.subtracting($0.mounted).count }.max() ?? 0
        let gone = steps.map { $0.mounted.subtracting($1.mounted).count }.max() ?? 0
        print("B32 mounted most=\(most) gone=\(gone) strays=\(strays.map(abs).max() ?? 0)")
        XCTAssertGreaterThan(frames.count, 60)
        XCTAssertGreaterThan(most, 0, "rows came in")
        // Two steps can fall between two looks.
        XCTAssertLessThanOrEqual(most, 12)
        XCTAssertEqual(gone, 0, "they wait until the chat rests")
        XCTAssertLessThanOrEqual(strays.map(abs).max() ?? .infinity, 2)
        let mounted = screen.look().mounted.count
        try await screen.settle(1)
        XCTAssertLessThan(screen.look().mounted.count, mounted, "then they go")
    }

    // MARK: A reply that is written

    /// The reader is far above, in a tall reply, or inside the reply that is written. Older messages change meanwhile.
    func testAReaderStaysWhileTheReplyGrowsAndOlderMessagesChange() async throws {
        for distance: CGFloat in [120, 1_500, 9_000] {
            let screen = try await show()
            let first = Build30ThreadScreen.reply(5_000)
            screen.write(first, as: "live")
            try await screen.settle(0.5)
            _ = try await screen.drag(by: -30, times: Int(distance / 30))
            try await screen.settle(0.3)
            let before = screen.look()
            screen.watch()
            var offset = first.utf16.count
            for piece in 1...60 {
                let text = Build30ThreadScreen.reply(450)
                screen.write(text, as: "live", from: offset)
                offset += text.utf16.count
                if piece.isMultiple(of: 6) { screen.edit("r\(89 - piece / 6 * 7)", adding: String(repeating: " Edited later.", count: 20)) }
                try await screen.settle(0.02)
            }
            try await screen.settle(0.3)
            let frames = screen.stopWatching(), drift = Build32BotChatScreen.drift(of: before, in: frames)
            print("B32 reading \(distance) drift=\(drift) frames=\(frames.count) letters=\(offset)")
            XCTAssertGreaterThan(offset, 32_000)
            XCTAssertLessThanOrEqual(drift, 0.5, "\(distance) pt up")
            XCTAssertEqual(frames.count { $0.rows.isEmpty }, 0, "\(distance) pt up: blank frames")
            screen.close()
        }
    }

    /// At the end, every frame shows the reply, and the chat is at its end whenever the reply has been laid out.
    func testALongReplyIsFollowedWithoutABlankFrame() async throws {
        let screen = try await show()
        let text = Build30ThreadScreen.reply(32_000), units = Array(text.utf16)
        screen.write(String(decoding: units[..<400], as: UTF16.self), as: "live")
        try await screen.settle(0.2)
        screen.watch()
        var far = 0
        for offset in stride(from: 400, to: units.count, by: 400) {
            screen.write(String(decoding: units[offset..<min(units.count, offset + 400)], as: UTF16.self), as: "live", from: offset)
            try await screen.settle(0.012)
            screen.screen.window.layoutIfNeeded()
            if screen.distanceFromEnd > 48 { far += 1 }
        }
        screen.model.apply(.finishRow(rowID: "live"))
        try await screen.settle(0.4)
        let frames = screen.stopWatching()
        print("B32 follow far=\(far) blanks=\(frames.count { $0.rows.isEmpty }) of \(frames.count)")
        XCTAssertEqual(far, 0)
        XCTAssertEqual(frames.count { $0.rows.isEmpty }, 0)
        XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1)
    }

    /// VoiceOver reads the whole screen while a tall reply is written. A lazy stack could be laid out without an end then.
    func testReadingTheScreenWhileAReplyIsWrittenEnds() async throws {
        let screen = try await show(12)
        let first = Build30ThreadScreen.reply(9_000)
        screen.write(first, as: "live")
        try await screen.settle(0.3)
        var offset = first.utf16.count, slowest: Duration = .zero
        for round in 1...12 {
            if round == 6 { _ = try await screen.drag(by: -60, times: 20) }
            let text = Build30ThreadScreen.reply(600)
            screen.write(text, as: "live", from: offset)
            offset += text.utf16.count
            let began = ContinuousClock.now
            XCTAssertGreaterThan(screen.screen.elements.count, 3)
            screen.screen.window.layoutIfNeeded()
            slowest = max(slowest, began.duration(to: .now))
            try await screen.settle(0.02)
        }
        print("B32 reading aloud slowest=\(slowest)")
        XCTAssertLessThan(slowest, .seconds(3))
        XCTAssertFalse(screen.look().rows.isEmpty)
    }

    /// The reader is in the middle of a long reply when its last word comes. It used to fold under them.
    func testAReplyThatEndsUnderItsReaderStaysOpen() async throws {
        let screen = try await show(12)
        screen.write(Build30ThreadScreen.reply(9_000), as: "live")
        try await screen.settle(0.4)
        _ = try await screen.drag(by: -60, times: 30)
        try await screen.settle(0.3)
        let before = screen.look()
        XCTAssertEqual(try screen.topRow().id, "live")
        screen.watch()
        screen.model.apply(.finishRow(rowID: "live"))
        try await screen.settle(0.4)
        let drift = Build32BotChatScreen.drift(of: before, in: screen.stopWatching())
        print("B32 finished drift=\(drift)")
        XCTAssertLessThanOrEqual(drift, 0.5)
    }

    /// The same, and the page brings the reply under another ID: at once, or after it ended here.
    func testAReplySavedUnderAnotherIDStaysUnderItsReader() async throws {
        for endsFirst in [false, true] {
            let screen = try await show(12), text = Build30ThreadScreen.reply(9_000)
            screen.write(text, as: "live")
            try await screen.settle(0.4)
            _ = try await screen.drag(by: -60, times: 30)
            try await screen.settle(0.3)
            let before = try XCTUnwrap(screen.look().rows["live"])
            if endsFirst {
                screen.model.apply(.finishRow(rowID: "live"))
                try await screen.settle(0.2)
            }
            screen.model.replaceRows(screen.model.rows.map { row in
                row.id == "live" ? GoatBotChatRow(id: "saved", kind: .bot, text: text, createdAt: row.createdAt) : row
            })
            try await screen.settle(0.4)
            let after = try XCTUnwrap(screen.look().rows["saved"], "\(endsFirst): \(screen.look().rows)")
            print("B32 saved ended=\(endsFirst) before=\(before) after=\(after)")
            XCTAssertEqual(after, before, accuracy: 60, "Show less takes a line")
            screen.close()
        }
    }

    // MARK: Older messages

    private func pagedChat(turns: Int) async throws -> (screen: Build32BotChatScreen, calls: Build31PagedCalls) {
        let host = Build31BotHost()
        host.addTurns(1...turns, tools: 3)
        let calls = Build31PagedCalls(client: try await host.connect(), host: host)
        let model = Build31BotHost.model(calls)
        await model.loadChat(generation: model.generation)
        let screen = try await Build32BotChatScreen(model)
        addTeardownBlock { @MainActor in screen.close() }
        for _ in 0..<200 where model.rows.count <= 20 { try await screen.settle(0.05) }
        return (screen, calls)
    }

    /// Each display frame is looked at while a page arrives, with and without a finger on the chat.
    func testAnOlderPageMovesNothingInAnyFrame() async throws {
        for finger in [false, true] {
            let (screen, calls) = try await pagedChat(turns: 45)
            let feed = try XCTUnwrap(screen.feed)
            for page in 1...2 {
                _ = try await screen.drag(by: -60, times: 400) { feed.contentOffset.y <= 1 - feed.adjustedContentInset.top }
                for _ in 0..<100 where await calls.waiting == 0 { try await screen.settle(0.05) }
                if finger {
                    screen.keeper?.handForTesting = .finger
                    feed.delegate?.scrollViewWillBeginDragging?(feed)
                }
                try await screen.settle(0.2)
                let before = screen.look(), count = screen.model.rows.count
                screen.watch()
                await calls.release()
                for _ in 0..<200 where screen.model.rows.count == count { try await screen.settle(0.02) }
                try await screen.settle(0.4)
                let drift = Build32BotChatScreen.drift(of: before, in: screen.stopWatching())
                print("B32 page \(page) finger=\(finger) rows=\(count)->\(screen.model.rows.count) drift=\(drift)")
                XCTAssertGreaterThan(screen.model.rows.count, count)
                XCTAssertLessThanOrEqual(drift, 0.5, "page \(page), finger \(finger)")
                screen.keeper?.handForTesting = nil
                if finger { feed.delegate?.scrollViewDidEndDragging?(feed, willDecelerate: false) }
                try await screen.settle(0.5)
            }
            screen.close()
        }
    }

    /// The finger goes on while page after page arrives, up to the first message.
    func testAFingerReachesTheFirstMessageWithoutAJump() async throws {
        let (screen, calls) = try await pagedChat(turns: 60)
        await calls.open()
        let model = screen.model
        // The last page is there a moment before its rows are laid out, so the top alone does not say that this is the first message.
        let strays = try await screen.drag(by: -50, times: 1_500) {
            !model.hasOlderHistory && screen.feed.map { $0.contentOffset.y <= 1 - $0.adjustedContentInset.top } ?? true
                && model.rows.first.map { screen.look().rows[$0.id] != nil } ?? false
        }
        let far = strays.enumerated().filter { abs($0.element) > 2 }.map { "frame \($0.offset): \(Int($0.element))" }
        print("B32 to the first message frames=\(strays.count) strays=\(far.count) \(far.prefix(6))")
        XCTAssertEqual(far.prefix(6), [])
        XCTAssertEqual(model.rows.map(\.text).filter { $0.hasPrefix("Q") }, (1...60).map { "Q\($0)" }, "each question once, in order")
        XCTAssertNotNil(screen.look().rows[try XCTUnwrap(model.rows.first?.id)])
    }
}
#endif
