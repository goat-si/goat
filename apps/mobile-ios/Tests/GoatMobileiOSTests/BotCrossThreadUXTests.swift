import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Messages between threads and bots: who a turn reached, who wrote an input, and which bot a message goes to
/// (host fields from #7146, behavior from #7148).
@MainActor
final class BotCrossThreadUXTests: XCTestCase {
    private let english = Locale(identifier: "en")
    private let korean = Locale(identifier: "ko")

    private func line(_ seq: Int, _ fields: [String: Any]) -> [String: Any] {
        ["seq": seq, "at": "2026-12-23T00:00:0\(seq % 10)Z"].merging(fields) { _, new in new }
    }

    private func pageJSON(_ lines: [[String: Any]]) -> String {
        LiveGoatCoreClientProjections.encodeJSON(["threadId": "thr_here", "lines": lines, "hasMore": false])
    }

    private func thread(_ lines: [[String: Any]]) -> (messages: [ThreadMessageItem], entries: [ThreadFeedSourceEntry]) {
        let json = pageJSON(lines)
        let messages = LiveGoatCoreClientProjections.projectThreadPage(json: json, activeMarkdownOverride: nil).messages
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(json: json, messages: messages, isStreamingActive: false)
        return (messages, feed?.entries ?? [])
    }

    private func roster(_ id: String, _ name: String, thread: String, machine: String = "env", tabs: [String] = []) -> BotRosterItem {
        var item = BotRosterItem(
            id: id, name: name, roleSummary: "", machineID: machine, activityState: .idle, needsYou: false, unreadCount: 0,
            activeThreadID: "\(machine)::\(thread)"
        )
        item.chatThreadIDs = tabs
        return item
    }

    private func send(_ record: [String: Any], args: [String: Any] = [:], omitted: Bool = true) -> [String: Any] {
        var item: [String: Any] = [
            "type": "dynamic_tool", "id": "call-1", "toolName": "goat_call", "status": "completed",
            "input": ["path": "thread.send", "args": args],
        ]
        if omitted {
            item["outputOmitted"] = true
            item["outputMeta"] = ["threads": [record]]
        } else {
            item["output"] = LiveGoatCoreClientProjections.encodeJSON(["status": "ok", "value": record])
        }
        return item
    }

    private func card(_ item: [String: Any]) throws -> ThreadFeedTurnThreadCard {
        try XCTUnwrap(TurnThreadCardsExtractor.parseDynamicToolCard(
            toolName: item["toolName"] as? String ?? "", inputObj: item["input"] as? [String: Any], outputRaw: item["output"],
            outputMeta: item["outputMeta"] as? [String: Any], sourceItemID: "call-1", outputOmitted: item["outputOmitted"] as? Bool ?? false
        ))
    }

    // MARK: - Outbound: who a turn reached and what it said

    func testAStoredSendNamesTheBotAndWhatWasSaid() throws {
        let stored = try card(send([
            "threadId": "thr_ops", "threadKind": "bot", "botId": "ops", "botName": "Ops", "messagePreview": "Roll back to 2.4.0",
        ]))
        XCTAssertEqual(stored.sent, CrossThreadSend(targetBotID: "ops", targetBotName: "Ops", targetIsBot: true, messagePreview: "Roll back to 2.4.0"))
        let live = try card(send([
            "threadId": "thr_ops", "targetKind": "bot", "targetBotId": "ops", "targetBotName": "Ops", "messagePreview": "Roll back",
        ], omitted: false))
        XCTAssertEqual(live.sent?.targetBotID, "ops")
        XCTAssertEqual(live.sent?.targetIsBot, true)
    }

    /// A bot's workers carry its id too, so a kind that says otherwise wins.
    func testAWorkerOfABotIsNotTheBot() throws {
        let worker = try card(send(["threadId": "thr_w", "threadKind": "worker", "botId": "ops", "botName": "Ops", "messagePreview": "Go"]))
        XCTAssertEqual(worker.sent, CrossThreadSend(targetBotID: nil, targetBotName: nil, targetIsBot: false, messagePreview: "Go"))
    }

    func testAnOlderHostsSendShowsTheCallsOwnTextOnOneLine() throws {
        let sent = try card(send(["threadId": "thr_a"], args: ["threadId": "thr_a", "text": "Check the build\n\nthen report"]))
        XCTAssertEqual(sent.sent?.messagePreview, "Check the build then report")
        XCTAssertNil(try card(send(["threadId": "thr_a"])).sent?.messagePreview)
    }

    func testTheLaterMessageToOneThreadIsTheOneShown() throws {
        let first = try card(send(["threadId": "thr_ops", "threadKind": "bot", "botId": "ops", "botName": "Ops", "messagePreview": "First"]))
        let second = try card(send(["threadId": "thr_ops", "messagePreview": "Second"]))
        let merged = TurnThreadCardsExtractor.deduplicateAndMerge([first, second])
        XCTAssertEqual(merged.count, 1)
        XCTAssertEqual(merged[0].sent, CrossThreadSend(targetBotID: "ops", targetBotName: "Ops", targetIsBot: true, messagePreview: "Second"))
        let relabeled = merged[0].titled("T").withPlacement(hostLabel: "Mac", nodeID: nil)
        XCTAssertEqual(relabeled.sent, merged[0].sent, "a copy keeps what was sent")
    }

    func testPreviewsAreOneCleanLine() throws {
        func messagePreview(_ text: String) throws -> String? {
            try card(send(["threadId": "thr_a", "messagePreview": text])).sent?.messagePreview
        }
        XCTAssertEqual(try messagePreview("  Ship it\r\n\tnow\u{2028}please  "), "Ship it now please")
        XCTAssertNil(try messagePreview(" \n\t"))
        let long = try messagePreview(String(repeating: "가", count: 400))
        XCTAssertEqual(long?.unicodeScalars.count, 160)
        XCTAssertEqual(long?.last, "…")
        XCTAssertEqual(CrossThreadText.preview("""
        [GOAT: the agent in GOAT thread "thr_a" on linked environment "Mac \\"Pro\\"" sent this message, not the user.]

        <goat_skill name="x">Do not show</goat_skill>
        ```
        ## **Deploy** is `green`
        second line
        """), "Deploy is green")
        XCTAssertEqual(CrossThreadText.preview("[GOAT: the agent in GOAT thread \"thr_a\" sent this message, not the user.]"), "")
    }

    // MARK: - Card words

    func testABotCardSaysWhoItWentToAndAThreadCardSaysWhatWasSent() throws {
        let bot = CrossThreadBot(botID: "ops", name: "Ops", isMain: false)
        let toBot = ThreadFeedTurnThreadCard(
            threadID: "thr_ops", childKind: .subthread, via: .send, hostLabel: "Studio",
            sent: CrossThreadSend(targetBotID: "ops", targetBotName: "Ops", targetIsBot: true, messagePreview: "**Roll** back")
        )
        XCTAssertEqual(TurnThreadCardWords(card: toBot, bot: bot, locale: english).title, "Sent to Ops")
        XCTAssertEqual(TurnThreadCardWords(card: toBot, bot: bot, locale: korean).title, "Ops에게 보냄")
        XCTAssertEqual(TurnThreadCardWords(card: toBot, bot: bot, locale: english).subtitle, "Studio · Roll back")

        let toThread = ThreadFeedTurnThreadCard(
            threadID: "thr_a", childKind: .subthread, via: .send, hostLabel: "Studio", excerpt: "an older answer",
            sent: CrossThreadSend(targetBotID: nil, targetBotName: nil, targetIsBot: false, messagePreview: "Check the build")
        )
        XCTAssertEqual(TurnThreadCardWords(card: toThread, bot: nil, locale: korean).title, "다른 스레드")
        XCTAssertEqual(TurnThreadCardWords(card: toThread, bot: nil, locale: korean).subtitle, "Studio · Check the build")
    }

    func testABotTheRosterDoesNotHoldIsStillNamedByTheHost() {
        let sent = CrossThreadSend(targetBotID: "ops", targetBotName: "Ops", targetIsBot: true, messagePreview: nil)
        XCTAssertEqual(sent.namedBot(machineID: "node-2"), CrossThreadBot(botID: "ops", name: "Ops", isMain: false, machineID: "node-2"))
        let thread = CrossThreadSend(targetBotID: nil, targetBotName: nil, targetIsBot: false, messagePreview: "x")
        XCTAssertNil(thread.namedBot(machineID: nil))
    }

    /// A main bot has no id in its route, so without its machine the first computer's GOAT would open.
    func testACardOfABotThePhoneDoesNotListOpensItsThread() {
        let card = ThreadFeedTurnThreadCard(
            threadID: "thr_bot", childKind: .subthread, via: .send,
            sent: CrossThreadSend(targetBotID: "main", targetBotName: "GOAT", targetIsBot: true, messagePreview: "Go")
        )
        let relayed = TurnThreadCardsContext(threadID: "goat2-remote:node-b:thr_here", environmentID: "env-a", machineNodeID: "node-a", machineName: "A")
        XCTAssertEqual(
            TurnThreadCardDestination(card: card, listed: nil, context: relayed), .thread("goat2-remote:node-b:thr_bot"), "a relayed thread's bot"
        )
        XCTAssertEqual(TurnThreadCardDestination(card: card, listed: nil, context: here), .thread("thr_bot"), "a chat tab that was closed")
        let listed = CrossThreadBot(botID: "main", name: "GOAT", isMain: true, machineID: "env-b")
        XCTAssertEqual(TurnThreadCardDestination(card: card, listed: listed, context: here), .bot(listed))
        let nowhere = CrossThreadBot(botID: "main", name: "GOAT", isMain: true)
        XCTAssertEqual(TurnThreadCardDestination(card: card, listed: nowhere, context: here), .thread("thr_bot"))
    }

    // MARK: - Titles from the same feed

    func testAThreadTheFeedStartedKeepsItsTitleWhenItIsMessagedLater() {
        let detail = thread([
            line(1, ["type": "run.started", "runId": "r1"]),
            line(2, ["type": "item.completed", "runId": "r1", "item": [
                "type": "thread_created", "id": "tc", "title": "Fix the login flow", "targetThreadId": "thr_child", "via": "thread_launch",
            ]]),
            line(3, ["type": "item.completed", "runId": "r1", "item": ["type": "assistant_message", "id": "a1", "text": "Started"]]),
            line(4, ["type": "run.finished", "runId": "r1", "outcome": "completed"]),
            line(5, ["type": "input.accepted", "inputId": "wake", "createdBy": "agent", "from": ["kind": "child"],
                     "text": "[child thread thr_named \"Audit the queue\" finished: completed]\nDone"]),
        ])
        let index = CrossThreadTitleIndex(entries: detail.entries)
        XCTAssertEqual(index.title(of: "thr_child"), "Fix the login flow")
        XCTAssertEqual(index.title(of: "env::thr_child"), "Fix the login flow")
        XCTAssertEqual(index.title(of: "goat2-remote:node:thr_named"), "Audit the queue")
        XCTAssertNil(index.title(of: "thr_unknown"))
    }

    /// The words of a person's own paste name nothing.
    func testAPersonsPasteNamesNoThread() {
        let detail = thread([
            line(1, ["type": "input.accepted", "inputId": "p", "createdBy": "user", "from": ["kind": "user"],
                     "text": "[child thread thr_named \"Fake\" finished: completed]"]),
        ])
        XCTAssertNil(CrossThreadTitleIndex(entries: detail.entries).title(of: "thr_named"))
    }

    // MARK: - One card for one thread

    private let here = TurnThreadCardsContext(threadID: "env::thr_here", environmentID: "env", machineNodeID: "node-1", machineName: "Studio")

    private func said(_ preview: String) -> CrossThreadSend {
        CrossThreadSend(targetBotID: nil, targetBotName: nil, targetIsBot: false, messagePreview: preview)
    }

    /// A local launch names no machine and a send to the same thread names this one: still one thread.
    func testAThreadStartedAndMessagedHereIsOneCard() {
        let launch = ThreadFeedTurnThreadCard(threadID: "thr_a", title: "Fix login", childKind: .subthread, via: .launch)
        for (host, node) in [("Studio", nil), (nil, "node-1"), ("Studio", "node-1")] as [(String?, String?)] {
            let send = ThreadFeedTurnThreadCard(
                threadID: "thr_a", childKind: .subthread, via: .send, hostLabel: host, nodeID: node, sent: said("Go on")
            )
            let held = TurnThreadCardsExtractor.deduplicateAndMerge([launch, send])
            XCTAssertEqual(held.count, 2, "the reported state before the machine around the reply is known")
            let cards = TurnThreadCardsExtractor.withoutRepeats(held, in: here, reported: [])
            XCTAssertEqual(cards.map(\.title), ["Fix login"])
            XCTAssertEqual(cards.first?.sent?.messagePreview, "Go on")
        }
    }

    func testAMachineNamedByIdAndByNameIsOneCard() {
        let byBoth = ThreadFeedTurnThreadCard(threadID: "thr_a", childKind: .subthread, via: .send, hostLabel: "Air", nodeID: "node-2", sent: said("One"))
        let byName = ThreadFeedTurnThreadCard(threadID: "thr_a", childKind: .subthread, via: .send, hostLabel: "Air", sent: said("Two"))
        let cards = TurnThreadCardsExtractor.withoutRepeats([byBoth, byName], in: here, reported: [])
        XCTAssertEqual(cards.map(\.nodeID), ["node-2"])
        XCTAssertEqual(cards.first?.sent?.messagePreview, "Two")
    }

    func testMachinesOfOneNameStayApart() {
        func send(_ host: String?, _ node: String?) -> ThreadFeedTurnThreadCard {
            ThreadFeedTurnThreadCard(threadID: "thr_a", childKind: .subthread, via: .send, hostLabel: host, nodeID: node, sent: said("Go"))
        }
        func count(_ cards: [ThreadFeedTurnThreadCard]) -> Int { TurnThreadCardsExtractor.withoutRepeats(cards, in: here, reported: []).count }
        XCTAssertEqual(count([send(nil, nil), send("Studio", "node-2")]), 2, "another computer with this one's name")
        XCTAssertEqual(count([send("Air", "node-2"), send("Air", "node-3")]), 2)
        XCTAssertEqual(send("Studio", "node-2").machineHints(in: here), ["node-2", "Studio"])
        XCTAssertEqual(count([send(nil, "node-2"), send("Air", nil), send("Air", "node-2")]), 1, "the third says the first two are one")
        let bridge = ThreadFeedTurnThreadCard(threadID: "thr_a", childKind: .subthread, via: .send, hostLabel: "Air", nodeID: "node-2")
        func from(_ host: String?, _ node: String?, _ text: String) -> ThreadFeedTurnThreadCard {
            ThreadFeedTurnThreadCard(threadID: "thr_a", childKind: .subthread, via: .send, hostLabel: host, nodeID: node, sent: said(text))
        }
        let one = TurnThreadCardsExtractor.withoutRepeats([from(nil, "node-2", "One"), from("Air", nil, "Two"), bridge], in: here, reported: [])
        XCTAssertEqual(one.map { $0.sent?.messagePreview }, ["Two"], "the later message is the one shown")
    }

    func testACardWithNothingToSayGoesWhenAnotherCardNamesItsThread() {
        let named = ThreadFeedTurnThreadCard(threadID: "thr_a", title: "Fix login", childKind: .subthread, via: .launch, hostLabel: "Air")
        let bare = ThreadFeedTurnThreadCard(threadID: "thr_a", childKind: .subthread, via: .send, hostLabel: "Mini")
        XCTAssertEqual(TurnThreadCardsExtractor.withoutRepeats([bare, named], in: here, reported: []), [named])
        let telling = ThreadFeedTurnThreadCard(threadID: "thr_a", childKind: .subthread, via: .send, hostLabel: "Mini", sent: said("Go"))
        XCTAssertEqual(TurnThreadCardsExtractor.withoutRepeats([telling, named], in: here, reported: []).count, 2, "another machine's thread stays")
        XCTAssertEqual(TurnThreadCardsExtractor.withoutRepeats([bare], in: here, reported: []), [bare], "the only sign of a send stays")
    }

    /// The owner's screen: two cards that only say "another thread", right above the reports of those threads.
    func testBareCardsAboveTheReportsOfTheirThreadsAreNotShown() throws {
        func report(_ seq: Int, _ id: String) -> [String: Any] {
            line(seq, ["type": "input.accepted", "inputId": "wake-\(id)", "createdBy": "agent", "from": ["kind": "child"],
                       "text": "[child thread \(id) \"Audit \(id)\" finished: completed]\nDone"])
        }
        func reply(_ seq: Int, _ run: String) -> [String: Any] {
            line(seq, ["type": "item.completed", "runId": run, "item": ["type": "assistant_message", "id": "reply-\(run)", "text": "Sent"]])
        }
        let entries = thread([
            line(1, ["type": "run.started", "runId": "r1"]), reply(2, "r1"),
            line(3, ["type": "run.finished", "runId": "r1", "outcome": "completed"]),
            report(4, "thr_a"), report(5, "thr_b"),
            line(6, ["type": "run.started", "runId": "r2"]), reply(7, "r2"),
            line(8, ["type": "run.finished", "runId": "r2", "outcome": "completed"]), report(9, "thr_c"),
        ]).entries
        let replies = entries.compactMap { entry -> String? in
            guard case .message(let message) = entry, message.item.role == .assistant else { return nil }
            return message.id
        }
        XCTAssertEqual(replies.count, 2)
        let reported = TurnThreadCardsExtractor.threadsReported(after: replies[0], in: entries)
        XCTAssertEqual(reported, ["thr_a", "thr_b"], "only the reports right under this reply")
        func bare(_ id: String) -> ThreadFeedTurnThreadCard {
            ThreadFeedTurnThreadCard(threadID: id, childKind: .subthread, via: .send, hostLabel: "Air")
        }
        let telling = ThreadFeedTurnThreadCard(threadID: "thr_b", childKind: .subthread, via: .send, hostLabel: "Air", sent: said("Go"))
        XCTAssertEqual(TurnThreadCardsExtractor.withoutRepeats([bare("thr_a"), bare("thr_b")], in: here, reported: reported), [])
        XCTAssertEqual(
            TurnThreadCardsExtractor.withoutRepeats([bare("thr_a"), telling, bare("thr_c")], in: here, reported: reported),
            [telling, bare("thr_c")]
        )
    }

    // MARK: - Which bot a thread belongs to

    func testABotIsFoundByItsChatsOnItsOwnMachine() {
        let index = CrossThreadBotIndex(bots: [
            roster("main", "GOAT", thread: "thr_main"), roster("ops", "Ops", thread: "thr_ops", tabs: ["thr_tab"]),
            roster("ops", "Ops 2", thread: "thr_ops", machine: "env2"),
        ])
        let machines = ThreadDeliveryThreadIndex(threads: [], machines: [])
        func find(_ id: String, _ machine: String? = nil) -> CrossThreadBot? {
            index.bot(ofThread: id, machine: machine, currentEnvironmentID: "env", machines: machines)
        }
        XCTAssertEqual(find("thr_ops")?.name, "Ops")
        XCTAssertEqual(find("thr_tab")?.name, "Ops")
        XCTAssertEqual(find("thr_main")?.isMain, true)
        XCTAssertEqual(find("thr_ops", "env2")?.name, "Ops 2")
        XCTAssertEqual(find("goat2-remote:env2:thr_ops")?.name, "Ops 2")
        XCTAssertNil(find("thr_ops", "Unknown Mac"), "a machine nobody knows is not this one")
        XCTAssertNil(find("thr_coding"))
    }

    // MARK: - Inbound: who wrote an input

    private let note = "[GOAT: the agent in GOAT thread \"thr_ops\" sent this message, not the user.]\n\nQueue is clear"

    func testTheRecordedSenderComesWithTheMessage() throws {
        let accepted = line(1, ["type": "input.accepted", "inputId": "in-1", "createdBy": "agent", "senderThreadId": "thr_ops",
                                "from": ["kind": "system"], "text": note])
        let echo = line(2, ["type": "item.completed", "item": ["type": "user_message", "id": "u1", "messageId": "in-1", "text": note]])
        for lines in [[accepted], [accepted, echo]] {
            let detail = thread(lines)
            let shown = try XCTUnwrap(detail.messages.first { $0.id == "in-1" })
            XCTAssertEqual(shown.senderThreadID, "thr_ops")
            XCTAssertEqual(shown.replacing(body: "x").senderThreadID, "thr_ops")
            let entries = detail.entries
            guard case .message(let message)? = entries.first(where: { $0.id == "in-1" }) else { return XCTFail("no feed message") }
            XCTAssertEqual(message.item.senderThreadID, "thr_ops")
        }
    }

    private func message(_ body: String, sender: String?) -> ThreadMessageItem {
        var item = ThreadMessageItem(
            id: "m", role: .system, authorLabel: "System", body: body, timestampLabel: "", isStreaming: false, inputAttribution: .agent
        )
        item.senderThreadID = sender
        return item
    }

    func testABotSenderIsKnownOnlyFromTheRecordedThread() throws {
        let ops = CrossThreadBot(botID: "ops", name: "Ops", isMain: false)
        let known = try XCTUnwrap(ThreadInternalDeliveryClassifier.classify(message: message(note, sender: "thr_ops"), locale: english, senderBot: ops))
        XCTAssertEqual(known.kind, .crossThread)
        XCTAssertEqual(known.senderBot, ops)
        XCTAssertEqual(known.body, "Queue is clear")
        // Any agent can write a note that names another thread.
        let forged = try XCTUnwrap(ThreadInternalDeliveryClassifier.classify(message: message(note, sender: "thr_other"), locale: english))
        XCTAssertEqual(forged.senderThreadID, "thr_other")
        XCTAssertNil(forged.senderBot)
        XCTAssertNil(try XCTUnwrap(ThreadInternalDeliveryClassifier.classify(message: message(note, sender: nil), locale: english)).senderBot)
    }

    func testAPlainAgentMessageKeepsItsSender() throws {
        let ops = CrossThreadBot(botID: "ops", name: "Ops", isMain: false)
        guard case .internalDelivery(let delivery) = ThreadMessageClassificationCache(capacity: 32)
            .classify(message: message("Queue is clear", sender: "thr_ops"), locale: english, senderBot: ops) else { return XCTFail("no card") }
        XCTAssertEqual(delivery.senderThreadID, "thr_ops")
        XCTAssertEqual(delivery.senderBot, ops)
    }

    func testAChildsReportIsNotFromTheBotThatRelayedIt() throws {
        let wake = message("[child thread thr_child \"Audit\" finished: completed]\nDone", sender: "thr_ops")
        let ops = CrossThreadBot(botID: "ops", name: "Ops", isMain: false)
        let delivery = try XCTUnwrap(ThreadInternalDeliveryClassifier.classify(message: wake, locale: english, senderBot: ops))
        XCTAssertEqual(delivery.kind, .childWake)
        XCTAssertEqual(delivery.senderThreadID, "thr_child")
        XCTAssertNil(delivery.senderBot)
    }

    // MARK: - A bot's chat keeps what other bots said

    private func botChat(_ lines: [[String: Any]]) -> GoatBotChatSnapshot {
        GoatBotPageProjection.project(
            pageJSON: pageJSON(lines), activeMarkdownOverride: nil, botID: "env::main", chatID: "thr_main", canOperate: true,
            peerBot: { $0 == "thr_ops" ? CrossThreadBot(botID: "ops", name: "Ops", isMain: false) : nil }
        )
    }

    private func agentInput(_ seq: Int, _ id: String, from sender: String, _ text: String) -> [String: Any] {
        line(seq, ["type": "input.accepted", "inputId": id, "createdBy": "agent", "senderThreadId": sender, "from": ["kind": "system"], "text": text])
    }

    func testOnlyOtherBotsMessagesShowInABotChat() throws {
        let rows = botChat([
            agentInput(1, "a", from: "thr_ops", note),
            agentInput(2, "b", from: "thr_worker", "Worker says hi"),
            agentInput(3, "c", from: "thr_ops", "[GOAT watchdog: STALLED] still running"),
            agentInput(4, "d", from: "thr_ops", "<remote_reports>\nReport from thread \"t\" on \"m\" [\"r\"]: completed\n> ok\n</remote_reports>"),
            line(5, ["type": "input.accepted", "inputId": "e", "createdBy": "user", "from": ["kind": "user"], "text": "Hello"]),
        ]).rows
        XCTAssertEqual(rows.map(\.id), ["a", "e"])
        guard case .peer(let update) = rows[0].kind else { return XCTFail("not a bot's message") }
        XCTAssertEqual(update.bot.name, "Ops")
        XCTAssertEqual(update.threadID, "thr_ops")
        XCTAssertEqual(rows[0].text, "Queue is clear")
        XCTAssertFalse(rows[0].countsAsUnread)
        XCTAssertFalse(rows[0].isPersonSide)
    }

    func testABotsMessageEchoedByTheEngineShowsOnce() {
        let rows = botChat([
            agentInput(1, "a", from: "thr_ops", note),
            line(2, ["type": "item.completed", "item": ["type": "user_message", "id": "u1", "messageId": "a", "text": note]]),
        ]).rows
        XCTAssertEqual(rows.map(\.text), ["Queue is clear"])
    }

    func testMessagesOneBotSentInARowFoldIntoOneRow() throws {
        let rows = botChat([
            agentInput(1, "a", from: "thr_ops", "One"), agentInput(2, "b", from: "thr_ops", "Two"),
            line(3, ["type": "input.accepted", "inputId": "p", "createdBy": "user", "from": ["kind": "user"], "text": "Hello"]),
            agentInput(4, "c", from: "thr_ops", "Three"),
        ]).rows
        XCTAssertEqual(rows.count, 4, "the projection keeps every message")
        let shown = goatBotChatListItems(rows, calendar: Calendar(identifier: .gregorian)).compactMap { item -> GoatBotChatRow? in
            if case .row(let row, _) = item { return row } else { return nil }
        }
        XCTAssertEqual(shown.map(\.id), ["a", "p", "c"])
        guard case .peer(let group) = shown[0].kind else { return XCTFail("not folded") }
        XCTAssertEqual(group.messages.map(\.text), ["One", "Two"])
    }

    /// Find selects a message; the list only has the row that holds it.
    func testFindLandsOnTheRowThatHoldsAFoldedMessage() {
        let rows = botChat([agentInput(1, "a", from: "thr_ops", "One"), agentInput(2, "b", from: "thr_ops", "Two")]).rows
        XCTAssertEqual(GoatBotFindRevealCoordinator.resolveRowID(requestedID: "b", rows: rows), "a")
        XCTAssertEqual(GoatBotFindRevealCoordinator.resolveRowID(requestedID: "a", rows: rows), "a")
        XCTAssertNil(GoatBotFindRevealCoordinator.resolveRowID(requestedID: "gone", rows: rows))
    }

    func testMessagesOfAnotherDayStartTheirOwnRow() {
        func day(_ seq: Int, _ id: String, _ at: String) -> [String: Any] { agentInput(seq, id, from: "thr_ops", id).merging(["at": at]) { $1 } }
        let rows = botChat([day(1, "a", "2026-12-21T12:00:00Z"), day(2, "b", "2026-12-23T12:00:00Z"), day(3, "c", "2026-12-23T12:01:00Z")]).rows
        let items = goatBotChatListItems(rows, calendar: Calendar(identifier: .gregorian))
        let shown = items.compactMap { item -> String? in if case .row(let row, _) = item { return row.id } else { return nil } }
        XCTAssertEqual(shown, ["a", "b"])
    }

    // MARK: - Which bot a message goes to

    private let bots = [
        GoatBotTriggerBot(botID: "env::main", name: "GOAT", isMain: true, machineID: "env", sessionThreadID: "thr_main"),
        GoatBotTriggerBot(botID: "env::ops", name: "Ops", machineID: "env", sessionThreadID: "thr_ops"),
        GoatBotTriggerBot(botID: "env::friend", name: "친구", machineID: "env", sessionThreadID: "thr_friend"),
        GoatBotTriggerBot(botID: "env::friendto", name: "친구에게", machineID: "env", sessionThreadID: "thr_friendto"),
    ]

    func testAKoreanParticleAfterATypedNameAddressesTheBot() {
        func read(_ text: String, from current: String = "env::ops") -> GoatBotTypedAddress {
            readTypedBotAddress(text: text, bots: bots, currentBotID: current)
        }
        let goat = GoatBotComposerTarget(botID: "env::main", name: "GOAT")
        for particle in ["에게", "한테", "께", "에게만", "한테도", "에게는"] {
            XCTAssertEqual(read("@GOAT\(particle) 배포 상태 알려줘"), .bot(target: goat, text: "배포 상태 알려줘"), particle)
        }
        XCTAssertEqual(read("@goat에게, 배포"), .bot(target: goat, text: "배포"))
        XCTAssertEqual(read("@GOAT한테".decomposedStringWithCanonicalMapping), .bot(target: goat, text: ""))
        XCTAssertEqual(read("@친구에게 안녕"), .bot(target: .init(botID: "env::friendto", name: "친구에게"), text: "안녕"), "a bot's own name wins")
        XCTAssertEqual(read("@친구한테 안녕"), .bot(target: .init(botID: "env::friend", name: "친구"), text: "안녕"))
        XCTAssertEqual(read("@GOAT에게서 받은 파일"), .none, "from GOAT, not to it")
        XCTAssertEqual(read("@유령에게 안녕"), .unknown(handle: "@유령에게"))
        XCTAssertEqual(read("@Ops에게 안녕"), .none, "this chat's own bot")
    }

    func testTheMenuFindsABotWithAParticle() throws {
        let sources = GoatBotTriggerSources(machines: [], threads: [], bots: bots)
        let trigger = try XCTUnwrap(goatBotExtractTrigger(text: "@GOAT에게", cursorUTF16: 7))
        XCTAssertEqual(goatBotSuggestions(trigger: trigger, sources: sources, canClear: false).first?.botID, "env::main")
        let done = ComposerTrigger(kind: .path, query: "GOAT에게 배포", rangeStart: 0, rangeEnd: 10)
        XCTAssertTrue(goatBotSuggestions(trigger: done, sources: sources, canClear: false).isEmpty)
    }

    private func bot(_ id: String, _ name: String, machine: String = "env") -> GoatBotFullBot {
        GoatBotFullBot(
            id: "\(machine)::\(id)", name: name, machineName: machine, machineID: machine, isConnected: true,
            chats: [GoatBotChat(id: "thr_\(id)", title: name)], isMain: id == "main"
        )
    }

    func testAPickAtTheStartAddressesAndAPickInsideNamesTheBot() async throws {
        let service = ScriptedGoatBotService(bots: [bot("main", "GOAT"), bot("ops", "Ops"), bot("far", "Far", machine: "env2")])
        let model = await GoatBotFullTestHarness.loaded(service)
        XCTAssertFalse(model.resolvedTriggerSources.bots.contains { $0.name == "Far" }, "another machine's bot cannot be reached from here")

        model.composerText = "@Op"
        model.pickSuggestion(try XCTUnwrap(model.composerSuggestions.first { $0.kind == .bot }))
        XCTAssertEqual(model.addressedBotTarget?.name, "Ops")
        model.clearAddressedBotTarget()
        XCTAssertNil(model.addressedBotTarget)

        model.composerText = "Ask @Op"
        model.pickSuggestion(try XCTUnwrap(model.composerSuggestions.first { $0.kind == .bot }))
        XCTAssertNil(model.addressedBotTarget, "a name inside the message is not its recipient")
        XCTAssertEqual(model.composerText.trimmingCharacters(in: .whitespaces), "Ask [Ops](goat-thread://v1/thr_ops)")

        model.composerText = "Ask @Ops에게"
        model.pickSuggestion(try XCTUnwrap(model.composerSuggestions.first { $0.kind == .bot }))
        XCTAssertEqual(model.composerText.trimmingCharacters(in: .whitespaces), "Ask [Ops](goat-thread://v1/thr_ops)에게", "the particle stays")
    }

    /// The main bot of a computer that is offline: the list has the other computers' bots only.
    func testTheMainBotOfAnUnavailableComputerNeverBecomesAnotherComputers() async {
        let model = GoatBotFullViewModel(
            service: ScriptedGoatBotService(bots: [bot("main", "GOAT", machine: "env-a")]), clock: GoatBotFullFixtures.clock,
            now: { GoatBotFullFixtures.referenceDate }
        )
        model.requestedMachineID = "env-b"
        await model.start()
        await GoatBotFullTestHarness.settle(model)
        XCTAssertNil(model.bot)
        XCTAssertTrue(model.botUnavailable)
        XCTAssertFalse(model.showsChatChrome)
        XCTAssertEqual(model.selectTargetBot(from: [bot("main", "GOAT", machine: "env-a"), bot("main", "GOAT", machine: "env-b")])?.machineID, "env-b")
        model.requestedMachineID = nil
        XCTAssertEqual(model.selectTargetBot(from: [bot("main", "GOAT", machine: "env-a")])?.machineID, "env-a", "no computer named: the first main bot")
    }

    func testASessionCommandIsNotSentToAnotherBot() async throws {
        let service = ScriptedGoatBotService(bots: [bot("main", "GOAT"), bot("ops", "Ops")])
        let model = await GoatBotFullTestHarness.loaded(service)
        for text in ["@Ops /clear", "@Ops에게 /compact"] {
            model.composerText = text
            model.sendWithComposerTriggers()
            XCTAssertEqual(model.refusedBotCommandTarget?.name, "Ops", text)
            XCTAssertEqual(model.composerText, text)
        }
        let sent = await service.count("send")
        XCTAssertEqual(sent, 0)
        model.composerText = "@Ops hello"
        XCTAssertNil(model.refusedBotCommandTarget)
    }

    // MARK: - A bot named in a coding thread

    func testAMentionedBotStaysABotOnTheWire() throws {
        let registry = ComposerThreadMentionRegistry()
        let candidate = try XCTUnwrap(ComposerMentionSource.botCandidates(
            [roster("ops", "Ops", thread: "thr_ops"), roster("far", "Far", thread: "thr_far", machine: "env2")],
            environmentID: "env", registry: registry
        ).first)
        XCTAssertEqual(candidate.kind, .bot)
        XCTAssertEqual(candidate.bot?.name, "Ops")
        guard case .insert(let link) = candidate.action else { return XCTFail("no link") }
        let payload = ComposerContextSerializer.prepareForSend(text: "Ask \(link)에게", currentEnvironmentID: "env", threadRegistry: registry)
        XCTAssertEqual(payload.text, "Ask [Bot: Ops](thread:thr_ops)에게")
        let record = try XCTUnwrap(payload.wireContextRecords.first)
        XCTAssertEqual(record["kind"] as? String, "thread")
        XCTAssertEqual(record["threadId"] as? String, "thr_ops")
        XCTAssertEqual(record["botId"] as? String, "ops")
        XCTAssertEqual(record["botName"] as? String, "Ops")
        XCTAssertEqual(ThreadUserMessageText.plain(payload.text), "Ask @Ops에게")
        XCTAssertEqual(ThreadUserMessageText.display(payload.text), "Ask [Ops](goat-thread://v1/thr_ops)에게")
        XCTAssertEqual(ThreadUserMessageText.draft(payload.text), "Ask \(link)에게")

        let plain = ComposerContextSerializer.prepareForSend(text: "See [Fix](goat-thread://v1/thr_x)", threadRegistry: registry)
        XCTAssertNil(plain.wireContextRecords.first?["botId"])
    }

    func testBotsAreListedInAThreadsMentionMenu() throws {
        let candidates = ComposerMentionSource.botCandidates([roster("ops", "Ops", thread: "thr_ops")], environmentID: "env", registry: .init())
        for text in ["@", "@Op", "@bot:"] {
            let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: text, cursorUTF16: text.utf16.count))
            let row = ComposerMentionSource.rows(trigger: trigger, candidates: candidates).first { $0.id.hasPrefix("bot:") }
            XCTAssertEqual(row?.title, "Ops", text)
            XCTAssertEqual(row?.bot?.botID, "ops", text)
        }
        let text = "오늘 @Ops에게"
        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: text, cursorUTF16: text.utf16.count))
        let row = try XCTUnwrap(ComposerMentionSource.rows(trigger: trigger, candidates: candidates).first { $0.id.hasPrefix("bot:") })
        XCTAssertEqual(applyComposerTriggerAction(row.action, trigger: trigger, text: text).text, "오늘 [Ops](goat-thread://v1/thr_ops)에게 ")
    }

    func testABotNamedInsideABotChatKeepsItsIdOnTheWire() throws {
        ComposerThreadMentionRegistry.shared.register(bot: CrossThreadBot(botID: "ops", name: "Ops", isMain: false, machineID: "env"), rawThreadID: "thr_wire_ops")
        let payload = LiveGoatCoreClient.buildGoatBotSendPayload(
            chatID: "thr_main", text: "Ask [Ops](goat-thread://v1/thr_wire_ops)", remoteMachine: nil, expectedPoolOwner: nil,
            uploadedAttachments: [], botTarget: nil
        )
        let record = try XCTUnwrap((payload["contextRecords"] as? [[String: Any]])?.first)
        XCTAssertEqual(record["kind"] as? String, "thread")
        XCTAssertEqual(record["botId"] as? String, "ops")
        XCTAssertEqual(record["botName"] as? String, "Ops")
    }

    // MARK: - Words

    func testEveryLanguageHasTheNewWords() {
        for language in GoatSupportedLocale.allCases where language != .en {
            let locale = Locale(identifier: language.rawValue)
            let words = [
                CrossThreadCopy.anotherThread(locale), CrossThreadCopy.sentTo("Ops", locale), CrossThreadCopy.messagedInTurn(locale),
                CrossThreadCopy.updates(3, locale), CrossThreadCopy.open("Ops", locale), CrossThreadCopy.commandRefused("Ops", locale),
                CrossThreadCopy.showMessage(locale), CrossThreadCopy.hideMessage(locale),
            ]
            let source = [
                CrossThreadCopy.anotherThread(english), CrossThreadCopy.sentTo("Ops", english), CrossThreadCopy.messagedInTurn(english),
                CrossThreadCopy.updates(3, english), CrossThreadCopy.open("Ops", english), CrossThreadCopy.commandRefused("Ops", english),
                CrossThreadCopy.showMessage(english), CrossThreadCopy.hideMessage(english),
            ]
            for (word, original) in zip(words, source) { XCTAssertNotEqual(word, original, language.rawValue) }
        }
    }
}
