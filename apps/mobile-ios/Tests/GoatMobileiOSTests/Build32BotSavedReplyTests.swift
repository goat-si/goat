import XCTest
@testable import GoatMobileiOSCore

/// Build 32: which row is the saved form of a reply that was written here.
@MainActor
final class Build32BotSavedReplyTests: XCTestCase {
    private func row(_ id: String, _ text: String, _ kind: GoatBotChatRowKind = .bot, isStreaming: Bool = false) -> GoatBotChatRow {
        GoatBotChatRow(id: id, kind: kind, text: text, createdAt: Date(timeIntervalSince1970: 0), isStreaming: isStreaming)
    }

    func testAReplyIsFoundUnderItsNewID() {
        let ask = row("q", "Q", .user)
        XCTAssertEqual(GoatBotFullViewModel.savedReplies(from: [ask, row("live", "Done. ")], to: [ask, row("a", "Done.")]), ["live": "a"])
        XCTAssertEqual(GoatBotFullViewModel.savedReplies(from: [ask, row("live", "Do", isStreaming: true)], to: [ask, row("a", "Done.")]), ["live": "a"])
        XCTAssertEqual(GoatBotFullViewModel.savedReplies(from: [ask, row("live", "Do")], to: [ask, row("a", "Done.")]), [:], "an ended reply has all its words")
        XCTAssertEqual(GoatBotFullViewModel.savedReplies(from: [row("a", "Done."), row("live", "Done.")], to: [row("a", "Done.")]), [:], "an earlier answer")
        XCTAssertEqual(GoatBotFullViewModel.savedReplies(from: [ask, row("live", "Done.")], to: [ask, row("live", "Done.")]), [:])
        XCTAssertEqual(GoatBotFullViewModel.savedReplies(from: [row("live", "", isStreaming: true)], to: [row("a", "Done.")]), [:], "no words yet")
    }

    func testAnOpenedReplyStaysOpenUnderItsNewID() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.replaceRows([row("live", "Done.")])
        model.isDetailOpen("live").wrappedValue = true
        model.replaceRows([row("a", "Done.")])
        XCTAssertTrue(model.isDetailOpen("a").wrappedValue)
        XCTAssertFalse(model.isDetailOpen("live").wrappedValue)
    }
}
