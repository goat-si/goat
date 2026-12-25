#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: the screen around a bot chat changes, or the chat itself. Needs a simulator.
@MainActor
final class Build32BotScreenChangeTests: XCTestCase {
    private func show(_ model: GoatBotFullViewModel) async throws -> Build32BotChatScreen {
        let screen = try await Build32BotChatScreen(model)
        addTeardownBlock { @MainActor in screen.close() }
        return screen
    }

    private func blanks(_ frames: [Build32BotChatScreen.Frame]) -> Int { frames.count { $0.rows.isEmpty } }

    /// Review round 1, P1. The reader went up, then Show less made everything fit. The next reply has to be followed.
    func testAChatThatFitsAgainFollowsItsEnd() async throws {
        let model = await Build32BotChatScreen.conversation(0)
        model.replaceRows([
            GoatBotChatRow(id: "q", kind: .user, text: "Question", createdAt: GoatBotFullFixtures.referenceDate),
            GoatBotChatRow(id: "a", kind: .bot, text: Build30ThreadScreen.reply(3_000), createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(9)),
        ])
        model.isDetailOpen("a").wrappedValue = true
        let screen = try await show(model)
        _ = try await screen.drag(by: -40, times: 20)
        try await screen.settle(0.2)
        XCTAssertGreaterThan(screen.distanceFromEnd, 300)
        model.isDetailOpen("a").wrappedValue = false
        try await screen.settle(0.4)
        var offset = 0
        for _ in 1...20 {
            let text = Build30ThreadScreen.reply(300)
            screen.write(text, as: "live", from: offset)
            offset += text.utf16.count
            try await screen.settle(0.03)
        }
        try await screen.settle(0.3)
        XCTAssertGreaterThan(try XCTUnwrap(screen.feed).contentSize.height, 2_000)
        XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1)
    }

    /// Over many screens in a moment, more than one in each frame. No row that was laid out shows on the way.
    func testAScrollToTheTopShowsRowsAllTheWay() async throws {
        let screen = try await show(Build32BotChatScreen.conversation(45)), feed = try XCTUnwrap(screen.feed)
        let top = -feed.adjustedContentInset.top, step = (feed.contentOffset.y - top) / 20
        XCTAssertGreaterThan(step, feed.bounds.height)
        screen.watch()
        for left in (0..<20).reversed() {
            feed.contentOffset.y = top + step * CGFloat(left)
            try await screen.settle(0.017)
        }
        for _ in 0..<10 where feed.contentOffset.y > top + 1 {
            feed.contentOffset.y = top
            try await screen.settle(0.05)
        }
        let frames = screen.stopWatching()
        print("B32 to the top blanks=\(blanks(frames)) of \(frames.count) offset=\(feed.contentOffset.y) mounted=\(screen.look().mounted.count)")
        XCTAssertEqual(blanks(frames), 0)
        XCTAssertNotNil(screen.look().rows["r0"])
        XCTAssertLessThan(screen.look().mounted.count, 40, "what lies between was not laid out")
    }

    /// The keyboard and the composer take room and give it back.
    func testAShorterScreenKeepsTheEndAndTheReader() async throws {
        let screen = try await show(Build32BotChatScreen.conversation(20)), window = screen.screen.window
        for isReading in [false, true] {
            if isReading { _ = try await screen.drag(by: -50, times: 40) }
            try await screen.settle(0.3)
            let before = screen.look()
            screen.watch()
            for height: CGFloat in [520, 852] {
                window.frame.size.height = height
                try await screen.settle(0.4)
                if !isReading { XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1, "\(height)") }
            }
            screen.model.composerText = "one\ntwo\nthree\nfour"
            try await screen.settle(0.4)
            if !isReading { XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1, "a longer draft") }
            screen.model.composerText = ""
            try await screen.settle(0.4)
            let frames = screen.stopWatching()
            XCTAssertEqual(blanks(frames), 0)
            if isReading { XCTAssertLessThanOrEqual(Build32BotChatScreen.drift(of: before, in: frames), 1) }
        }
    }

    func testTurningThePhoneKeepsTheMessage() async throws {
        let screen = try await show(Build32BotChatScreen.conversation(30)), window = screen.screen.window
        window.frame.size = CGSize(width: 852, height: 393)
        try await screen.settle(0.6)
        XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1, "at the end")
        window.frame.size = CGSize(width: 393, height: 852)
        try await screen.settle(0.6)
        _ = try await screen.drag(by: -60, times: 60)
        try await screen.settle(0.3)
        let top = try screen.topRow().id
        window.frame.size = CGSize(width: 852, height: 393)
        try await screen.settle(0.6)
        XCTAssertNotNil(screen.look().rows[top], "\(top) is still on screen: \(screen.look().rows)")
    }

    /// The other chat has a row of the same ID. The reader was far up in the first one.
    func testAnotherChatOpensAtItsEnd() async throws {
        let model = await Build32BotChatScreen.conversation(30), screen = try await show(model)
        _ = try await screen.drag(by: -80, times: 60)
        try await screen.settle(0.2)
        screen.watch()
        model.chatID = "another"
        model.replaceRows((0..<60).map { index in
            GoatBotChatRow(id: index == 3 ? "r3" : "x\(index)", kind: index.isMultiple(of: 2) ? .user : .bot, text: "Other \(index)",
                           createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(Double(index) * 60))
        })
        try await screen.settle(0.6)
        let frames = screen.stopWatching()
        XCTAssertLessThanOrEqual(abs(screen.distanceFromEnd), 1)
        XCTAssertNotNil(screen.look().rows["x59"])
        XCTAssertLessThanOrEqual(blanks(frames), 1, "the chat is made anew")
    }

    /// Review round 1, P2. A day began while the chat was open, and the person comes back to it.
    func testTheDayOfAMessageFollowsTheClock() async throws {
        let now = Build24Box(GoatBotFullFixtures.referenceDate)
        let model = GoatBotFullViewModel(service: ScriptedGoatBotService(), clock: GoatBotFullFixtures.clock, now: { now.value })
        await model.start()
        await GoatBotFullTestHarness.settle(model)
        model.replaceRows([GoatBotChatRow(id: "q", kind: .user, text: "Question", createdAt: GoatBotFullFixtures.referenceDate)])
        let screen = try await show(model)
        let built = Build24Box<[String]>([])
        GoatBotFeedRowActions.onBuild = { built.value.append($0) }
        defer { GoatBotFeedRowActions.onBuild = nil }
        model.isShowingSavedMessages.toggle()
        try await screen.settle(0.3)
        XCTAssertFalse(built.value.contains("row:day:q"), "the same day: \(built.value)")
        now.value = now.value.addingTimeInterval(86_400)
        model.isShowingSavedMessages.toggle()
        try await screen.settle(0.3)
        XCTAssertTrue(built.value.contains("row:day:q"), "the next day: \(built.value)")
    }
}
#endif
