import XCTest
@testable import GoatMobileiOSCore

/// What the rows know from the host's log: the ID a quote names them by, and the quote of a message.
@MainActor
final class QuotedReplyLogTests: XCTestCase {
    private static let at = "2026-12-22T01:00:00Z"
    private static let quoted: [String: Any] = ["excerpt": "Fixed the login.", "messageId": "msg-7", "authorLabel": "GOAT", "authorKind": "agent"]

    private static func input(_ seq: Int, _ text: String, _ extra: [String: Any] = [:]) -> [String: Any] {
        ["v": 1, "seq": seq, "type": "input.accepted", "at": at, "inputId": "in-\(seq)", "from": ["kind": "user"], "text": text, "startsRun": true]
            .merging(extra) { _, new in new }
    }
    private static func item(_ seq: Int, _ body: [String: Any]) -> [String: Any] {
        ["v": 1, "seq": seq, "type": "item.completed", "at": at, "runId": "r1", "item": body]
    }
    private static let started: [String: Any] = ["v": 1, "seq": 2, "type": "run.started", "at": at, "runId": "r1", "inputIds": ["in-1"]]

    private func thread(_ lines: [[String: Any]]) -> [ThreadMessageItem] {
        LiveGoatCoreClientProjections.projectThreadPage(json: SlowNetHost.page(lines), activeMarkdownOverride: nil).messages
    }

    private func feed(_ lines: [[String: Any]]) -> [ThreadMessageItem] {
        (Build25ConversationFeedTests.feed(lines)?.entries ?? []).compactMap { if case .message(let message) = $0 { message.item } else { nil } }
    }

    private func bot(_ lines: [[String: Any]]) -> [GoatBotChatRow] {
        GoatBotPageProjection.project(
            pageJSON: LiveGoatCoreClientProjections.encodeJSON(["lines": lines]), activeMarkdownOverride: nil,
            botID: "env-mac::goat", chatID: "chat", canOperate: true
        ).rows
    }

    // MARK: IDs

    func testEveryKindOfLineHasTheHostsID() {
        XCTAssertEqual(GoatQuoteLog.messageID(of: Self.input(1, "Hi")), "in-1")
        XCTAssertEqual(GoatQuoteLog.messageID(of: Self.item(3, ["id": "i3", "type": "assistant_message", "messageId": "msg-3", "text": "A"])), "msg-3")
        XCTAssertEqual(GoatQuoteLog.messageID(of: Self.item(3, ["id": "i3", "type": "assistant_message", "text": "A"])), "i3")
        XCTAssertEqual(GoatQuoteLog.messageID(of: ["seq": 42, "type": "user.notified", "text": "Ready"]), "notify:42")
        XCTAssertNil(GoatQuoteLog.messageID(of: Self.item(4, ["id": "c1", "type": "command_execution"])))
        XCTAssertNil(GoatQuoteLog.messageID(of: ["seq": 5, "type": "run.finished"]))
    }

    func testRowsKeepTheHostsID() {
        let lines = [
            Self.input(1, "Why?"), Self.started, Self.item(3, ["id": "i3", "type": "assistant_message", "messageId": "msg-3", "text": "Because."]),
            ["v": 1, "seq": 4, "type": "user.notified", "at": Self.at, "kind": "result", "source": "worker", "text": "The build is ready."],
        ]
        for (name, messages) in [("page", thread(lines)), ("feed", feed(lines))] {
            XCTAssertEqual(messages.first { $0.body == "Why?" }?.hostMessageID, "in-1", name)
            XCTAssertEqual(messages.first { $0.body == "Because." }?.hostMessageID, "msg-3", name)
            XCTAssertEqual(messages.first { $0.body.contains("build is ready") }?.hostMessageID, "notify:4", name)
        }
        let rows = bot(lines)
        XCTAssertEqual(rows.first { $0.text == "Why?" }?.hostMessageID, "in-1")
        XCTAssertEqual(rows.first { $0.text == "Because." }?.hostMessageID, "msg-3")
        XCTAssertEqual(rows.first { $0.text.contains("build is ready") }?.hostMessageID, "notify:4")
    }

    // MARK: Quotes

    func testAMessageReadsItsQuoteFromTheLine() {
        let lines = [Self.input(1, "Why?", ["quotedMessage": Self.quoted]), Self.started]
        for quote in [thread(lines).first?.quote, feed(lines).first?.quote, bot(lines).first { $0.kind == .user }?.quote] {
            XCTAssertEqual(quote?.excerpt, "Fixed the login.")
            XCTAssertEqual(quote?.messageId, "msg-7")
        }
    }

    /// The engine writes its own copy of the input, without the field and with the block for the model.
    func testTheEnginesCopyShowsTheQuoteOfItsInput() {
        let echo = "Why?\n\n<quoted_message author=\"GOAT\">\nFixed the login.\n</quoted_message>"
        let lines = [
            Self.input(1, "Why?", ["quotedMessage": Self.quoted]), Self.started,
            Self.item(3, ["id": "u3", "type": "user_message", "messageId": "in-1", "text": echo, "creationSource": "provider"]),
        ]
        for (name, messages) in [("page", thread(lines)), ("feed", feed(lines))] {
            let people = messages.filter { $0.role == .user }
            XCTAssertEqual(people.map(\.body), ["Why?"], name)
            XCTAssertEqual(people.first?.quote?.messageId, "msg-7", name)
        }
        let rows = bot(lines).filter { $0.kind == .user }
        XCTAssertEqual(rows.map(\.text), ["Why?"])
        XCTAssertEqual(rows.first?.quote?.messageId, "msg-7")
    }

    func testWordsThatOnlyLookLikeTheBlockStay() {
        let text = "What does <quoted_message> mean?"
        XCTAssertEqual(thread([Self.input(1, text), Self.started]).first?.body, text)
    }

    func testAWaitingMessageKeepsItsQuote() async throws {
        let host = try await SlowNetHost()
        let answer: [String: Any] = ["threadId": "thr-1", "queuedInputs": [["inputId": "q1", "text": "Why?", "quotedMessage": Self.quoted]]]
        let json = LiveGoatCoreClientProjections.encodeJSON(answer)
        host.bridge.inner.rpcResponder = { _, _ in (true, json, nil) }
        let state = try await host.client.listThreadQueuedInputs(threadID: SlowNetHost.threadID)
        XCTAssertEqual(state.queuedInputs.first?.quote?.messageId, "msg-7")
    }

    // MARK: Messages from before quotes

    func testAnOldMessageReadsAsAQuoteAndItsOwnWords() throws {
        let text = "> **Fixed** the [login](https://example.invalid).\n\nWhy?"
        let row = GoatBotChatRow(id: "u", kind: .user, text: text, createdAt: Date())
        XCTAssertEqual(row.text, text, "the stored text stays, because Retry sends it")
        try requireSharedCore()
        let message = ThreadMessageItem(id: "m", role: .user, authorLabel: "You", body: text, timestampLabel: "", isStreaming: false)
        XCTAssertEqual(message.quotedText.quote?.excerpt, "Fixed the login.")
        XCTAssertEqual(message.quotedText.body, "Why?")
        XCTAssertEqual(message.withoutLegacyQuote.body, "Why?")
        XCTAssertEqual(row.plainText, "Why?", "Copy, Select text, Share, Find and VoiceOver")
        XCTAssertEqual(row.quotedText.quote?.excerpt, "Fixed the login.")
    }

    func testAQuoteWithoutAnAnswerIsAnOrdinaryMessage() {
        let text = "> Just a line I like"
        let row = GoatBotChatRow(id: "u", kind: .user, text: text, createdAt: Date())
        XCTAssertNil(row.quotedText.quote)
        XCTAssertEqual(row.plainText, text)
        let answer = GoatBotChatRow(id: "b", kind: .bot, text: "> Said\n\nYes", createdAt: Date())
        XCTAssertEqual(answer.plainText, "> Said\n\nYes", "a bot's words are not changed")
    }

    func testFindReadsOnlyTheWords() throws {
        try requireSharedCore()
        let message = ThreadMessageItem(id: "m", role: .user, authorLabel: "You", body: "> Fixed the login.\n\nWhy?", timestampLabel: "", isStreaming: false)
        XCTAssertEqual(ConversationFindEntry(message: message).text, "Why?")
    }
}
