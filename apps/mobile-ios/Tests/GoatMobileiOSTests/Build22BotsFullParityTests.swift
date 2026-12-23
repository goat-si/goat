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

    nonisolated static func htmlRenderLine(_ render: [String: Any]?, status: String = "completed", seq: Int = 2) -> [String: Any] {
        var item: [String: Any] = [
            "type": "dynamic_tool", "id": "tool-\(seq)", "name": "html.render", "status": status, "completedAt": "2026-12-22T00:01:00Z",
        ]
        if let render { item["outputMeta"] = ["htmlRender": render] }
        return ["v": 1, "seq": seq, "at": "2026-12-22T00:01:00Z", "type": "item.completed", "runId": "run-1", "item": item]
    }

    nonisolated static var photo: [String: Any] {[
        "type": "image", "id": "att-photo", "name": "desk.png", "mimeType": "image/png", "sizeBytes": 2_048,
    ]}

    nonisolated static func sentLine(_ text: String, attachments: [[String: Any]]) -> [String: Any] {
        ["v": 1, "seq": 1, "at": "2026-12-22T00:00:00Z", "type": "input.accepted", "inputId": "in-1", "text": text,
         "source": ["kind": "user"], "startsRun": true, "attachments": attachments]
    }

    // MARK: - Missing before this lane (red on ab37545781)

    func testAnHtmlRenderPageGetsItsOwnChatRow() {
        let rows = Self.project([Self.htmlRenderLine(["attachmentId": "att-page", "title": "Release report", "height": 420])]).rows
        XCTAssertEqual(rows.map(\.text), ["Release report"])
    }

    func testASentPhotoStaysOnItsMessage() throws {
        let row = try XCTUnwrap(Self.project([Self.sentLine("Look", attachments: [Self.photo])]).rows.first)
        let kept = Mirror(reflecting: row).children.first { $0.label == "attachments" }?.value as? [ThreadMessageAttachment]
        XCTAssertEqual(kept?.map(\.id), ["att-photo"])
    }

    func testEveryBotSurfaceIsMounted() throws {
        let chatView = try Self.source("Features/Bots/Chat/GoatBotChatView.swift")
        let home = try Self.source("Features/Bots/Chat/GoatBotRoutinesAndApprovalsView.swift")
        let hero = try Self.source("Features/Bots/Chat/GoatBotHomeOverviewViews.swift")
        let briefing = try Self.source("Features/Bots/Chat/GoatBotBriefingCardView.swift")
        let feed = try Self.source("Features/Bots/Chat/GoatBotChatFeedViews.swift")
        XCTAssertTrue(home.contains("GoatBotPoolPrimaryCardView("), "P1-13 card")
        XCTAssertTrue(chatView.contains("GoatBotPoolFailoverBanner("), "P1-13 banner")
        XCTAssertTrue(hero.contains("GoatBotMemberEditorSheet("), "P1-14 editor")
        XCTAssertTrue(briefing.contains("GoatBotDraftReplySheet("), "P1-15 draft reply")
        XCTAssertTrue(feed.contains("GoatBotHtmlRenderRowView("), "P1-16 page")
        XCTAssertTrue(feed.contains("GoatBotSentAttachmentsView("), "P1-17 attachments")
        XCTAssertTrue(chatView.contains("GoatBotChildApprovalsStack("), "P1-18 approvals")
        XCTAssertTrue(hero.contains("GoatBotHomeStatusLinesView("), "P2-29 status lines")
        XCTAssertTrue(chatView.contains("GoatBotPausedQueueStrip("), "P2-30 queue")
    }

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

    static let helper = "\(hub)::helper"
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

    // MARK: - P1-13: Pool primary computer

    func testTheHostsPoolReachesTheChatAndTheNoticeStaysDismissed() async throws {
        let hub = try await hub()
        let viewModel = await chat(hub)
        XCTAssertNil(viewModel.parity.live.pool, "a host with the Pool off draws no card")

        var updates = hub.client.goatBotParityUpdates(botID: Self.main, chatID: Self.chat).makeAsyncIterator()
        _ = await updates.next()
        await emit([Self.status([
            "machine": Self.hub, "primary": "mini", "answering": Self.hub,
            "failover": ["id": "mini:7", "sleepingMachine": "mini", "answeredBy": Self.hub],
        ])], hub)
        var pushed = await updates.next()
        while pushed?.pool == nil { pushed = await updates.next() }
        viewModel.applyParity(try XCTUnwrap(pushed))

        XCTAssertEqual(viewModel.parity.live.pool?.availability, .standIn)
        XCTAssertEqual(viewModel.visibleFailover?.id, "mini:7")
        let suite = "i7-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        viewModel.dismissFailover("mini:7", defaults: defaults)
        XCTAssertNil(viewModel.visibleFailover)
        XCTAssertEqual(defaults.stringArray(forKey: GoatBotParityStore.dismissedFailoversKey), ["mini:7"])

        await emit([Self.status(["machine": Self.hub, "primary": "mini", "failover": ["id": "mini:8", "sleepingMachine": "mini"]])], hub)
        await sync(viewModel, hub)
        XCTAssertEqual(viewModel.visibleFailover?.id, "mini:8", "the next failover shows again")
        XCTAssertEqual(viewModel.parity.live.pool?.availability, .waiting)

        let member = await chat(hub, bot: "helper")
        XCTAssertNil(member.parity.live.pool, "the Pool answers for the main bot only")
    }

    func testThePrimaryComputerIsConfirmedThenSetAndGoesBackToAuto() async throws {
        let hub = try await hub([Self.status(["machine": Self.hub, "primarySet": "mini", "primary": "mini", "answering": "mini"])])
        hub.answer("pool_primary_set") { params in
            ["poolPrimary": (params["primary"] as? String).map { ["primarySet": $0] } ?? [:]]
        }
        let viewModel = await chat(hub)
        viewModel.pickPoolPrimary("mini")
        XCTAssertEqual(viewModel.parity.poolPhase, .idle, "the current choice changes nothing")
        viewModel.pickPoolPrimary(nil)
        XCTAssertEqual(viewModel.parity.poolPhase, .confirming(target: nil))
        XCTAssertTrue(hub.calls("pool_primary_set").isEmpty, "nothing is sent before Switch")

        await viewModel.setPoolPrimary(nil, previous: "mini")
        XCTAssertEqual(hub.calls("pool_primary_set").count, 1)
        XCTAssertEqual(hub.calls("pool_primary_set").first?.keys.contains("primary"), false, "Auto names no computer")
        XCTAssertEqual(viewModel.parity.poolPhase, .done(target: nil, previous: "mini", seen: "mini"))

        await emit([Self.status(["machine": Self.hub, "primary": Self.hub, "answering": Self.hub])], hub)
        await sync(viewModel, hub)
        XCTAssertEqual(viewModel.parity.poolPhase, .done(target: nil, previous: "mini", seen: nil))
        await emit([Self.status(["machine": Self.hub, "primarySet": "studio", "primary": "studio"])], hub)
        await sync(viewModel, hub)
        XCTAssertEqual(viewModel.parity.poolPhase, .idle, "a change made elsewhere replaces the old result")

        hub.refuse("pool_primary_set", "That machine is a worker.")
        await viewModel.setPoolPrimary("mini", previous: "studio")
        guard case .failed("mini", "studio", let message) = viewModel.parity.poolPhase else { return XCTFail("\(viewModel.parity.poolPhase)") }
        XCTAssertEqual(message?.contains("That machine is a worker."), true)
    }

    func testPoolChoicesPutThisComputerFirstAndKeepASleepingPrimary() {
        let brain = GoatBotPoolBrain(machine: "b", primarySet: "z", primary: "z")
        let choices = brain.choices([
            GoatBotPoolMachine(id: "a", name: "Air", isOnline: true), GoatBotPoolMachine(id: "b", name: "Studio", isOnline: true),
            GoatBotPoolMachine(id: "c", name: "Cube", isOnline: false), GoatBotPoolMachine(id: "z", name: "Mini", isOnline: false),
        ])
        XCTAssertEqual(choices.map(\.name), ["Studio", "Air", "Mini"])
        XCTAssertNil(GoatBotPoolBrain(wire: NSNull()))
    }

    // MARK: - P1-14: member editor

    func testTheMemberEditorSendsOnlyWhatChanged() async throws {
        let hub = try await hub([Self.status(nil, machines: true)])
        hub.answer("update_bot") { params in
            ["bot": ["botId": "helper", "role": "member", "name": params["name"] ?? "Helper", "sessionThreadId": "thr-helper",
                     "runtimeMode": params["runtimeMode"] ?? "auto"]]
        }
        let main = await chat(hub)
        XCTAssertFalse(main.canEditMember, "the main bot is edited in Bot settings")

        let viewModel = await chat(hub, bot: "helper")
        await viewModel.openMemberEditor()
        let opened = try XCTUnwrap(viewModel.parity.memberEditor)
        XCTAssertEqual(opened.profile.instructions, "Be brief")
        XCTAssertEqual(opened.profile.shape, "cat")
        XCTAssertTrue(opened.source.canChooseMachine)
        await viewModel.saveMember()
        XCTAssertNil(viewModel.parity.memberEditor)
        XCTAssertTrue(hub.calls("update_bot").isEmpty, "an untouched profile sends nothing")

        await viewModel.openMemberEditor()
        viewModel.editMember {
            $0.name = " Scribe "
            $0.finalConfirm = true
            $0.runtimeMode = "approval-required"
            $0.workMachineID = "mini"
        }
        await viewModel.saveMember()
        let sent = try XCTUnwrap(hub.calls("update_bot").first)
        XCTAssertEqual(sent["botId"] as? String, "helper")
        XCTAssertEqual(sent["name"] as? String, "Scribe")
        XCTAssertEqual(sent["finalConfirm"] as? Bool, true)
        XCTAssertEqual(sent["runtimeMode"] as? String, "approval-required")
        XCTAssertEqual(sent["defaultWorkMachineId"] as? String, "mini")
        for untouched in ["purpose", "instructions", "face"] { XCTAssertNil(sent[untouched], untouched) }
        XCTAssertEqual(viewModel.bot?.name, "Scribe", "the open chat takes the new name")
        XCTAssertEqual(viewModel.activeModelState?.configuration.runtimeMode, .approvalRequired, "the composer must not send the old mode back")
    }

    func testMemberFaceMachineAndFailures() async throws {
        let saved = GoatBotMemberProfile(name: "Helper", imagePath: "/api/bots/avatars/a.png", workMachineID: "mini")
        var edited = saved
        edited.imagePath = nil
        edited.shape = "star"
        edited.workMachineID = nil
        let changes = edited.changes(from: saved)
        XCTAssertEqual(Set(changes.keys), ["face", "defaultWorkMachineId"])
        XCTAssertTrue(changes["defaultWorkMachineId"] is NSNull, "the app default clears the bot's own machine")
        let face = try XCTUnwrap(changes["face"] as? [String: Any])
        XCTAssertEqual(face["shape"] as? String, "star")
        XCTAssertNil(face["imageUrl"])

        let hub = try await hub()
        hub.refuse("update_bot", "Name is taken.")
        let viewModel = await chat(hub, bot: "helper")
        await viewModel.openMemberEditor()
        XCTAssertEqual(viewModel.parity.memberEditor?.source.canChooseMachine, false, "an older host ignores the field, so it is not offered")
        viewModel.editMember { $0.name = "  " }
        XCTAssertEqual(viewModel.parity.memberEditor?.canSave, false)
        viewModel.editMember { $0.name = "Goat" }
        await viewModel.saveMember()
        XCTAssertEqual(viewModel.parity.memberEditor?.profile.name, "Goat", "a refused save keeps the edits")
        XCTAssertEqual(viewModel.parity.memberEditor?.error?.contains("Name is taken."), true)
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

    func testASentDraftOffersNoReply() async throws {
        let hub = try await hub()
        Self.answerProactive(hub, status: "sent")
        let viewModel = await chat(hub)
        await viewModel.loadBriefingDrafts()
        await viewModel.openDraftReply(try XCTUnwrap(viewModel.briefing?.items.first))
        XCTAssertNil(viewModel.parity.draftReply)
    }

    // MARK: - P1-16 and P1-17: pages and attachments

    func testOnlyAFinishedPageDrawsAndItDrawsOnce() {
        let page: [String: Any] = ["attachmentId": "att-page", "title": "Release report", "height": 420]
        let rows = Self.project([Self.htmlRenderLine(page), Self.htmlRenderLine(page), Self.htmlRenderLine(nil, seq: 3)]).rows
        XCTAssertEqual(rows.map(\.kind), [.htmlRender(GoatBotHtmlRenderRef(attachmentID: "att-page", title: "Release report", height: 420))])
    }

    func testAPageIsReadFromTheChatsOwnThread() async throws {
        let hub = try await hub()
        hub.answer("create_asset_url") { _ in ["assetUrl": ["url": "https://assets.goat.si/page.html", "expiresAt": 4_102_444_800_000]] }
        let viewModel = await chat(hub)
        let cache = ThreadFeedAttachmentURLCache()
        let asset = try await viewModel.loadHtmlRender("att-page", cache: cache)
        XCTAssertEqual(asset.url.absoluteString, "https://assets.goat.si/page.html")
        _ = try await viewModel.loadHtmlRender("att-page", cache: cache)
        XCTAssertEqual(hub.calls("create_asset_url").count, 1, "an address that still works is reused")
        XCTAssertTrue(Self.json(hub.calls("create_asset_url")[0]).contains(Self.chat))
        viewModel.forgetHtmlRender("att-page", cache: cache)
        _ = try await viewModel.loadHtmlRender("att-page", cache: cache)
        XCTAssertEqual(hub.calls("create_asset_url").count, 2)
    }

    func testAttachmentsReplaceTheirNamesButNotWords() throws {
        let photoOnly = try XCTUnwrap(Self.project([Self.sentLine("", attachments: [Self.photo])]).rows.first)
        XCTAssertEqual(photoOnly.text, "", "a photo's file name is an internal one")
        XCTAssertFalse(photoOnly.showsText)
        let worded = try XCTUnwrap(Self.project([Self.sentLine("Look", attachments: [Self.photo])]).rows.first)
        XCTAssertTrue(worded.showsText)

        let queued = Self.project([["seq": 1, "at": "2026-12-22T00:00:00Z", "type": "checkpoint", "fold": ["queuedInputs": [
            ["inputId": "in-9", "text": "Later", "source": ["kind": "user"], "attachments": [Self.photo]],
        ]]]]).rows
        XCTAssertEqual(queued.first?.attachments.map(\.id), ["att-photo"])
        XCTAssertEqual(queued.first?.delivery, .queued)
    }

    func testAttachmentsOpenOnTheMachineThatHoldsTheChat() async throws {
        let hub = try await hub()
        let viewModel = await chat(hub)
        XCTAssertEqual(viewModel.chatThreadRef, GoatThreadRef(environmentId: Self.hub, threadId: Self.chat))
        XCTAssertNotNil(viewModel.sentAttachmentLoader)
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

    func testARefusedChildAnswerUnlocksTheCard() async throws {
        let hub = try await hub([
            Self.card("thr-child", title: "Worker", status: "needs_approval", extra: ["launchedBy": ["kind": "launch", "threadId": Self.chat, "via": "thread_launch"]]),
            ["type": "inbox", "items": [Self.approvalItem("thr-child")]],
        ])
        hub.refuse("resolve_request", "Already answered.")
        let viewModel = await chat(hub)
        let child = try XCTUnwrap(viewModel.parity.live.childApprovals.first, "a launched thread is this chat's work too")
        await viewModel.respond(toChild: child, decision: .accept)
        XCTAssertFalse(viewModel.parity.childInFlight.contains(child.id))
        XCTAssertEqual(viewModel.parity.childErrors[child.id]?.contains("Already answered."), true)
    }

    // MARK: - P2-29: status lines

    func testStatusLinesNameOnlyWhatNeedsAttention() async throws {
        let providers: [String: Any] = ["type": "providers", "subId": "p", "providers": [
            ["instanceId": "codex", "driver": "codex", "label": "Codex", "ready": true, "models": [["id": "gpt-5.4", "label": "GPT-5.4"]]],
        ]]
        func main(_ model: String) -> [String: Any] {
            ["type": "bot_changed", "subId": "c", "bot": [
                "botId": "goat", "role": "main", "name": "GOAT", "sessionThreadId": Self.chat,
                "defaultModelSelection": ["instanceId": "codex", "model": model],
            ]]
        }
        let english = Locale(identifier: "en")
        let hub = try await hub([providers, main("gpt-5.4")])
        let viewModel = await chat(hub)
        XCTAssertEqual(viewModel.homeStatusLines(locale: english), [], "a bot that can work shows nothing")

        await emit([
            main("gpt-retired"),
            Self.card("thr-child", title: "Worker", status: "needs_approval", extra: ["parent": ["threadId": Self.chat]]),
            ["type": "inbox", "items": [Self.approvalItem("thr-child")]],
        ], hub)
        await sync(viewModel, hub)
        let lines = viewModel.homeStatusLines(locale: english)
        XCTAssertEqual(lines.map(\.text), ["Model unavailable: gpt-retired", "1 waiting for your approval"])
        XCTAssertEqual(lines.last?.action, .openChat)
        XCTAssertEqual(viewModel.homeStatusLines(locale: Locale(identifier: "ko")).last?.text, "승인 대기 1건")

        let member = await chat(hub, bot: "helper")
        XCTAssertEqual(member.parity.live.unavailableModel, "gpt-retired", "a member with no model of its own uses the main bot's")
    }

    func testAnOfflineHomeOffersAnotherComputer() async throws {
        let hub = try await hub()
        let viewModel = await chat(hub)
        var state = GoatBotParityState()
        state.isHomeOffline = true
        state.homeMove = GoatBotHomeMove(environmentID: Self.hub, label: "Mini")
        viewModel.applyParity(state)
        let line = try XCTUnwrap(viewModel.homeStatusLines(locale: Locale(identifier: "en")).first)
        XCTAssertEqual(line.text, "Home machine is offline (Studio Hub)")
        XCTAssertEqual(line.action, .moveHome(GoatBotHomeMove(environmentID: Self.hub, label: "Mini")))
        await viewModel.moveHome(to: try XCTUnwrap(state.homeMove))
        XCTAssertNotNil(viewModel.parity.homeMoveError, "a host without a Pool says why it cannot move")
        XCTAssertFalse(viewModel.parity.isMovingHome)
    }

    // MARK: - P2-30: held queue

    func testAHeldQueueOffersSendNowOnlyAfterTheGrace() async throws {
        let hub = try await hub([Self.card(Self.chat, title: "GOAT", status: "queued")])
        let viewModel = await chat(hub)
        XCTAssertTrue(viewModel.parity.live.isQueueHeld)
        XCTAssertFalse(viewModel.parity.isQueueStuck, "an ordinary message passes through the queue")
        await viewModel.sendQueuedNow()
        XCTAssertTrue(hub.calls("resume_queue").isEmpty)

        viewModel.applyParity(GoatBotParityState())
        viewModel.parity.queueGrace = .zero
        let stuck = expectation(description: "stuck")
        await sync(viewModel, hub)
        withObservationTracking { _ = viewModel.parity } onChange: { stuck.fulfill() }
        await fulfillment(of: [stuck], timeout: 10)
        await Task.yield()
        XCTAssertTrue(viewModel.parity.isQueueStuck)
        await viewModel.sendQueuedNow()
        XCTAssertEqual(hub.calls("resume_queue").map { $0["threadId"] as? String }, [Self.chat])
        XCTAssertFalse(viewModel.parity.queueFailed)

        hub.refuse("resume_queue", "Busy")
        await viewModel.sendQueuedNow()
        XCTAssertTrue(viewModel.parity.queueFailed)

        await emit([Self.card(Self.chat, title: "GOAT", status: "running", extra: ["activeRunId": "run-1", "appliedSeq": 6])], hub)
        await sync(viewModel, hub)
        XCTAssertFalse(viewModel.parity.isQueueStuck, "a run that reads the queue removes the strip")
    }

    func testAnotherChatStartsClean() async throws {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        var state = GoatBotParityState()
        state.unavailableModel = "gone"
        state.pool = GoatBotPoolBrain(machine: "a")
        viewModel.applyParity(state)
        viewModel.pickPoolPrimary("b")
        viewModel.selectChat(try XCTUnwrap(viewModel.chats.last { $0.id != viewModel.chatID }).id)
        XCTAssertEqual(viewModel.parity.live, GoatBotParityState())
        XCTAssertEqual(viewModel.parity.poolPhase, .idle)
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

    func testMovingAnOfflineHomeOpensTheBotOnTheNewComputer() async throws {
        let hub = try await hub([Self.status(["machine": Self.hub])])
        hub.answer("pool_primary_set") { ["poolPrimary": ["primarySet": $0["primary"] ?? ""]] }
        func main(_ machine: String) -> GoatBotFullBot {
            GoatBotFullBot(id: "\(machine)::goat", name: "GOAT", machineName: machine, machineID: machine, isConnected: true,
                           chats: [GoatBotChat(id: "chat-\(machine)", title: "GOAT")], isMain: true)
        }
        let service = ScriptedGoatBotService(bots: [main("old")])
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        viewModel.liveVoiceClient = hub.client
        viewModel.deferHomeLoad = true // as the route sets it
        await service.setBots([main("old"), main(Self.hub)])
        await viewModel.moveHome(to: GoatBotHomeMove(environmentID: Self.hub, label: "Studio Hub"))
        await GoatBotFullTestHarness.settle(viewModel)
        XCTAssertEqual(viewModel.bot?.machineID, Self.hub)
        XCTAssertEqual(viewModel.chatID, "chat-\(Self.hub)")
        XCTAssertNil(viewModel.parity.homeMoveError)
        XCTAssertFalse(viewModel.parity.isMovingHome)
        XCTAssertEqual(viewModel.homePhase, .loaded, "Home is open while it moves, so it loads the new computer's routines")
    }

    func testAPhotoOnlyMessageMeetsItsHostRowOnce() {
        func row(_ id: String, _ file: String, _ delivery: GoatBotDelivery = .sent) -> GoatBotChatRow {
            GoatBotChatRow(id: id, kind: .user, text: id.hasPrefix("local-") ? "" : file, createdAt: Date(), delivery: delivery, attachments: [
                ThreadMessageAttachment(id: "a-\(id)", kind: .image, name: file, mimeType: "image/jpeg", sizeBytes: 1),
            ])
        }
        let heic = GoatBotFullViewModel.reconcileOptimisticRows(
            existing: [row("local-1", "IMG_1.HEIC", .sending)], incoming: [row("in-1", "IMG_1.jpg")]
        )
        XCTAssertEqual(heic.map(\.id), ["in-1"], "the upload renames a HEIC photo")
        let addressed = GoatBotFullViewModel.reconcileOptimisticRows(
            existing: [row("local-bot-1", "photo.jpg", .sending)], incoming: [row("in-1", "photo.jpg")]
        )
        XCTAssertEqual(addressed.map(\.id), ["in-1", "local-bot-1"], "it goes to another bot's chat, so no row here is its copy")
    }

    func testAPageAfterTheLastWordsIsTheNewestActivity() async {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let at = Date(timeIntervalSinceReferenceDate: 100)
        viewModel.replaceRows([
            GoatBotChatRow(id: "b", kind: .bot, text: "Here", createdAt: at),
            GoatBotChatRow(id: "p", kind: .htmlRender(GoatBotHtmlRenderRef(attachmentID: "a", title: "Page", height: nil)), text: "Page",
                           createdAt: at.addingTimeInterval(5)),
            GoatBotChatRow(id: "u", kind: .user, text: "Thanks", createdAt: at.addingTimeInterval(9)),
        ])
        XCTAssertEqual(viewModel.latestConversationActivityDate, at.addingTimeInterval(5))
        XCTAssertEqual(GoatBotNewBelowTracker.botRowIDs(viewModel.rows), ["b", "p"], "a page that lands below counts as new")
    }

    func testTheModelLineReadsTheBotsOwnComputerAndTheProvidersState() async throws {
        func provider(_ status: String) -> [String: Any] {
            ["type": "providers", "subId": "p", "providers": [[
                "instanceId": "codex", "driver": "codex", "enabled": true,
                "probe": ["installed": true, "status": status, "auth": ["status": "authenticated"], "models": [["slug": "gpt-5.4", "name": "GPT-5.4"]]],
            ]]]
        }
        func main(_ model: String) -> [String: Any] {
            ["botId": "goat", "role": "main", "name": "GOAT", "sessionThreadId": Self.chat,
             "defaultModelSelection": ["instanceId": "codex", "model": model]]
        }
        let hub = try await hub([provider("ready"), ["type": "bot_changed", "subId": "c", "bot": main("gpt-5.4")]])
        let viewModel = await chat(hub)
        XCTAssertNil(viewModel.parity.live.unavailableModel)
        await emit([provider("error")], hub)
        await sync(viewModel, hub)
        XCTAssertEqual(viewModel.parity.live.unavailableModel, "GPT-5.4", "a provider that cannot run lists its models all the same")

        await emit([["type": "host_status", "poolOwner": [
            "v": 1, "phase": "ready", "clusterId": "cl-1", "nodeId": "env-cloud", "generation": "2", "rosterRevision": "3", "roster": ["main": "goat"],
        ], "poolMain": ["nodeId": "env-cloud", "botId": "goat"]]], hub)
        hub.client.frames.botSettings.replaceRemoteHubBotProfiles(
            transportEnvironmentID: Self.hub, hubNodeID: "env-cloud", botObjects: [main("cloud-only")]
        )
        XCTAssertNotNil(try hub.client.confirmedBotTarget("env-cloud::goat").remoteMachine)
        let relayed = await hub.client.goatBotParityState(botID: "env-cloud::goat", chatID: Self.chat)
        XCTAssertNil(relayed.unavailableModel, "this computer's catalog says nothing about the Hub's models")
    }

    func testAQueuedPhotoMessageIsNotEditedIntoText() async throws {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let photo = ThreadMessageAttachment(id: "att-photo", kind: .image, name: "desk.png", mimeType: "image/png", sizeBytes: 2_048)
        let rows = [
            GoatBotChatRow(id: "in-1", kind: .user, text: "Look", createdAt: Date(), delivery: .queued, attachments: [photo]),
            GoatBotChatRow(id: "in-2", kind: .user, text: "Words", createdAt: Date(), delivery: .queued),
        ]
        viewModel.replaceRows(rows)
        XCTAssertFalse(GoatBotUserBubbleView.actions(for: rows[0], viewModel: viewModel).contains(.edit), "editing would drop the photo")
        XCTAssertTrue(GoatBotUserBubbleView.actions(for: rows[1], viewModel: viewModel).contains(.edit))
    }

    func testAPhotoShowsWhileItsMessageIsSentAndAfterItFails() async throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("i7-\(UUID().uuidString).png")
        try Data([1, 2, 3]).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        viewModel.enqueueMessage("", attachments: [ComposerAttachmentItem(
            id: "pick-1", fileName: "desk.png", mimeType: "image/png", sizeLabel: "3 B", localURI: file.absoluteString
        )])
        let row = try XCTUnwrap(viewModel.rows.last)
        XCTAssertEqual(row.attachments.map(\.name), ["desk.png"])
        XCTAssertEqual(row.attachments.first?.sizeBytes, 3)
        XCTAssertFalse(row.showsText, "a photo alone draws no empty bubble")
        let shown = try XCTUnwrap(row.attachments.first)
        let loader = try XCTUnwrap(viewModel.sentAttachmentLoader)
        let bytes = try await loader.loadSentAttachment(thread: GoatThreadRef(environmentId: "e", threadId: "t"), attachment: shown)
        XCTAssertEqual(bytes, Data([1, 2, 3]), "read from the phone, since the host may not have it")
    }

    func testAPhoneThatCannotWriteSettingsIsNotOfferedADraftReply() async throws {
        let hub = try await hub([["type": "phone_hello", "environmentId": Self.hub, "label": "Studio Hub", "trustLevel": "owner",
                                  "scopes": ["orchestration:read", "orchestration:operate"]]])
        Self.answerProactive(hub)
        let viewModel = await chat(hub)
        await viewModel.loadBriefingDrafts()
        await viewModel.openDraftReply(try XCTUnwrap(viewModel.briefing?.items.first))
        XCTAssertNil(viewModel.parity.draftReply, "the host refuses the approval to this phone")
    }

    func testAFailedPageIsNotDrawnAndAnUnreadPageCounts() {
        let page: [String: Any] = ["attachmentId": "att-page", "title": "Release report"]
        XCTAssertEqual(Self.project([Self.htmlRenderLine(page, status: "failed")]).rows, [])
        var failed = Self.htmlRenderLine(page)
        failed["item"] = (failed["item"] as? [String: Any])?.merging(["outputMeta": ["htmlRender": page, "isError": true]]) { $1 }
        XCTAssertEqual(Self.project([failed]).rows, [])

        let at = Date(timeIntervalSinceReferenceDate: 100)
        let rows = [GoatBotChatRow(
            id: "p", kind: .htmlRender(GoatBotHtmlRenderRef(attachmentID: "a", title: "Page", height: nil)), text: "Page", createdAt: at
        )]
        XCTAssertEqual(goatBotUnreadMark(rows: rows, readUpTo: at.addingTimeInterval(-1), newestAtOpen: at)?.count, 1)
    }

    func testTheScreenFollowsTheHostWhileItIsOpen() async throws {
        let hub = try await hub()
        let viewModel = await chat(hub)
        let following = Task { await viewModel.followParity() }
        defer { following.cancel() }
        let changed = expectation(description: "pool")
        withObservationTracking { _ = viewModel.parity } onChange: { changed.fulfill() }
        await emit([Self.status(["machine": Self.hub, "primary": Self.hub, "answering": Self.hub])], hub)
        await fulfillment(of: [changed], timeout: 10)
        await Task.yield()
        XCTAssertNotNil(viewModel.parity.live.pool)
        let screen = try Self.source("Features/Bots/Chat/GoatBotChatView.swift")
        XCTAssertTrue(screen.contains("await viewModel.followParity()"))
        XCTAssertTrue(screen.contains(".modifier(GoatBotDraftReplyPresentation("))
        XCTAssertTrue(try Self.source("Features/Bots/Chat/GoatBotBriefingCardView.swift").contains("await viewModel.loadBriefingDrafts()"))
    }
}

private extension ScriptedGoatBotService {
    func setBots(_ next: [GoatBotFullBot]) { bots = next }
}
