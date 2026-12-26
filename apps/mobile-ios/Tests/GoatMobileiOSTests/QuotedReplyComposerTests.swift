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

    private func thread(_ store: ComposerDraftStore? = nil) async throws -> ThreadDetailViewModel {
        let host = try await SlowNetHost()
        host.bridge.setLog([SlowNetHost.message(1, "Why does it fail?", user: true), SlowNetHost.message(2, Self.answer)])
        let screen = ThreadDetailViewModel(threadID: SlowNetHost.threadID, machineID: "env-1", client: host.client, draftStore: store)
        await screen.load()
        return screen
    }

    // MARK: Attaching

    func testABotAnswerIsQuotedWithoutTouchingTheDraft() async throws {
        let model = await bot()
        model.composerText = "Why?"
        let focus = model.composerFocusRequestRevision
        model.quoteReply(to: row("bot:row:2", .bot, Self.answer, host: "msg-7"))
        XCTAssertEqual(model.composerText, "Why?")
        let quote = try XCTUnwrap(model.composerQuote)
        XCTAssertEqual(quote.messageId, "msg-7", "the host's ID, not the row's")
        XCTAssertEqual([quote.authorLabel, quote.authorKind, quote.authorBotId], ["Mina", "bot", "main"])
        XCTAssertGreaterThan(model.composerFocusRequestRevision, focus)
        model.removeComposerQuote()
        XCTAssertNil(model.composerQuote)
        XCTAssertEqual(model.composerText, "Why?")
        try requireSharedCore()
        for mark in ["**", "](", "|", "https://"] { XCTAssertFalse(quote.excerpt.contains(mark), quote.excerpt) }
        XCTAssertTrue(quote.excerpt.hasPrefix("Fixed the login."), quote.excerpt)
    }

    func testAMessageThatHasAQuoteIsQuotedByItsOwnWords() async throws {
        let model = await bot()
        var asked = row("u", .user, "And on Friday?", host: "in-3")
        asked.quote = GoatQuotedMessage(excerpt: "Fixed the login.", messageId: "msg-7")
        model.quoteReply(to: asked)
        XCTAssertEqual(model.composerQuote?.excerpt, "And on Friday?")
        XCTAssertEqual(model.composerQuote?.authorKind, "person")
        XCTAssertNil(model.composerQuote?.authorBotId)
        try requireSharedCore()
        model.quoteReply(to: row("old", .user, "> Fixed the login.\n\nAnd on Monday?", host: "in-4"))
        XCTAssertEqual(model.composerQuote?.excerpt, "And on Monday?")
    }

    func testARowWithoutAHostIDNamesNoMessage() async {
        let model = await bot()
        model.quoteReply(to: row("bot:row:2", .bot, "Done", host: nil))
        XCTAssertNotNil(model.composerQuote)
        XCTAssertNil(model.composerQuote?.messageId)
        model.quoteReply(to: row("local-9", .user, "Just sent", host: nil))
        XCTAssertEqual(model.composerQuote?.messageId, "local-9", "a message from this phone has its request ID")
    }

    func testAThreadAnswerIsQuotedWithoutTouchingTheDraft() async throws {
        let screen = try await thread()
        screen.draftText = "Why?"
        let answer = try XCTUnwrap(screen.branchVisibleMessages.last)
        screen.quoteReply(to: answer, text: answer.body)
        XCTAssertEqual(screen.draftText, "Why?")
        XCTAssertEqual(screen.composerQuote?.messageId, "m2")
        XCTAssertEqual(screen.composerQuote?.authorKind, "agent")
        XCTAssertNotNil(screen.composerFocusRequest)
    }

    // MARK: Selected words

    func testSelectedWordsOfABotAnswerNameTheirMessage() async throws {
        let model = await bot()
        model.composerText = "Why?"
        let answer = row("bot:row:2", .bot, Self.answer, host: "msg-7")
        model.quoteReply(to: answer, selected: " Fixed the\r\nlogin.\u{1B} ")
        let quote = try XCTUnwrap(model.composerQuote)
        XCTAssertEqual(quote.messageId, "msg-7")
        XCTAssertEqual(quote.selectedText, "Fixed the\nlogin.")
        XCTAssertFalse(quote.excerpt.contains("https://"), "the excerpt is of the selected words")
        XCTAssertEqual(model.composerText, "Why?")
        XCTAssertNotNil(quote.json, "the host takes it")
        model.quoteReply(to: answer, selected: String(repeating: "가", count: 9_000))
        XCTAssertEqual(model.composerQuote?.selectedText?.unicodeScalars.count, 8_000)
        XCTAssertNotNil(model.composerQuote?.json)
    }

    func testSelectedWordsOfAThreadAnswerNameTheirMessage() async throws {
        let screen = try await thread()
        screen.draftText = "Why?"
        let answer = try XCTUnwrap(screen.branchVisibleMessages.last)
        let menu = MessageSelectionQuote(title: "Quote reply", messageID: "m2", message: answer.body, chat: ObjectIdentifier(screen)) { whole, selected in
            screen.quoteReply(to: answer, text: whole, selected: selected)
        }
        menu.quote("Fixed the login.")
        XCTAssertEqual(screen.composerQuote?.messageId, "m2")
        XCTAssertEqual(screen.composerQuote?.selectedText, "Fixed the login.")
        XCTAssertEqual(screen.draftText, "Why?")
        menu.quote("  ")
        XCTAssertNil(screen.composerQuote?.selectedText, "without a selection it is the whole message")
        XCTAssertEqual(screen.composerQuote?.messageId, "m2")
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

    func testAThreadQuoteWithoutWordsIsADraftToo() async throws {
        let screen = try await thread(store)
        let answer = try XCTUnwrap(screen.branchVisibleMessages.last)
        screen.quoteReply(to: answer, text: "Fixed the login.")
        store.flush()
        let again = try await thread(restarted())
        XCTAssertEqual(again.composerQuote, screen.composerQuote)
        XCTAssertEqual(again.draftText, "")
        again.removeComposerQuote()
        let last = try await thread(restarted())
        XCTAssertNil(last.composerQuote, "the closed quote does not come back")
    }

    func testADraftFromBeforeQuotesStillOpens() throws {
        let old = #"{"text":"Half a thought","attachments":[],"updatedAt":0}"#
        let record = try JSONDecoder().decode(ComposerDraftRecord.self, from: Data(old.utf8))
        XCTAssertEqual(record.text, "Half a thought")
        XCTAssertNil(record.quote)
    }

    // MARK: After Send

    func testSendTakesTheQuoteAndEditPutsItBack() async throws {
        let folder = file.deletingLastPathComponent().appendingPathComponent("outbox")
        let model = Build24BotsTests().model(Build23BotCalls(), isConnected: false, outbox: GoatBotOutbox(folder: folder))
        let quote = GoatQuotedMessage(excerpt: "Fixed the login.", messageId: "msg-7", authorLabel: "Helper", authorKind: "bot")
        model.composerQuote = quote
        model.composerText = "Why?"
        model.send()
        XCTAssertNil(model.composerQuote)
        let sent = try XCTUnwrap(model.rows.last { $0.kind == .user })
        XCTAssertEqual(sent.quote, quote)
        XCTAssertEqual(sent.plainText, "Why?")
        // A new run of the app reads the message from disk.
        let entry = try XCTUnwrap(GoatBotOutbox(folder: folder).entries(environmentID: "env-1", chatID: "chat").first)
        XCTAssertEqual(entry.record.quotedMessage, quote)
        model.edit(rowID: sent.id)
        XCTAssertEqual(model.composerText, "Why?")
        XCTAssertEqual(model.composerQuote, quote)
    }

    func testACommandGoesWithoutAQuote() async throws {
        let screen = try await thread()
        screen.composerQuote = GoatQuotedMessage(excerpt: "Fixed the login.")
        XCTAssertNil(screen.outgoingQuote(with: "/compact now"))
        XCTAssertNotNil(screen.outgoingQuote(with: "Why?"))
        let folder = file.deletingLastPathComponent().appendingPathComponent("outbox")
        let model = Build24BotsTests().model(Build23BotCalls(), isConnected: false, outbox: GoatBotOutbox(folder: folder))
        _ = model.enqueueMessage("/status", attachments: [], quote: GoatQuotedMessage(excerpt: "Fixed the login."))
        XCTAssertNil(try XCTUnwrap(GoatBotOutbox(folder: folder).entries(environmentID: "env-1", chatID: "chat").first).record.quotedMessage)
    }

    // MARK: Showing the original

    func testATapFindsTheOriginalByItsHostIDOrShowsTheStoredWords() async throws {
        let screen = try await thread()
        let original = try XCTUnwrap(screen.branchVisibleMessages.last)
        screen.openQuote(GoatQuotedMessage(excerpt: "Fixed", messageId: "m2"))
        XCTAssertEqual(screen.quoteReveal.target?.rowID, original.id)
        XCTAssertEqual(screen.quoteReveal.tintedRowID, original.id)
        XCTAssertNil(screen.quoteReveal.stored)
        for quote in [
            GoatQuotedMessage(excerpt: "Gone", messageId: "m99"), GoatQuotedMessage(excerpt: "No name"),
            GoatQuotedMessage(excerpt: "Other thread", messageId: "m2", sourceThreadId: "thr-9"),
            GoatQuotedMessage(excerpt: "Other machine", messageId: "m2", sourceThreadId: "thr-1", sourceMachineId: "node-9"),
        ] {
            screen.quoteReveal.reset()
            screen.openQuote(quote)
            XCTAssertNil(screen.quoteReveal.target, quote.excerpt)
            XCTAssertEqual(screen.quoteReveal.stored, quote)
        }
        screen.quoteReveal.reset()
        screen.openQuote(GoatQuotedMessage(excerpt: "Fixed", messageId: "m2", sourceThreadId: "thr-1"))
        XCTAssertNotNil(screen.quoteReveal.target, "its own thread, named")
    }
}
