import XCTest
@testable import GoatMobileiOSCore

/// How a quote reaches the host: as a field when the host knows it, else as text above the message, and always the same way for
/// one message.
@MainActor
final class QuotedReplySendTests: XCTestCase {
    private let quote = GoatQuotedMessage(excerpt: "Fixed the login.", messageId: "m2", authorLabel: "GOAT", authorKind: "agent")
    private let asText = "> Fixed the login.\n\nWhy?"

    private func host(knowsQuotes: Bool, log: [[String: Any]] = [SlowNetHost.message(1, user: true), SlowNetHost.message(2)]) async throws -> SlowNetHost {
        let host = try await SlowNetHost()
        host.bridge.setLog(log)
        host.bridge.inner.rpcResponder = { _, _ in (true, #"{"inputId":"in-9"}"#, nil) }
        if knowsQuotes { await learnsQuotes(host) }
        return host
    }

    /// What a host says after an update.
    private func learnsQuotes(_ host: SlowNetHost) async {
        host.emit(["type": "host_status", "subId": "hs", "quotedReply": true])
        await host.client.waitForDrainIdle()
    }

    private func sends(_ host: SlowNetHost, _ method: String = "send_input") -> [[String: Any]] {
        host.bridge.sent.filter { $0.kind == method }.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.params) }
    }

    private func messageID(_ params: [String: Any]?) -> String? { (params?["quotedMessage"] as? [String: Any])?["messageId"] as? String }

    private func forms() -> GoatQuotedSendForms {
        GoatQuotedSendForms(file: FileManager.default.temporaryDirectory.appendingPathComponent("forms-\(UUID().uuidString).json"))
    }

    func testVoiceOverSaysTheTitleOnce() {
        let english = Locale(identifier: "en"), title = GoatQuotedMessage(excerpt: "Fixed.").shownAuthor(english)
        XCTAssertEqual(GoatQuoteL10n.spoken(author: title, excerpt: "Fixed.", english), "Quoted message, Fixed.")
        XCTAssertEqual(GoatQuoteL10n.spoken(author: "Mina", excerpt: "Fixed.", english), "Quoted message, Mina, Fixed.")
    }

    func testTheAuthorIsOneLine() {
        let quote = GoatQuotedMessage.quoting("Fixed.", messageID: "m1", author: " Release\n\n  notes bot ", kind: .bot)
        XCTAssertEqual(quote?.authorLabel, "Release notes bot")
    }

    // MARK: What the host knows

    func testTheHostSaysThatItTakesQuotes() {
        typealias Store = LiveGoatCoreClientBotSettingsStore
        XCTAssertTrue(Store.parseHostStatus(["quotedReply": true]).quotedReply)
        XCTAssertFalse(Store.parseHostStatus([:]).quotedReply)
        XCTAssertTrue(Store.parseHelloCapabilities(["quoted_reply/1"]).quotedReply)
        XCTAssertFalse(Store.parseHelloCapabilities(["bot_model_policy/1"]).quotedReply)
    }

    func testAHostThatHasSaidNothingIsNotDecidedYet() async throws {
        let host = try await SlowNetHost(connected: false)
        XCTAssertNil(host.client.supportsQuotedReply(environmentID: "env-1"))
        let kept = forms()
        let form = await host.client.quotedSendForm(requestID: "r1", environmentID: "env-1", forms: kept, wait: .zero)
        XCTAssertEqual(form, .text, "every host takes the text form")
        XCTAssertEqual(kept.form(of: "r1"), .text)
    }

    // MARK: Threads

    func testAThreadSendsTheFieldToAHostThatKnowsIt() async throws {
        let host = try await host(knowsQuotes: true), screen = host.screen()
        await screen.load()
        screen.draftText = "Why?"
        screen.composerQuote = quote
        let sent = await screen.sendDraft()
        XCTAssertTrue(sent, screen.sendErrorMessage ?? "")
        let params = try XCTUnwrap(sends(host).last)
        XCTAssertEqual(params["text"] as? String, "Why?")
        XCTAssertEqual(messageID(params), "m2")
        XCTAssertNil(screen.composerQuote)
    }

    func testAnOlderHostGetsTheQuoteAsText() async throws {
        let host = try await host(knowsQuotes: false), screen = host.screen()
        await screen.load()
        screen.draftText = "Why?"
        screen.composerQuote = quote
        let sent = await screen.sendDraft()
        XCTAssertTrue(sent, screen.sendErrorMessage ?? "")
        let params = try XCTUnwrap(sends(host).last)
        XCTAssertEqual(params["text"] as? String, asText)
        XCTAssertNil(params["quotedMessage"])
    }

    func testARefusedMessageGivesTheQuoteBack() async throws {
        let host = try await host(knowsQuotes: true), screen = host.screen()
        await screen.load()
        host.bridge.inner.rpcResponder = { _, _ in (false, nil, "The thread is archived.") }
        screen.draftText = "Why?"
        screen.composerQuote = quote
        let sent = await screen.sendDraft()
        XCTAssertFalse(sent)
        XCTAssertEqual(screen.draftText, "Why?")
        XCTAssertEqual(screen.composerQuote, quote)
    }

    /// The person chose another quote while the first message was on its way, and that message is refused.
    func testARefusedMessageNeverGetsANewerQuote() async throws {
        let host = try await host(knowsQuotes: true), screen = host.screen()
        await screen.load()
        let newer = GoatQuotedMessage(excerpt: "Second answer.", messageId: "m3")
        struct Refused: Error {}
        screen.composerQuote = newer
        screen.restoreFailedDraft(rawDraft: "Why?", attachments: [], quote: quote, error: Refused())
        XCTAssertEqual(screen.draftText, "Why?")
        XCTAssertEqual(screen.composerQuote, quote)

        screen.draftText = "And this?"
        screen.composerQuote = newer
        screen.restoreFailedDraft(rawDraft: "Why?", attachments: [], quote: quote, error: Refused())
        XCTAssertEqual(screen.draftText, asText + "\nAnd this?")
        XCTAssertEqual(screen.composerQuote, newer)
    }

    /// An old message can quote more than a selection may hold.
    func testAQuoteThatIsTooLongKeepsItsExcerpt() throws {
        let long = GoatQuotedMessage(excerpt: "Fixed the login.", selectedText: String(repeating: "word ", count: 2_000))
        let saved = long.json.flatMap { GoatQuotedMessage(json: $0) }
        XCTAssertEqual(saved?.excerpt, "Fixed the login.")
        try requireSharedCore()
        XCTAssertNil(saved?.selectedText)
    }

    /// The first try left as text and its answer was lost. The host was updated meanwhile.
    func testARetryKeepsTheFormOfTheFirstTry() async throws {
        let host = try await host(knowsQuotes: false)
        let entry = try await host.client.queueOutboxMessage(threadID: SlowNetHost.threadID, text: "Why?", attachments: [], quote: quote)
        XCTAssertEqual(entry.quote, quote)
        await eventually("the first try") { !self.sends(host).isEmpty }
        let first = try XCTUnwrap(sends(host).first)
        XCTAssertEqual(first["text"] as? String, asText)
        let requestID = try XCTUnwrap(host.bridge.inner.recordedRPCs.last { $0.method == "send_input" }?.clientRequestID)
        await learnsQuotes(host)
        XCTAssertEqual(host.client.supportsQuotedReply(environmentID: "env-1"), true)
        let stored = LiveGoatCoreClientProjections.encodeJSON(["threadId": "thr-1", "text": "Why?", "quotedMessage": try XCTUnwrap(quote.wireObject)])
        let again = LiveGoatCoreClientProjections.parseJSONObject(await host.client.quotedSendParams(stored, requestID: requestID, environmentID: "env-1"))
        XCTAssertEqual(again?["text"] as? String, asText)
        XCTAssertNil(again?["quotedMessage"])
        let other = LiveGoatCoreClientProjections.parseJSONObject(
            await host.client.quotedSendParams(stored, requestID: UUID().uuidString, environmentID: "env-1")
        )
        XCTAssertEqual(messageID(other), "m2", "a new message has the field")
    }

    /// The same over the whole way: the answer to the first try is lost, the host is updated, and the person taps Retry.
    func testARetriedThreadMessageLeavesUnchanged() async throws {
        let host = try await host(knowsQuotes: false)
        host.bridge.inner.rpcResponder = { _, _ in (false, nil, "send_input timed out after 1 s") }
        let entry = try await host.client.queueOutboxMessage(threadID: SlowNetHost.threadID, text: "Why?", attachments: [], quote: quote)
        await eventually("the first try") { !self.sends(host).isEmpty }
        await host.client.waitForDrainIdle()
        await learnsQuotes(host)
        host.bridge.inner.rpcResponder = { _, _ in (true, #"{"inputId":"in-9"}"#, nil) }
        let before = sends(host).count
        let sent = try await host.client.retryOutboxMessage(entryID: entry.id)
        XCTAssertEqual(sent.body, "Why?")
        XCTAssertEqual(sent.quote, quote)
        XCTAssertEqual(sent.hostMessageID, "in-9")
        XCTAssertEqual(sends(host).count, before + 1)
        XCTAssertEqual(Set(sends(host).compactMap { $0["text"] as? String }), [asText])
        XCTAssertEqual(Set(host.bridge.inner.recordedRPCs.filter { $0.method == "send_input" }.map(\.clientRequestID)).count, 1)
    }

    func testARetriedBotMessageLeavesUnchanged() async throws {
        let host = Build31BotHost(), client = try await host.connect(), key = "local-\(UUID().uuidString)"
        func send(_ key: String) async throws -> [String: Any] {
            try await client.goatBotSend(
                botID: Build31BotHost.botID, chatID: Build31BotHost.chatID, text: "Why?", attachments: [], clientKey: key, mode: nil, quote: quote
            )
            let last = try XCTUnwrap(host.bridge.recordedRPCs.last { $0.method == "send_input" })
            return try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(last.paramsJSON))
        }
        let first = try await send(key)
        XCTAssertEqual(first["text"] as? String, asText)
        let socket = try XCTUnwrap(client.lock.withLock { client.socketIDByEnv["env-hub"] })
        host.bridge.emitInboundFrame(
            environmentID: "env-hub", socketID: socket,
            rawJSON: #"{"type":"host_status","subId":"hs","quotedReply":true,"poolOwner":{"v":1,"phase":"ready","clusterId":"cl-1","nodeId":"env-home","generation":"1","rosterRevision":"1","roster":{"main":"goat"}},"poolMain":{"nodeId":"env-home","botId":"goat"}}"#
        )
        await client.waitForDrainIdle()
        let again = try await send(key)
        XCTAssertEqual(again["text"] as? String, asText)
        XCTAssertNil(again["quotedMessage"])
        let next = try await send("local-\(UUID().uuidString)")
        XCTAssertEqual(next["text"] as? String, "Why?")
        XCTAssertEqual(messageID(next), "m2")
    }

    /// The host was rolled back after it had said that it takes quotes.
    func testAHostThatCannotReadTheFieldGetsTheTextOnce() async throws {
        let host = Build31BotHost(), client = try await host.connect(), requestID = UUID().uuidString
        XCTAssertEqual(GoatQuotedSendForms.shared.keep(.field, for: requestID), .field)
        host.bridge.rpcStructuredResponder = { _, params in
            if params.contains("quotedMessage") { return (false, nil, "bad_frame", "not a valid send_input frame") }
            return (true, #"{"inputId":"in-9"}"#, nil, nil)
        }
        let stored = LiveGoatCoreClientProjections.encodeJSON(["threadId": "thr-1", "text": "Why?", "quotedMessage": try XCTUnwrap(quote.wireObject)])
        for _ in 0..<2 { _ = try await client.sendInput(stored, requestID: requestID, environmentID: "env-hub") }
        let sent = host.bridge.recordedRPCs.filter { $0.method == "send_input" }
        XCTAssertEqual(sent.map { $0.paramsJSON.contains("quotedMessage") }, [true, false, false], "a repeat keeps the text form")
        XCTAssertEqual(Set(sent.map(\.clientRequestID)), [requestID])
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(sent[1].paramsJSON)?["text"] as? String, asText)
    }

    func testAnotherRefusalKeepsTheField() async throws {
        let host = Build31BotHost(), client = try await host.connect(), requestID = UUID().uuidString
        _ = GoatQuotedSendForms.shared.keep(.field, for: requestID)
        host.bridge.rpcStructuredResponder = { _, _ in (false, nil, "not_found", "The thread is gone.") }
        let stored = LiveGoatCoreClientProjections.encodeJSON(["threadId": "thr-1", "text": "Why?", "quotedMessage": try XCTUnwrap(quote.wireObject)])
        do {
            _ = try await client.sendInput(stored, requestID: requestID, environmentID: "env-hub")
            XCTFail("the refusal is reported")
        } catch { XCTAssertEqual(error as? GoatCoreError, .rpcFailure(message: "The thread is gone.")) }
        XCTAssertEqual(host.bridge.recordedRPCs.filter { $0.method == "send_input" }.count, 1)
        XCTAssertEqual(GoatQuotedSendForms.shared.form(of: requestID), .field)
    }

    func testTheFormSurvivesARestart() {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("forms-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: file) }
        XCTAssertEqual(GoatQuotedSendForms(file: file).keep(.text, for: "r1"), .text)
        let restarted = GoatQuotedSendForms(file: file)
        XCTAssertEqual(restarted.keep(.field, for: "r1"), .text)
        XCTAssertEqual(restarted.keep(.field, for: "r2"), .field)
    }

    func testACommandIsSentWithoutItsQuote() async throws {
        let host = try await host(knowsQuotes: true)
        let stored = LiveGoatCoreClientProjections.encodeJSON(["text": "/compact", "quotedMessage": try XCTUnwrap(quote.wireObject)])
        let params = LiveGoatCoreClientProjections.parseJSONObject(await host.client.quotedSendParams(stored, requestID: "c1", environmentID: "env-1"))
        XCTAssertEqual(params?["text"] as? String, "/compact")
        XCTAssertNil(params?["quotedMessage"])
    }

    // MARK: Bots

    func testABotMessageCarriesTheQuote() {
        func payload(_ quote: GoatQuotedMessage?) -> [String: Any] {
            LiveGoatCoreClient.buildGoatBotSendPayload(
                chatID: "thr-1", text: "Why?", remoteMachine: nil, expectedPoolOwner: nil, uploadedAttachments: [], botTarget: nil, quote: quote
            )
        }
        XCTAssertEqual(messageID(payload(quote)), "m2")
        XCTAssertNil(payload(nil)["quotedMessage"])
    }

    // MARK: Editing an earlier message

    private func edit(_ message: [String: Any], knowsQuotes: Bool) async throws -> (shown: String, sent: [String: Any]) {
        let host = try await host(knowsQuotes: knowsQuotes, log: [
            message.merging(["v": 1, "seq": 1, "type": "input.accepted", "at": "2026-12-22T01:00:00Z", "inputId": "in-1", "startsRun": true]) { old, _ in old },
            ["v": 1, "seq": 2, "type": "run.started", "at": "2026-12-22T01:00:01Z", "runId": "r1", "inputIds": ["in-1"]],
            SlowNetHost.message(3),
            ["v": 1, "seq": 4, "type": "run.finished", "at": "2026-12-22T01:00:03Z", "runId": "r1", "outcome": "completed"],
        ])
        host.emit(["type": "host_status", "subId": "hs", "quotedReply": knowsQuotes, "conversationBranching": true])
        await host.client.waitForDrainIdle()
        let screen = host.screen()
        await screen.load()
        let asked = try XCTUnwrap(screen.branchVisibleMessages.first { $0.role == .user })
        screen.branchState.pendingRewindRunID = "r1"
        screen.branchState.rewindQuoted = asked.quotedText
        screen.branchState.rewindInputID = asked.hostMessageID
        let shown = asked.quotedText.body
        let text = try XCTUnwrap(screen.branchState.rewindQuoted).replacingBody("Why now?")
        _ = try? await host.client.rewindThreadBranch(
            threadID: SlowNetHost.threadID, targetRunID: "r1", newText: text, restoreCheckpointTurn: nil, expectedPlanHash: nil,
            clientRequestID: UUID().uuidString, editedInputID: screen.branchState.rewindInputID
        )
        return (shown, try XCTUnwrap(sends(host, "rewind_branch").last))
    }

    func testAnEditNamesTheMessageOnlyForAHostThatKnowsTheField() async throws {
        let message: [String: Any] = ["text": "Why?", "quotedMessage": ["excerpt": "Fixed the login."]]
        let new = try await edit(message, knowsQuotes: true)
        XCTAssertEqual(new.sent["editedInputId"] as? String, "in-1")
        XCTAssertEqual(new.sent["newText"] as? String, "Why now?", "the host keeps the quote of the message")
        let old = try await edit(message, knowsQuotes: false)
        XCTAssertNil(old.sent["editedInputId"])
    }

    func testAnOldMessageKeepsItsQuotedTextAboveTheChangedWords() async throws {
        try requireSharedCore()
        let edited = try await edit(["text": "> **Fixed** the login.\n> See the log.\n\nWhy?"], knowsQuotes: true)
        XCTAssertEqual(edited.shown, "Why?")
        XCTAssertEqual(edited.sent["newText"] as? String, "> **Fixed** the login.\n> See the log.\n\nWhy now?")
    }
}
