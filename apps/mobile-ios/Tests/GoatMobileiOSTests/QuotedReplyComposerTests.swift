import XCTest
@testable import GoatMobileiOSCore

/// Quoting a message sets the quote of the message box and leaves the words in it alone. The quote is part of the draft.
@MainActor
final class QuotedReplyComposerTests: XCTestCase {
    private var file: URL!
    private var store: ComposerDraftStore!

    override func setUp() async throws {
        file = FileManager.default.temporaryDirectory.appendingPathComponent("quotes-\(UUID().uuidString)/drafts.json")
        store = restarted()
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
    }

    private func restarted() -> ComposerDraftStore {
        ComposerDraftStore(fileURL: file, scheduler: { _, work in work() }, notificationCenter: NotificationCenter())
    }

    static let answer = "**Fixed** the [login](https://example.invalid/a).\n\n| Step | State |\n| --- | --- |\n| 1 | done |"

    private func bot(_ store: ComposerDraftStore? = nil, chat: String = "thr_main") async -> GoatBotFullViewModel {
        let bot = GoatBotFullBot(
            id: "env::main", name: "Mina", machineName: "Studio", machineID: "env", isConnected: true,
            chats: [GoatBotChat(id: "thr_main", title: "Mina"), GoatBotChat(id: "thr_two", title: "Second")], chatTabsSupported: true, isMain: true
        )
        let model = GoatBotFullViewModel(
            service: ScriptedGoatBotService(bots: [bot]), clock: GoatBotFullFixtures.clock, now: { GoatBotFullFixtures.referenceDate }
        )
        model.draftStore = store ?? self.store
        await model.start()
        await GoatBotFullTestHarness.settle(model)
        return model
    }

    private func row(_ id: String, _ kind: GoatBotChatRowKind, _ text: String, host: String?) -> GoatBotChatRow {
        var row = GoatBotChatRow(id: id, kind: kind, text: text, createdAt: GoatBotFullFixtures.referenceDate)
        row.hostMessageID = host
        return row
    }

    // MARK: Drafts

    func testABotQuoteSurvivesARestartAndAChatSwitch() async throws {
        let model = await bot()
        model.composerText = "Why?"
        model.quoteReply(to: row("r", .bot, "Fixed the login.", host: "msg-7"))
        let quote = try XCTUnwrap(model.composerQuote)
        model.selectChat("thr_two")
        XCTAssertNil(model.composerQuote, "the other chat has its own draft")
        model.selectChat("thr_main")
        XCTAssertEqual(model.composerQuote, quote)
        store.flush()
        let again = await bot(restarted())
        XCTAssertEqual(again.composerQuote, quote)
        XCTAssertEqual(again.composerText, "Why?")
    }

    func testADraftFromBeforeQuotesStillOpens() throws {
        let old = #"{"text":"Half a thought","attachments":[],"updatedAt":0}"#
        let record = try JSONDecoder().decode(ComposerDraftRecord.self, from: Data(old.utf8))
        XCTAssertEqual(record.text, "Half a thought")
        XCTAssertNil(record.quote)
    }
}
