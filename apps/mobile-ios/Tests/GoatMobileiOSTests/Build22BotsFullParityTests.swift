import Foundation
import Observation
import XCTest
@testable import GoatMobileiOSCore

/// Build 22 lane I7: the bot surfaces the RN app has and the native app lacked. Pool primary card and failover banner
/// (P1-13), member editor (P1-14), proactive draft replies (P1-15), `html.render` pages (P1-16), sent attachments
/// (P1-17), delegated approvals (P1-18), Home status lines (P2-29) and the paused queue (P2-30).
@MainActor
final class Build22BotsFullParityTests: XCTestCase {
    nonisolated static let hub = Build22BotsAndRichWiringTests.hubEnvID
    nonisolated static let chat = Build22BotsAndRichWiringTests.botThreadID

    nonisolated static func json(_ object: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(object) }

    nonisolated static func source(_ path: String) throws -> String {
        try String(contentsOf: NativeDesignGateTests.sourcesDirectory.appendingPathComponent(path), encoding: .utf8)
    }

    nonisolated static func project(_ lines: [[String: Any]]) -> GoatBotChatSnapshot {
        GoatBotPageProjection.project(
            pageJSON: json(["lines": lines, "hasMore": false]), activeMarkdownOverride: nil,
            botID: "\(hub)::goat", chatID: chat, canOperate: true
        )
    }

    nonisolated static var photo: [String: Any] {[
        "type": "image", "id": "att-photo", "name": "desk.png", "mimeType": "image/png", "sizeBytes": 2_048,
    ]}

    // MARK: - A paired hub on a recorded bridge

    /// Records every call. A test sets the answer for the methods it cares about.
    final class Hub: @unchecked Sendable {
        private let lock = NSLock()
        private var recorded: [(method: String, params: [String: Any])] = []
        private var answers: [String: @Sendable ([String: Any]) -> (Bool, String?, String?, String?)] = [:]
        let bridge = FakeNativeClientBridge()
        var client: LiveGoatCoreClient!
        var socketID = ""

        init() {
            bridge.rpcStructuredResponder = { [weak self] method, paramsJSON in
                // A background request can outlive the test that owns this hub.
                guard let self else { return (false, nil, "not_available", "hub released") }
                let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
                let answer = lock.withLock {
                    recorded.append((method, params))
                    return answers[method]
                }
                if let answer { return answer(params) }
                return (true, method == "read_page" ? json(["lines": [], "hasMore": false]) : "{}", nil, nil)
            }
        }

        func answer(_ method: String, _ reply: @escaping @Sendable ([String: Any]) -> (Bool, String?, String?, String?)) {
            lock.withLock { answers[method] = reply }
        }
        func answer(_ method: String, with object: @escaping @Sendable ([String: Any]) -> [String: Any]) {
            answer(method) { (true, json(object($0)), nil, nil) }
        }
        func refuse(_ method: String, _ message: String) { answer(method) { _ in (false, nil, "not_allowed", message) } }
        func calls(_ method: String) -> [[String: Any]] { lock.withLock { recorded.filter { $0.method == method }.map(\.params) } }
    }

    static let main = "\(hub)::goat"

    func hub(_ frames: [[String: Any]] = []) async throws -> Hub {
        let hub = Hub()
        let (client, socketID) = try await Build22BotsAndRichWiringTests().connectedHub(hub.bridge)
        hub.client = client
        hub.socketID = socketID
        await emit([Self.member] + frames, hub)
        return hub
    }

    func emit(_ frames: [[String: Any]], _ hub: Hub) async {
        for frame in frames {
            hub.bridge.emitInboundFrame(environmentID: Self.hub, socketID: hub.socketID, rawJSON: Self.json(frame))
        }
        await hub.client.waitForDrainIdle()
    }

    /// The chat on the live client, with the host's current state applied as the screen's task does.
    func chat(_ hub: Hub, bot: String = "goat") async -> GoatBotFullViewModel {
        let viewModel = GoatBotFullViewModel(service: ClientGoatBotFullService(client: hub.client))
        viewModel.liveVoiceClient = hub.client
        viewModel.requestedBotID = "\(Self.hub)::\(bot)"
        await viewModel.start()
        await GoatBotFullTestHarness.settle(viewModel)
        await sync(viewModel, hub)
        return viewModel
    }

    func sync(_ viewModel: GoatBotFullViewModel, _ hub: Hub) async {
        viewModel.applyParity(await hub.client.goatBotParityState(botID: viewModel.bot?.id ?? "", chatID: viewModel.chatID ?? ""))
    }

    nonisolated static var member: [String: Any] {[
        "type": "bot_changed", "subId": "c", "bot": [
            "botId": "helper", "role": "member", "name": "Helper", "purpose": "Docs", "sessionThreadId": "thr-helper",
            "runtimeMode": "auto", "finalConfirm": false, "instructions": "Be brief",
            "face": ["shape": "cat", "color": "#5C9A57", "goat": false],
        ],
    ]}

    nonisolated static func status(_ brain: [String: Any]?, machines: Bool = false) -> [String: Any] {
        var frame: [String: Any] = ["type": "host_status"]
        if let brain { frame["poolBrain"] = brain }
        if machines { frame["executionMachineDefaults"] = true }
        return frame
    }

    nonisolated static func card(_ id: String, title: String, status: String, extra: [String: Any] = [:]) -> [String: Any] {
        ["type": "card_changed", "card": [
            "id": id, "title": title, "status": status, "updatedAt": "2026-12-22T00:02:00Z", "appliedSeq": 5,
        ].merging(extra) { $1 }]
    }

    nonisolated static func approvalItem(_ thread: String, request: String = "req-1") -> [String: Any] {
        ["id": "pending:\(thread):\(request)", "source": "pending_request", "kind": "approval", "status": "open", "title": "Run make",
         "context": "make release", "from": ["threadId": thread, "threadTitle": thread],
         "pending": ["threadId": thread, "requestId": request, "questions": [], "approval": ["kind": "command", "prompt": "make release"]]]
    }

    // MARK: - P1-15: draft replies

    nonisolated static func answerProactive(_ hub: Hub, status: String = "pending") {
        hub.answer("proactive_action") { params in
            let action = params["action"] as? [String: Any]
            switch action?["action"] as? String {
            case "list_briefings":
                return ["proactive": [
                    "briefings": [["id": "brf-1", "botId": "goat", "kind": "morning_briefing", "title": "Morning", "summary": "", "items": [
                        ["causeKey": "slack:C1", "sourceKind": "slack", "sourceLabel": "Slack", "title": "Question", "summary": "",
                         "whySurfaced": "", "muteSourceId": "C1", "draftId": "drf-1"],
                        ["causeKey": "threads:t", "sourceKind": "threads", "sourceLabel": "Threads", "title": "Done", "summary": "",
                         "whySurfaced": "", "muteSourceId": "t"],
                    ]]],
                    "drafts": [["id": "drf-1", "platform": "slack", "channelName": "#release", "authorLabel": "Mina", "sourceExcerpt": "Ship?",
                                "draftText": "Yes, today.", "status": status]],
                ]]
            case "prepare_draft_send":
                return ["proactive": ["draftChallenge": [
                    "draftId": "drf-1", "approvalNonce": "nonce-1", "channelId": "C1", "threadTs": "171.2", "expiresAtMs": 1,
                ]]]
            default: return ["proactive": [:]]
            }
        }
    }

    func proactiveActions(_ hub: Hub) -> [[String: Any]] { hub.calls("proactive_action").compactMap { $0["action"] as? [String: Any] } }

    func testADraftReplyIsReviewedEditedAndSentOnce() async throws {
        let hub = try await hub()
        Self.answerProactive(hub)
        let viewModel = await chat(hub)
        await viewModel.loadBriefingDrafts()
        let items = try XCTUnwrap(viewModel.briefing?.items)
        XCTAssertEqual(viewModel.parity.drafts.keys.sorted(), ["slack:C1"], "only an item with a draft offers a reply")

        await viewModel.openDraftReply(items[0])
        XCTAssertEqual(viewModel.parity.draftReply?.text, "Yes, today.")
        XCTAssertEqual(viewModel.parity.draftReply?.channel, "#release")
        XCTAssertFalse(proactiveActions(hub).contains { $0["action"] as? String == "send_draft" }, "opening sends nothing")
        viewModel.editDraftReply("  ")
        XCTAssertEqual(viewModel.parity.draftReply?.canSend, false)
        viewModel.editDraftReply(" 네, 오늘 배포해요. ")
        await viewModel.sendDraftReply()
        await viewModel.sendDraftReply()

        let sent = proactiveActions(hub).filter { $0["action"] as? String == "send_draft" }
        XCTAssertEqual(sent.count, 1)
        XCTAssertEqual(sent.first?["text"] as? String, "네, 오늘 배포해요.")
        XCTAssertEqual(sent.first?["approvalNonce"] as? String, "nonce-1")
        XCTAssertEqual(sent.first?["expectedChannelId"] as? String, "C1")
        XCTAssertEqual(sent.first?["expectedThreadTs"] as? String, "171.2")
        // Node: createHash("sha256").update("네, 오늘 배포해요.", "utf8").digest("hex")
        XCTAssertEqual(sent.first?["approvedTextSha256"] as? String, "efd4b0cd0176605b19ac9aa27193003aa8699505cd5495a3df958077526fdeb1")
        XCTAssertNil(viewModel.parity.draftReply)
        XCTAssertTrue(viewModel.parity.drafts.isEmpty)
    }

    func testAFailedDraftSendNeedsANewCheckAndDiscardSendsNothing() async throws {
        let hub = try await hub()
        Self.answerProactive(hub)
        let viewModel = await chat(hub)
        await viewModel.loadBriefingDrafts()
        let item = try XCTUnwrap(viewModel.briefing?.items.first)
        await viewModel.openDraftReply(item)
        hub.refuse("proactive_action", "Delivery is uncertain.")
        viewModel.editDraftReply("My words")
        await viewModel.sendDraftReply()
        XCTAssertEqual(viewModel.parity.draftReply?.text, "My words")
        XCTAssertNil(viewModel.parity.draftReply?.challenge, "a spent approval cannot send again")
        XCTAssertEqual(viewModel.parity.draftReply?.canSend, false)
        XCTAssertEqual(viewModel.parity.draftReply?.error?.contains("Delivery is uncertain."), true)

        Self.answerProactive(hub)
        await viewModel.prepareDraftReply()
        XCTAssertEqual(viewModel.parity.draftReply?.canSend, true)
        await viewModel.discardDraftReply()
        XCTAssertNil(viewModel.parity.draftReply)
        let names = proactiveActions(hub).compactMap { $0["action"] as? String }
        XCTAssertEqual(names.last, "discard_draft")
        XCTAssertEqual(names.filter { $0 == "send_draft" }.count, 1)
    }

    // MARK: - P1-18: delegated approvals

    func testAChildsApprovalIsAnsweredFromTheChatWithoutOpeningTheChild() async throws {
        let hub = try await hub([
            Self.card("thr-child", title: "Release worker", status: "needs_approval", extra: ["parent": ["threadId": Self.chat]]),
            Self.card("thr-other", title: "Unrelated", status: "needs_approval"),
            ["type": "inbox", "items": [Self.approvalItem("thr-child"), Self.approvalItem("thr-other", request: "req-2")]],
        ])
        let viewModel = await chat(hub)
        let child = try XCTUnwrap(viewModel.parity.live.childApprovals.first)
        XCTAssertEqual(viewModel.parity.live.childApprovals.count, 1, "another thread's approval stays in the Inbox")
        XCTAssertEqual(child.approval.heading, "Approval from Release worker")
        XCTAssertEqual(child.threadID, "\(Self.hub)::thr-child")

        await viewModel.respond(toChild: child, decision: .decline)
        await viewModel.respond(toChild: child, decision: .accept)
        let answers = hub.calls("resolve_request")
        XCTAssertEqual(answers.count, 1, "the card stays locked until the inbox drops it")
        XCTAssertEqual(answers.first?["threadId"] as? String, "thr-child")
        XCTAssertEqual(answers.first?["requestId"] as? String, "req-1")
        XCTAssertEqual(answers.first?["outcome"] as? String, "decline")

        let opened = hub.bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" && $0.paramsJSON?.contains("thr-child") == true }
        XCTAssertTrue(opened.isEmpty, "answering must not look like reading the child thread")
        XCTAssertFalse(hub.calls("read_page").contains { $0["threadId"] as? String == "thr-child" })
        XCTAssertTrue(hub.calls("mark_read").allSatisfy { $0["threadId"] as? String != "thr-child" })

        await emit([["type": "inbox", "items": []]], hub)
        await sync(viewModel, hub)
        XCTAssertTrue(viewModel.parity.live.childApprovals.isEmpty)
        XCTAssertTrue(viewModel.parity.childInFlight.isEmpty)
    }

    // MARK: - Review round 1

    func testAChildApprovalOffersOnlyWhatEveryRequestAcceptsAndExplainsItself() async throws {
        var item = Self.approvalItem("thr-child")
        item["context"] = "Approve: this exact single call only."
        let hub = try await hub([
            Self.card("thr-child", title: "Worker", status: "needs_approval", extra: ["parent": ["threadId": Self.chat]]),
            ["type": "inbox", "items": [item]],
        ])
        let viewModel = await chat(hub)
        let approval = try XCTUnwrap(viewModel.parity.live.childApprovals.first?.approval)
        XCTAssertEqual(approval.options.map(\.decision), [.accept, .decline], "the inbox does not say whether a lasting grant is offered")
        XCTAssertEqual(approval.detail, "make release")
        XCTAssertEqual(approval.reason, "Approve: this exact single call only.")
    }

    func testAnApprovalFromAWorkersOwnWorkerReachesTheChat() async throws {
        let hub = try await hub([
            Self.card("thr-a", title: "Lead", status: "running", extra: ["parent": ["threadId": Self.chat]]),
            Self.card("thr-b", title: "Helper", status: "needs_approval", extra: ["parent": ["threadId": "thr-a"]]),
            Self.card("thr-loop", title: "Loop", status: "needs_approval", extra: ["parent": ["threadId": "thr-loop"]]),
            ["type": "inbox", "items": [Self.approvalItem("thr-b"), Self.approvalItem("thr-loop", request: "req-2")]],
        ])
        let viewModel = await chat(hub)
        XCTAssertEqual(viewModel.parity.live.childApprovals.map(\.approval.heading), ["Approval from Helper"])
    }
}

private extension ScriptedGoatBotService {
    func setBots(_ next: [GoatBotFullBot]) { bots = next }
}
