import XCTest
@testable import GoatMobileiOSCore

/// Messages between threads on the shared core (`cross_thread_ffi.rs`). Without the Rust library these run on the stand-in, so
/// they also have to pass with the library linked.
@MainActor
final class Build29CrossThreadCoreTests: XCTestCase {
    // MARK: - Who a typed name means

    private let bots = [
        GoatBotTriggerBot(botID: "env::goat", name: "Captain", isMain: true),
        GoatBotTriggerBot(botID: "env::b1", name: "GOAT"),
        GoatBotTriggerBot(botID: "env::b2", name: "Ops"),
        GoatBotTriggerBot(botID: "env::b3", name: "Ops Night"),
        GoatBotTriggerBot(botID: "env::b4", name: "Twin"),
        GoatBotTriggerBot(botID: "env::b5", name: "twin"),
    ]

    private func read(_ text: String, machines: [GoatBotTriggerMachine] = []) -> GoatBotTypedAddress {
        readTypedBotAddress(text: text, bots: bots, currentBotID: "env::goat", machines: machines)
    }

    func testANameSeveralBotsHaveIsRefused() {
        XCTAssertEqual(read("@Twin deploy"), .ambiguous(handle: "@Twin"))
        XCTAssertEqual(read("@twin에게 배포해"), .ambiguous(handle: "@twin에게"))
        XCTAssertFalse(isGoatBotNamed("twin", in: bots), "the menu stays open to pick one")
    }

    func testTheLongestNameAndTheNameBeforeTheIdWin() {
        XCTAssertEqual(read("@Ops Night에게 배포해"), .bot(target: .init(botID: "env::b3", name: "Ops Night"), text: "배포해"))
        XCTAssertEqual(read("@Ops 배포해"), .bot(target: .init(botID: "env::b2", name: "Ops"), text: "배포해"))
        XCTAssertEqual(read("@Ops! 배포해"), .bot(target: .init(botID: "env::b2", name: "Ops"), text: "배포해"))
        XCTAssertEqual(read("@GOAT hi"), .bot(target: .init(botID: "env::b1", name: "GOAT"), text: "hi"), "the main bot has the id goat")
        XCTAssertEqual(read("@Captain hi"), .none)
    }

    func testWhatIsNoAddressStaysInTheChat() {
        let machines = [GoatBotTriggerMachine(id: "env", label: "Mac Studio")]
        XCTAssertEqual(read("@Mac-Studio check", machines: machines), .none)
        XCTAssertEqual(read("@Mac-Studio check"), .unknown(handle: "@Mac-Studio"))
        for text in ["@goat.md is a file", "hi @Ops", "@ Ops", "@GOAT한테서 온 파일"] { XCTAssertEqual(read(text), .none, text) }
    }

    func testAnAmbiguousNameSendsNothingAndSaysWhy() async throws {
        func bot(_ id: String, _ name: String) -> GoatBotFullBot {
            GoatBotFullBot(
                id: "env::\(id)", name: name, machineName: "env", machineID: "env", isConnected: true,
                chats: [GoatBotChat(id: "thr_\(id)", title: name)], isMain: id == "main"
            )
        }
        let service = ScriptedGoatBotService(bots: [bot("main", "GOAT"), bot("a", "Twin"), bot("b", "Twin")])
        let model = await GoatBotFullTestHarness.loaded(service)
        model.composerText = "@Twin에게 배포해"
        model.sendWithComposerTriggers()
        XCTAssertEqual(model.unknownBotHandle, "@Twin에게")
        XCTAssertTrue(model.isAmbiguousBotHandle)
        XCTAssertEqual(model.composerText, "@Twin에게 배포해", "the draft stays")
        let sent = await service.count("send")
        XCTAssertEqual(sent, 0)
        model.composerText = "@ghost hi"
        model.sendWithComposerTriggers()
        XCTAssertEqual(model.unknownBotHandle, "@ghost")
        XCTAssertFalse(model.isAmbiguousBotHandle, "nobody has this name")
        XCTAssertNotEqual(
            BotL10n.severalBots(named: "@Twin", Locale(identifier: "ko")), BotL10n.noActiveBot(named: "@Twin", Locale(identifier: "ko"))
        )
    }

    // MARK: - The threads a turn reached

    private func cards(_ tool: String, _ input: [String: Any]?, _ output: Any?, meta: [String: Any]? = nil) -> [ThreadFeedTurnThreadCard] {
        TurnThreadCardsExtractor.parseDynamicToolCards(
            toolName: tool, inputObj: input, outputRaw: output, outputMeta: meta, sourceItemID: "item", outputOmitted: output == nil
        )
    }

    func testEveryNameOfAThreadToolIsRead() {
        let result: [String: Any] = ["threadId": "thr_a"]
        for tool in ["thread_launch", "goat_thread_launch", "mcp__goat__create_threads", "goat.delegate_task", "goat-direct_goat_task_create",
                     "Run mcp_goat_goat_thread_send", "t3-code:ssh_thread_launch"] {
            XCTAssertEqual(cards(tool, [:], result).map(\.threadID), ["thr_a"], tool)
        }
        for path in ["thread.launch", "task.create", "thread.send", "goat_thread_send"] {
            XCTAssertEqual(cards("goat_call", ["path": path, "args": [:]], result).map(\.threadID), ["thr_a"], path)
            XCTAssertEqual(cards("goat_call", ["arguments": ["path": path, "args": [:]]], result).map(\.threadID), ["thr_a"], path)
        }
        for tool in ["bash", "thread_read", "goat_thread_list", "task_status"] { XCTAssertTrue(cards(tool, [:], result).isEmpty, tool) }
        XCTAssertTrue(cards("goat_call", ["path": "thread.read"], result).isEmpty)
    }

    func testAStoredLineKeepsItsCardsUntilTheOutputPlacesThem() throws {
        let stored = try XCTUnwrap(cards("thread_send", ["text": "Go"], nil, meta: ["threads": [["threadId": "thr_a", "host": "Mini"]]]).first)
        XCTAssertFalse(stored.placed)
        XCTAssertEqual(stored.pendingSourceItemID, "item")
        XCTAssertEqual(stored.hostLabel, "Mini")
        XCTAssertEqual(stored.sent?.messagePreview, "Go")
        let created = try XCTUnwrap(TurnThreadCardsExtractor.parseThreadCreatedCard(
            item: ["targetThreadId": "thr_b", "targetPeerNodeId": "node-b", "via": "delegate_task", "title": "Audit"], hostTitle: ""
        ))
        XCTAssertEqual(created.title, "Audit")
        XCTAssertEqual(created.childKind, .subagent)
        XCTAssertEqual(created.nodeID, "node-b")
        XCTAssertTrue(created.placed)
    }

    // MARK: - Titles by machine and thread

    private let here = TurnThreadCardsContext(threadID: "env::thr_here", environmentID: "env", machineNodeID: "node-1", machineName: "Studio")

    private func listed(_ id: String, _ title: String, machine: String, name: String) -> ThreadSummary {
        ThreadSummary(
            id: id, title: title, projectName: "", machineName: name, previewText: "", runState: .idle, unreadCount: 0, isPinned: false,
            machineID: machine, updatedAt: Date(timeIntervalSince1970: 0)
        )
    }

    private func title(_ threads: [ThreadSummary], host: String? = nil, node: String? = nil, placed: Bool = true) -> String? {
        CrossThreadTitleIndex.listedTitle(
            for: ThreadFeedTurnThreadCard(threadID: "thr_a", childKind: .subthread, hostLabel: host, nodeID: node, placed: placed),
            in: threads, context: here
        )
    }

    /// The bare thread id gave a card the title of another computer's thread.
    func testAListedTitleOfAnotherMachineIsNotTaken() {
        let mini = listed("env2::thr_a", "On Mini", machine: "env2", name: "Mini")
        XCTAssertEqual(title([mini], host: "mini"), "On Mini")
        XCTAssertNil(title([mini], host: "Air"))
        XCTAssertNil(title([mini]), "the card's thread is on this machine")
        XCTAssertEqual(title([mini], placed: false), "On Mini", "nobody said where, and the list knows one")
        let own = listed("env::thr_a", "Here", machine: "env", name: "Studio")
        XCTAssertEqual(title([mini, own]), "Here")
        XCTAssertEqual(title([mini, own], node: "node-1"), "Here")
        XCTAssertEqual(title([mini, own], host: "Mini", node: "node-9"), "On Mini")
        XCTAssertNil(title([mini, own], placed: false))
        let relayed = listed("env::goat2-remote:node-9:thr_a", "Relayed", machine: "env", name: "Air")
        XCTAssertEqual(title([relayed, own], node: "node-9"), "Relayed")
    }

    func testTwoComputersOfOneNameGiveNoTitle() {
        let threads = [listed("env2::thr_a", "One", machine: "env2", name: "Mini"), listed("env3::thr_a", "Two", machine: "env3", name: "mini")]
        XCTAssertNil(title(threads, host: "Mini"))
    }

    func testALabelThatIsAnIdFindsItsMachine() {
        let index = CrossThreadTitleIndex(entries: [("On A", "node-a"), ("On B", "node-b")].map { title, node in
            .activity(ThreadFeedActivity(
                id: node, createdAt: Date(timeIntervalSince1970: 0), runID: nil, kind: .dynamicTool, lifecycle: .completed,
                turnThreadCards: [ThreadFeedTurnThreadCard(threadID: "thr_a", title: title, childKind: .subthread, nodeID: node)]
            ))
        }, context: here)
        XCTAssertEqual(index.title(of: "thr_a", machines: ["node-b"]), "On B")
        XCTAssertNil(index.title(of: "thr_a", machines: ["node-c"]))
        XCTAssertNil(index.title(of: "thr_a"))
    }

    func testAnIdOnlyAndANameOnlyMentionDoNotMatch() {
        func index(host: String?, node: String?) -> CrossThreadTitleIndex {
            CrossThreadTitleIndex(entries: [.activity(ThreadFeedActivity(
                id: "a", createdAt: Date(timeIntervalSince1970: 0), runID: nil, kind: .dynamicTool, lifecycle: .completed,
                turnThreadCards: [ThreadFeedTurnThreadCard(threadID: "thr_a", title: "On A", childKind: .subthread, hostLabel: host, nodeID: node)]
            ))], context: here)
        }
        XCTAssertNil(index(host: nil, node: "node-a").title(of: "thr_a", machines: ["node-c"]))
        XCTAssertEqual(index(host: nil, node: "node-a").title(of: "thr_a", machines: ["node-a"]), "On A")
        XCTAssertEqual(index(host: "Alpha", node: "node-a").title(of: "goat2-remote:node-a:thr_a"), "On A")
        XCTAssertNil(index(host: "Alpha", node: nil).title(of: "goat2-remote:node-a:thr_a"))
        XCTAssertNil(title([listed("env2::thr_a", "On Mini", machine: "env2", name: "Mini")], node: "node-c"))
    }

    // MARK: - The mention menu

    func testTheMentionMenuFindsABotByNameAndHandleWithAParticle() throws {
        var candidate = ComposerTriggerCandidate(
            id: "bot:env::b3", kind: .bot, title: "Ops Night", subtitle: nil, symbol: "", aliases: [], action: .insert("[Ops Night](x)")
        )
        candidate.bot = CrossThreadBot(botID: "b3", name: "Ops Night", isMain: false)
        for text in ["@Ops-Night", "@Ops-Night에게", "@Ops-Night한테도"] {
            let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: text, cursorUTF16: text.utf16.count))
            XCTAssertEqual(ComposerMentionSource.rows(trigger: trigger, candidates: [candidate]).first?.title, "Ops Night", text)
        }
        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "@에게", cursorUTF16: 3))
        XCTAssertTrue(ComposerMentionSource.rows(trigger: trigger, candidates: [candidate]).isEmpty, "a particle alone names nobody")
        XCTAssertEqual(formatGoatBotAtHandle(name: " @Ops  Night! ", fallbackID: "b3"), "Ops-Night")
        XCTAssertEqual(formatGoatBotAtHandle(name: "✨", fallbackID: "b3"), "b3")
    }
}
