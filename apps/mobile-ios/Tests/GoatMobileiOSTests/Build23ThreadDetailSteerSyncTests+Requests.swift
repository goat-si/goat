import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#endif

/// Build 23 L5 request cards: decline with feedback (B01), handoff details and computer use grant (I02, B11),
/// approval choices and dead requests (I03), child requests in the parent (I04) and option previews (I15).
@MainActor
final class Build23ThreadDetailSteerSyncRequestTests: XCTestCase {
    // MARK: - B01 Decline with feedback

    func testDeclineWithFeedbackAnswersTheOpenApprovalWithTheTypedText() async {
        let spy = RequestSpyClient(messages: [approvalMessage("appr-1", supportsFeedback: true)])
        let model = await loadedModel(spy)
        model.draftText = "  Use the staging database  "

        let sent = await model.sendDraft()

        XCTAssertTrue(sent)
        XCTAssertEqual(spy.events, ["feedback thr-parent mac-studio appr-1: Use the staging database"])
        XCTAssertEqual(model.draftText, "")
        XCTAssertTrue(ThreadPendingRequests.approvals(in: model.messages).isEmpty, "the approval must not stay open")
    }

    func testDeclineWithFeedbackSendsAMentionLikeAMessageDoes() async {
        let spy = RequestSpyClient(messages: [approvalMessage("appr-1", supportsFeedback: true)])
        let model = await loadedModel(spy)
        let draft = "Check it in [Browser](goat-context://v1/capability/capability_browser)"
        model.draftText = draft

        let sent = await model.sendDraft()

        XCTAssertTrue(sent)
        XCTAssertEqual(spy.events, ["feedback thr-parent mac-studio appr-1: \(ComposerContextSerializer.prepareForSend(text: draft).text)"])
        XCTAssertEqual(model.draftText, "")
    }

    func testFailedFeedbackKeepsTheTextAndTheApprovalOpen() async {
        let spy = RequestSpyClient(messages: [approvalMessage("appr-1", supportsFeedback: true)])
        spy.failResponses = "Host refused the answer"
        let model = await loadedModel(spy)
        model.draftText = "Use the staging database"

        let sent = await model.sendDraft()

        XCTAssertFalse(sent)
        XCTAssertEqual(model.draftText, "Use the staging database")
        XCTAssertTrue(model.sendErrorMessage?.contains("Host refused the answer") == true, "\(model.sendErrorMessage ?? "nil")")
        XCTAssertEqual(ThreadPendingRequests.approvals(in: model.messages).map(\.decisionID), ["appr-1"])
        XCTAssertFalse(spy.events.contains { $0.hasPrefix("dispatch") }, "the text must not go out as a plain message")
    }

    func testApprovalsWithoutFeedbackAreDeclinedBeforeTheMessageIsSent() async {
        let spy = RequestSpyClient(messages: [
            approvalMessage("appr-dead", supportsFeedback: false, canRespond: false),
            approvalMessage("appr-live", supportsFeedback: false),
        ])
        let model = await loadedModel(spy)
        model.draftText = "Do something else"

        let sent = await model.sendDraft()

        XCTAssertTrue(sent)
        XCTAssertEqual(spy.events, ["approval thr-parent mac-studio appr-live: deny", "dispatch Do something else"])
    }

    func testARequestTheHostAlreadySettledDoesNotBlockTheMessage() async {
        let spy = RequestSpyClient(messages: [approvalMessage("appr-1", supportsFeedback: false)])
        spy.failResponses = "request is not open"
        let model = await loadedModel(spy)
        model.draftText = "Carry on"

        let sent = await model.sendDraft()

        XCTAssertTrue(sent)
        XCTAssertEqual(spy.events, ["dispatch Carry on"])
    }

    func testFeedbackWithAttachmentsIsRefusedAndKeepsTheDraft() async {
        let spy = RequestSpyClient(messages: [approvalMessage("appr-1", supportsFeedback: true)])
        let model = await loadedModel(spy)
        model.draftText = "See this"
        model.stagedAttachments = [ComposerAttachmentItem(id: "att-1", fileName: "notes.txt", mimeType: "text/plain", sizeLabel: "1 KB", localURI: "")]

        let sent = await model.sendDraft()

        XCTAssertFalse(sent)
        XCTAssertEqual(spy.events, [])
        XCTAssertEqual(model.draftText, "See this")
        XCTAssertEqual(model.stagedAttachments.map(\.id), ["att-1"])
        XCTAssertNotNil(model.sendErrorMessage)
    }

    func testLiveClientSendsDeclineWithTheFeedbackOnTheWire() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let client = try await connectedLiveClient(bridge)
        let feedback = try XCTUnwrap(client as Any as? any ThreadApprovalFeedbackClient)

        try await feedback.declineThreadApprovalRequest(
            threadID: "env-hub::thr-1", machineID: "env-hub", requestID: "req-1", feedback: "Not that file"
        )

        let rpc = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "resolve_request" })
        let params = try XCTUnwrap(json(rpc.paramsJSON))
        XCTAssertEqual(params["threadId"] as? String, "thr-1")
        XCTAssertEqual(params["requestId"] as? String, "req-1")
        XCTAssertEqual(params["outcome"] as? String, "decline")
        XCTAssertEqual(params["text"] as? String, "Not that file")
    }

    func testTheWrappingClientsForwardTheNewRequestCalls() {
        for type in [CutoverGatedGoatCoreClient.self, DeferredLiveGoatCoreClient.self, LiveGoatCoreClient.self] as [Any.Type] {
            XCTAssertTrue(type is any ThreadApprovalFeedbackClient.Type, "\(type) feedback")
            XCTAssertTrue(type is any ThreadHandoffHumanClient.Type, "\(type) handoff")
            XCTAssertTrue(type is any ThreadChildRequestsClient.Type, "\(type) child cards")
        }
    }

    // MARK: - I03 Approval choices and dead requests

    private let choiceItem: [String: Any] = [
        "id": "item-a", "type": "approval_request", "requestId": "req-a", "requestKind": "command",
        "prompt": "rm -rf build", "options": [
            ["decision": "accept", "label": "Delete it", "warning": "This removes the build folder."],
            ["decision": "decline", "label": "Keep it"],
            ["decision": "someday", "label": "Unknown choice"],
        ],
    ]
    private let openedApproval: [String: Any] = [
        "type": "request.opened", "requestId": "req-a", "kind": "approval", "itemId": "item-a", "runId": "run-1",
        "summary": "Run rm -rf build",
    ]

    private func completedLine(_ item: [String: Any], seq: Int) -> [String: Any] {
        ["type": "item.completed", "seq": seq, "runId": "run-1", "item": item]
    }

    private func sequenced(_ line: [String: Any], _ seq: Int) -> [String: Any] {
        var out = line
        out["seq"] = seq
        return out
    }

    private func project(_ lines: [[String: Any]]) throws -> [ThreadMessageItem] {
        let data = try JSONSerialization.data(withJSONObject: ["page": ["lines": lines]])
        return LiveGoatCoreClientProjections.projectThreadPage(
            json: String(decoding: data, as: UTF8.self), activeMarkdownOverride: nil
        ).messages
    }

    func testLiveParserFillsChoicesAndWarningsInEitherLineOrder() throws {
        let expected = [
            ThreadApprovalOption(decision: .accept, label: "Delete it", warning: "This removes the build folder."),
            ThreadApprovalOption(decision: .decline, label: "Keep it"),
        ]
        for lines in [
            [completedLine(choiceItem, seq: 1), sequenced(openedApproval, 2)],
            [sequenced(openedApproval, 1), completedLine(choiceItem, seq: 2)],
        ] {
            let card = try XCTUnwrap(ThreadPendingRequests.approvals(in: try project(lines)).first)
            XCTAssertEqual(card.options, expected)
            XCTAssertTrue(card.canRespond)
            XCTAssertTrue(card.supportsFeedback, "a live GOAT 2 request takes feedback")
        }
    }

    func testSharedRequestParserUsedByTheCoreProjectionKeepsChoicesAndDeadState() throws {
        // The core-projected path hands the parser the bare item (no `item` key) and the request.opened line.
        var item = choiceItem
        item["canRespond"] = false
        var messages: [ThreadMessageItem] = []
        let fromItem = try XCTUnwrap(LiveGoatCoreClientProjections.parseInlineApproval(item, typeTag: "approval_request"))
        LiveGoatCoreClientProjections.attachInlineApproval(fromItem, createdAt: nil, updatedAt: nil, into: &messages)
        let fromOpened = try XCTUnwrap(LiveGoatCoreClientProjections.parseInlineApproval(openedApproval, typeTag: "request.opened"))
        LiveGoatCoreClientProjections.attachInlineApproval(fromOpened, createdAt: nil, updatedAt: nil, into: &messages)

        let card = try XCTUnwrap(messages.compactMap(\.inlineApproval).first)
        XCTAssertEqual(card.options.map(\.label), ["Delete it", "Keep it"])
        XCTAssertEqual(card.summary, "Run rm -rf build")
        XCTAssertFalse(card.canRespond)
        XCTAssertFalse(card.supportsFeedback)
    }

    func testDeadApprovalStaysDeadAndOffersNoChoice() throws {
        var dead = openedApproval
        dead["responseCapability"] = ["type": "not_resumable"]
        let messages = try project([sequenced(dead, 1), completedLine(choiceItem, seq: 2)])
        let card = try XCTUnwrap(ThreadPendingRequests.approvals(in: messages).first)
        XCTAssertFalse(card.canRespond)
        XCTAssertEqual(card.offeredOptions(fallback: ThreadApprovalPresentation.defaultOptions), [])

        let restored = try project([["type": "checkpoint", "seq": 9, "fold": ["openRequests": [dead]]]])
        XCTAssertEqual(restored.compactMap(\.inlineApproval).first?.canRespond, false)
    }

    func testDeadQuestionStaysDeadAfterARicherCopy() throws {
        let opened: [String: Any] = [
            "type": "request.opened", "seq": 1, "requestId": "req-q", "kind": "question", "itemId": "item-q",
            "runId": "run-1", "summary": "Pick one", "canRespond": false,
        ]
        let item: [String: Any] = [
            "id": "item-q", "type": "user_input_request", "requestId": "req-q",
            "questions": [["id": "q1", "header": "", "question": "Pick one", "options": [["label": "A", "description": "A"]]]],
        ]
        let ask = try XCTUnwrap(ThreadPendingRequests.questions(in: try project([opened, completedLine(item, seq: 2)])).first)
        XCTAssertEqual(ask.questions.first?.options.map(\.label), ["A"])
        XCTAssertFalse(ask.canRespond)
    }

    func testCodeCellApprovalOffersTheSingleCallOnly() throws {
        var opened = openedApproval
        opened["codeCellApproval"] = ["cellId": "cell-1"]
        let card = try XCTUnwrap(ThreadPendingRequests.approvals(in: try project([sequenced(opened, 1)])).first)
        XCTAssertEqual(
            card.offeredOptions(fallback: ThreadApprovalPresentation.defaultOptions).map(\.label), ["Allow once", "Decline"]
        )
    }

    func testResolvingAnApprovalKeepsItsChoices() throws {
        let resolved: [String: Any] = ["type": "request.resolved", "seq": 3, "requestId": "req-a", "outcome": "decline"]
        let messages = try project([completedLine(choiceItem, seq: 1), sequenced(openedApproval, 2), resolved])
        let card = try XCTUnwrap(messages.compactMap(\.inlineApproval).first)
        XCTAssertEqual(card.resolutionLabel, "Denied")
        XCTAssertEqual(card.options.map(\.label), ["Delete it", "Keep it"])
    }

    // MARK: - I15 Question previews

    func testQuestionOptionsKeepTheirPreview() throws {
        let preview = "    indented code\n\n**bold**"
        let item: [String: Any] = [
            "id": "item-q", "type": "user_input_request", "requestId": "req-q",
            "questions": [["id": "q1", "header": "", "question": "Which layout?", "options": [
                ["label": "Grid", "description": "Two columns", "preview": preview],
                ["label": "List", "description": "One column"],
            ]]],
        ]
        let ask = try XCTUnwrap(ThreadPendingRequests.questions(in: try project([completedLine(item, seq: 1)])).first)
        XCTAssertEqual(ask.questions.first?.options.map(\.preview), [preview, nil])
    }

    // MARK: - I04 Child requests in the parent

    func testWaitingDescendantsFollowSubagentLineageOnTheSameMachine() {
        let cards = [
            card("mac-studio::thr-parent", parent: nil, status: .working),
            card("mac-studio::thr-child", parent: "thr-parent", status: .working),
            card("mac-studio::thr-grandchild", parent: "thr-child", status: .input),
            card("mac-studio::thr-asking", parent: "thr-parent", status: .approval),
            card("mac-studio::thr-other", parent: "thr-elsewhere", status: .approval),
            card("mac-mini::thr-same-id", parent: "thr-parent", status: .approval, machine: "mac-mini"),
        ]
        let waiting = ThreadChildRequestSelection.waitingDescendants(
            parentThreadID: "mac-studio::thr-parent", environmentIDs: ["mac-studio"], in: cards
        )
        XCTAssertEqual(Set(waiting.map(\.id)), ["mac-studio::thr-asking", "mac-studio::thr-grandchild"])
    }

    func testLiveClientReadsAChildOnceWithoutSubscribingToIt() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { method, _ in
            guard method == "read_page" else { return (true, "{}", nil) }
            return (true, #"{"type":"page","threadId":"thr-child","hasMore":false,"lines":[{"type":"request.opened","seq":1,"requestId":"appr-child","kind":"approval","summary":"Run swift test"}]}"#, nil)
        }
        let client = try await connectedLiveClient(bridge)
        let reader = try XCTUnwrap(client as Any as? any ThreadChildRequestsClient)
        let subscriptionsBefore = bridge.subscribedTopics.count

        let messages = try await reader.childThreadMessages(threadID: "env-hub::thr-child", machineID: "env-hub")

        XCTAssertEqual(ThreadPendingRequests.approvals(in: messages).map(\.decisionID), ["appr-child"])
        let rpc = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "read_page" })
        XCTAssertEqual(json(rpc.paramsJSON)?["threadId"] as? String, "thr-child")
        XCTAssertEqual(bridge.subscribedTopics.count, subscriptionsBefore)
    }

    func testParentAnswersAChildApprovalOnTheChildThreadAndMachine() async throws {
        let spy = RequestSpyClient(messages: [])
        spy.cards = [card("mac-studio::thr-child", parent: "thr-parent", status: .approval)]
        spy.childMessages["mac-studio::thr-child"] = [approvalMessage("appr-child", supportsFeedback: true)]
        let model = await loadedModel(spy)
        let children = ThreadChildRequestsModel()

        await children.refresh(for: model)
        let approval = try XCTUnwrap(children.approvals.first)
        XCTAssertEqual(approval.title, "Title mac-studio::thr-child")
        XCTAssertFalse(model.hasOpenApproval, "a child approval does not take over the parent composer")

        await children.respond(approval, action: .approve, for: model)

        XCTAssertEqual(spy.events, ["approval mac-studio::thr-child mac-studio appr-child: approve"])
        XCTAssertTrue(children.approvals.isEmpty)
    }

    func testParentAnswersAChildQuestionAndKeepsAFailureVisible() async throws {
        let spy = RequestSpyClient(messages: [])
        spy.cards = [card("mac-studio::thr-child", parent: "thr-parent", status: .input)]
        spy.childMessages["mac-studio::thr-child"] = [questionMessage("ask-child")]
        let model = await loadedModel(spy)
        let children = ThreadChildRequestsModel()
        await children.refresh(for: model)
        let question = try XCTUnwrap(children.questions.first)

        spy.failResponses = "Child host is offline"
        await children.answer(question, answers: ["q1": .text("A")], for: model)
        XCTAssertEqual(children.questions.map(\.id), [question.id])
        XCTAssertTrue(children.errorsByID[question.id]?.contains("Child host is offline") == true)
        XCTAssertFalse(children.busyIDs.contains(question.id))

        spy.failResponses = nil
        await children.answer(question, answers: ["q1": .text("A")], for: model)
        XCTAssertEqual(spy.events, ["question mac-studio::thr-child mac-studio ask-child"])
        XCTAssertTrue(children.questions.isEmpty)
    }

    // MARK: - I02 / B11 Human handoff

    #if canImport(AppKit)
    /// The wiring, not just the model: showing the pending card slot reads the waiting child and draws its card.
    func testThePendingCardSlotReadsAndDrawsAWaitingChild() async throws {
        let spy = RequestSpyClient(messages: [])
        spy.cards = [card("mac-studio::thr-child", parent: "thr-parent", status: .approval)]
        spy.childMessages["mac-studio::thr-child"] = [approvalMessage("appr-child", supportsFeedback: true)]
        let model = await loadedModel(spy)
        let host = NSHostingView(rootView: ThreadPendingRequestsView(viewModel: model).environment(\.goatPalette, .light).frame(width: 390))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 390, height: 700), styleMask: [.borderless], backing: .buffered, defer: true)
        window.contentView = host

        for _ in 0..<200 where host.fittingSize.height < 100 {
            host.layoutSubtreeIfNeeded()
            try await Task.sleep(for: .milliseconds(20))  // discipline-allow: test-fixed-sleep bounded poll
        }

        XCTAssertEqual(spy.childReads, ["mac-studio::thr-child"])
        XCTAssertGreaterThan(host.fittingSize.height, 100)
    }
    #endif

    func testTakingAHandoffOverKeepsTheLinkCodeAndCommand() async {
        let handoff = ThreadHumanHandoffCard(decisionID: "hand-1", title: "Sign in", target: .browser)
        let spy = RequestSpyClient(messages: [message("m-h", handoff: handoff)])
        spy.human = InboxHandoffHuman(
            location: "Browser tab", url: "https://example.test/device", userCode: "AB-12", command: "gh auth login"
        )
        let model = await loadedModel(spy)

        await model.respondToHumanHandoff(decisionID: "hand-1", action: .review)
        XCTAssertEqual(model.handoffHuman(decisionID: "hand-1"), spy.human)
        XCTAssertEqual(spy.human?.addsDetail(to: handoff), true)
        XCTAssertFalse(InboxHandoffHuman(location: "Sign in").addsDetail(to: handoff), "only repeats the card's title")
        await model.refreshSilently()
        XCTAssertEqual(model.handoffHuman(decisionID: "hand-1"), spy.human, "a refresh keeps what the host sent")

        await model.respondToHumanHandoff(decisionID: "hand-1", action: .decline)
        XCTAssertNil(model.handoffHuman(decisionID: "hand-1"), "nothing is kept once the step is over")
    }

    func testLiveTakeOverReadsWhatTheHostSent() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _, _ in
            (true, #"{"handoffTakeOver":{"requestId":"h1","takenOver":true,"human":{"location":"Terminal","url":"https://example.test/device","userCode":"AB-12","command":"gh auth login"}}}"#, nil)
        }
        let client = try await connectedLiveClient(bridge)
        let opener = try XCTUnwrap(client as Any as? any ThreadHandoffHumanClient)

        let human = try await opener.openThreadHumanHandoff(threadID: "env-hub::thr-1", requestID: "h1", fallbackLocation: "Fallback")

        XCTAssertEqual(human, InboxHandoffHuman(
            location: "Terminal", url: "https://example.test/device", userCode: "AB-12", command: "gh auth login"
        ))
        XCTAssertEqual(bridge.recordedRPCs.last?.method, "handoff_take_over")
    }

    private func grantLine(expiresAt: Date, state: String = "completed") -> [String: Any] {
        completedLine([
            "id": "item-g", "type": "human_handoff",
            "handoff": [
                "handoffId": "grant-1", "kind": "approval", "title": "Allow computer use", "reason": "Fill the form",
                "state": state, "expiresAt": ISO8601DateFormatter().string(from: expiresAt),
                "target": ["environmentId": "mac-studio", "path": "computer_use.grant"],
            ],
        ], seq: 1)
    }

    func testApprovedComputerUseGrantStaysOnScreenWhileItLasts() throws {
        let now = Date()
        let live = try project([grantLine(expiresAt: now.addingTimeInterval(600))])
        let card = try XCTUnwrap(ThreadPendingRequests.humanHandoffs(in: live).first)
        XCTAssertEqual(card.targetPath, "computer_use.grant")
        XCTAssertNotNil(card.computerUseGrantLiveUntil(now: now))
        XCTAssertNil(card.computerUseGrantLiveUntil(now: now.addingTimeInterval(601)))

        let ended = try project([grantLine(expiresAt: now.addingTimeInterval(-60))])
        XCTAssertTrue(ThreadPendingRequests.humanHandoffs(in: ended).isEmpty)
        let declined = try project([grantLine(expiresAt: now.addingTimeInterval(600), state: "declined")])
        XCTAssertTrue(ThreadPendingRequests.humanHandoffs(in: declined).isEmpty)
    }

    func testEndComputerUseCancelsTheGrantOnTheHost() async throws {
        let spy = RequestSpyClient(messages: try project([grantLine(expiresAt: Date().addingTimeInterval(600))]))
        let model = await loadedModel(spy)

        let ended = await model.respondToHumanHandoff(decisionID: "grant-1", action: .cancel)

        XCTAssertTrue(ended)
        XCTAssertEqual(spy.events, ["handoff thr-parent grant-1: cancel"])
    }

    // MARK: - Fixtures

    private func approvalMessage(_ id: String, supportsFeedback: Bool, canRespond: Bool = true) -> ThreadMessageItem {
        message("m-\(id)", approval: ThreadInlineApprovalCard(
            decisionID: id, title: "Run a command", summary: "swift test", requiresBiometricApproval: false,
            canRespond: canRespond, supportsFeedback: supportsFeedback
        ))
    }

    private func questionMessage(_ id: String) -> ThreadMessageItem {
        message("m-\(id)", ask: ThreadAskRequestCard(decisionID: id, questions: [
            ThreadUserInputQuestion(id: "q1", header: "", question: "Pick one", options: [ThreadUserInputOption(label: "A")]),
        ]))
    }

    private func message(
        _ id: String, approval: ThreadInlineApprovalCard? = nil, ask: ThreadAskRequestCard? = nil,
        handoff: ThreadHumanHandoffCard? = nil
    ) -> ThreadMessageItem {
        ThreadMessageItem(
            id: id, role: .assistant, authorLabel: "GOAT", body: "", timestampLabel: "", isStreaming: false,
            inlineApproval: approval, askRequest: ask, humanHandoff: handoff
        )
    }

    private func card(_ id: String, parent: String?, status: ThreadListStatus, machine: String = "mac-studio") -> ThreadSummary {
        ThreadSummary(
            id: id, title: "Title \(id)", projectName: "goat", machineName: machine, previewText: "",
            runState: status.runState, unreadCount: 0, isPinned: false, machineID: machine, status: status,
            parentThreadID: parent
        )
    }

    private func loadedModel(_ spy: RequestSpyClient) async -> ThreadDetailViewModel {
        let model = ThreadDetailViewModel(threadID: "thr-parent", machineID: "mac-studio", client: spy)
        await model.load()
        return model
    }

    private func json(_ raw: String?) -> [String: Any]? {
        raw.flatMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any] }
    }

    private func connectedLiveClient(_ bridge: FakeNativeClientBridge) async throws -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-hub", nodeID: "node-hub-123456789012345678", displayName: "Studio Hub",
                remoteNoisePubB64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", relays: ["wss://relay.invalid"],
                direct: [], hostAddress: "wss://relay.invalid", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        store.saveActiveMachineID("env-hub")
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-hub", socketID: socketID, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        return client
    }
}

private final class RequestSpyClient: GoatCoreClientForwarding, ThreadDetailResendActionsClient,
    ThreadDetailParityActionsClient, ThreadApprovalFeedbackClient, ThreadHandoffHumanClient, ThreadChildRequestsClient,
    @unchecked Sendable {
    let base = PreviewGoatCoreClient()
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    private let lock = NSLock()
    private var parentMessages: [ThreadMessageItem]
    var childMessages: [String: [ThreadMessageItem]] = [:]
    var cards: [ThreadSummary] = []
    var human: InboxHandoffHuman?
    var failResponses: String?
    private(set) var events: [String] = []
    private(set) var childReads: [String] = []

    init(messages: [ThreadMessageItem]) { parentMessages = messages }

    private func record(_ event: String, resolving requestID: String? = nil) throws {
        try lock.withLock {
            // Only answers to requests fail: a plain message would still go out.
            if let failResponses, requestID != nil { throw GoatCoreError.rpcFailure(message: failResponses) }
            events.append(event)
            guard let requestID else { return }
            func keep(_ item: ThreadMessageItem) -> Bool {
                item.inlineApproval?.decisionID != requestID && item.askRequest?.decisionID != requestID
            }
            parentMessages = parentMessages.filter(keep)
            childMessages = childMessages.mapValues { $0.filter(keep) }
        }
    }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        let messages = lock.withLock { childMessages[threadID] ?? parentMessages }
        return ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: threadID, title: "Parent", projectName: "goat", machineName: "mac-studio", previewText: "",
                runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-studio"
            ),
            messages: messages, activeModelLabel: "Codex"
        )
    }

    func threadCards() async throws -> [ThreadSummary] { lock.withLock { cards } }

    func childThreadMessages(threadID: String, machineID: String?) async throws -> [ThreadMessageItem] {
        lock.withLock {
            childReads.append(threadID)
            return childMessages[threadID] ?? []
        }
    }

    func dispatchMessage(
        threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?,
        dispatchMode: ComposerDispatchMode, clientRequestID: String
    ) async throws -> ComposerDispatchResult {
        try record("dispatch \(text)")
        let sent = ThreadMessageItem(id: "sent", role: .user, authorLabel: "You", body: text, timestampLabel: "", isStreaming: false)
        return ComposerDispatchResult(message: sent, runState: .idle)
    }

    func declineThreadApprovalRequest(threadID: String, machineID: String?, requestID: String, feedback: String) async throws {
        try record("feedback \(threadID) \(machineID ?? "-") \(requestID): \(feedback)", resolving: requestID)
    }

    func resolveThreadApprovalRequest(threadID: String, machineID: String?, requestID: String, action: InboxDecisionAction) async throws {
        try record("approval \(threadID) \(machineID ?? "-") \(requestID): \(action)", resolving: requestID)
    }

    func answerThreadQuestionRequest(
        threadID: String, machineID: String?, requestID: String, answers: [String: ThreadUserInputAnswer]
    ) async throws {
        try record("question \(threadID) \(machineID ?? "-") \(requestID)", resolving: requestID)
    }

    func dismissThreadQuestionRequest(threadID: String, machineID: String?, requestID: String) async throws {
        try record("dismiss \(threadID) \(machineID ?? "-") \(requestID)", resolving: requestID)
    }

    func resolveThreadResendRequest(threadID: String, machineID: String?, requestID: String, outcome: ThreadResendOutcome) async throws {}

    func updateThreadComposerConfiguration(
        threadID: String, machineID: String?, configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration { configuration }

    func openThreadHumanHandoff(threadID: String, requestID: String, fallbackLocation: String) async throws -> InboxHandoffHuman {
        lock.withLock { human } ?? InboxHandoffHuman(location: fallbackLocation)
    }

    func respondThreadHumanHandoff(threadID: String, requestID: String, response: InboxHandoffResponse) async throws {
        guard response != .review else { return }
        try record("handoff \(threadID) \(requestID): \(response)")
    }

    func completeHumanHandoff(threadID: String, requestID: String) async throws {}
    func dismissUsageLimitRecovery(threadID: String, requestID: String) async throws {}
    func answerThreadSecretRequest(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind
    ) async throws {}
}
