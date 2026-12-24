#if canImport(UIKit)
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: a row of a bot chat is built again only when something it shows has changed. Needs a simulator.
@MainActor
final class Build32BotRowBuildTests: XCTestCase {
    private var built: [String: Int] = [:]

    private func show() async throws -> Build32BotChatScreen {
        let screen = try await Build32BotChatScreen(Build32BotChatScreen.conversation(45))
        GoatBotFeedRowActions.onBuild = { [weak self] in self?.built[$0, default: 0] += 1 }
        addTeardownBlock { @MainActor in
            GoatBotFeedRowActions.onBuild = nil
            screen.close()
        }
        return screen
    }

    func testRowsThatComeInLeaveTheOthersAlone() async throws {
        let screen = try await show()
        let there = screen.look().mounted
        built = [:]
        _ = try await screen.drag(by: -120, times: 90)
        func isThere(_ key: String) -> Bool { there.contains(String(key.drop { $0 != ":" }.dropFirst())) }
        let again = built.filter { isThere($0.key) }, twice = built.filter { !isThere($0.key) && $0.value > 1 }
        print("B32 built new=\(built.count - again.count) again=\(again) twice=\(twice)")
        XCTAssertGreaterThan(built.count, 2, "tall rows came in")
        XCTAssertEqual(again, [:])
        XCTAssertEqual(twice, [:])
    }

    func testAReplyThatIsWrittenLeavesTheOthersAlone() async throws {
        let screen = try await show()
        // One that was not delivered reads more of the chat than the others.
        screen.model.apply(.insertRow(GoatBotChatRow(
            id: "local-1", kind: .user, text: "Lost", createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(80_000),
            delivery: .failed(rejection: nil, reason: nil)
        )))
        let first = Build30ThreadScreen.reply(600)
        screen.write(first, as: "live")
        try await screen.settle(0.6)
        built = [:]
        var offset = first.utf16.count
        for _ in 1...20 {
            let text = Build30ThreadScreen.reply(150)
            screen.write(text, as: "live", from: offset)
            offset += text.utf16.count
            try await screen.settle(0.03)
        }
        print("B32 built while writing \(built)")
        XCTAssertGreaterThan(built["text:live"] ?? 0, 10)
        XCTAssertEqual(built.filter { !$0.key.hasSuffix(":live") }, [:], "the row and the words in it")
    }

    /// The screen holds what the rows tell it, and must not hold itself through that.
    func testAClosedChatIsGivenBack() async throws {
        let screen = try await Build32BotChatScreen(Build32BotChatScreen.conversation(6))
        weak var keeper = Build30StreamingFeedTests.all(GoatBotFeedLayoutProbeView.self, in: screen.screen.window).first?.keeper
        XCTAssertNotNil(keeper)
        screen.close()
        for _ in 0..<40 where keeper != nil { try await screen.settle(0.05) }
        XCTAssertNil(keeper)
    }

    /// What a row reads of the chat still reaches it.
    func testARowFollowsWhatItShows() async throws {
        let screen = try await show()
        let id = "r89", feed = try XCTUnwrap(screen.feed)
        func height() throws -> CGFloat { try XCTUnwrap(Build30StreamingFeedTests.mounted(in: feed)[id]).height }
        let open = try height()
        screen.model.isDetailOpen(id).wrappedValue = false
        try await screen.settle(0.3)
        XCTAssertLessThan(try height(), open - 500, "Show less")
        let folded = try height()
        screen.edit("r88", adding: String(repeating: " and more words", count: 40))
        try await screen.settle(0.3)
        XCTAssertGreaterThan(try XCTUnwrap(Build30StreamingFeedTests.mounted(in: feed)["r88"]).height, 100)
        XCTAssertEqual(try height(), folded, accuracy: 1)
    }
}
#endif
