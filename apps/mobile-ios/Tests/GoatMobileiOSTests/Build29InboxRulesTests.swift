import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 29: the Inbox takes its rules from the shared core. A phone paired with a hub and with the computer that asks.
@MainActor
final class Build29InboxRulesTests: XCTestCase {
    private typealias Host = Build27InboxHost
    private nonisolated static let ownerEnv = "env-b29-owner"
    private nonisolated static let ownerNode = Build27InboxHost.workerNode

    private struct Pair {
        let client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, sockets: [String: String], server: Build27InboxHost.Server

        func list(_ environmentID: String, _ items: [[String: Any]]) async {
            bridge.emitInboundFrame(
                environmentID: environmentID, socketID: sockets[environmentID] ?? "",
                rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "inbox", "items": items])
            )
            await client.waitForDrainIdle()
        }

        func sent(_ method: String = "resolve_request") -> [(environmentID: String, params: [String: Any])] {
            bridge.recordedRPCs.filter { $0.method == method }
                .map { ($0.environmentID, LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) ?? [:]) }
        }
    }

    private func pair() async throws -> Pair {
        let bridge = FakeNativeClientBridge(), store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let computers = [(Host.hubEnv, Host.hubNode, "Home Hub"), (Self.ownerEnv, Self.ownerNode, "macmini")]
        store.savePairedMachines(computers.map { env, node, name in
            PersistedPairedMachineRecord(
                environmentID: env, nodeID: node, displayName: name, remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
                relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            )
        })
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        var sockets: [String: String] = [:]
        for (env, node, _) in computers { sockets[env] = bridge.openedSockets.first { $0.nodeID == node }?.socketID ?? "sock-\(env)" }
        bridge.triggerWake(with: NativeChangeBatch(changes: computers.map {
            .socketStateChanged(environmentID: $0.0, socketID: sockets[$0.0] ?? "", state: "connected", detail: nil)
        }, hasMore: false))
        await client.waitForDrainIdle()
        let server = Build27InboxHost.Server()
        bridge.rpcStructuredResponder = { server.respond($0, $1) }
        for (env, node, name) in computers {
            bridge.emitInboundFrame(environmentID: env, socketID: sockets[env] ?? "", rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello", "environmentId": env, "nodeId": node, "label": name, "trustLevel": "owner", "platform": "darwin",
                "scopes": ["orchestration:read", "orchestration:operate"],
            ]))
        }
        await client.waitForDrainIdle()
        return Pair(client: client, bridge: bridge, sockets: sockets, server: server)
    }

    private func whole(_ request: String, thread: String = Host.thread, kind: String = "approval", options: [[String: Any]] = []) -> [String: Any] {
        [
            "id": "pending:\(thread):\(request)", "source": "pending_request", "kind": kind, "status": "open", "title": "Run a command",
            "from": ["threadId": thread], "createdAt": "2026-12-23T08:00:00Z",
            "pending": ["threadId": thread, "requestId": request, "kind": kind, "approval": ["kind": "command", "prompt": "make", "options": options]],
        ]
    }

    /// What a hub sends for a request of the other computer when it knows the request's id.
    private func namedSummary(_ request: String, thread: String = Host.thread) -> [String: Any] {
        var wire = Host.summary("approval", "Run a command")
        wire["id"] = "pending:\(thread):remote-\(Self.ownerNode)-approval"
        wire["from"] = ["threadId": thread]
        wire["dock"] = ["threadId": thread, "requestId": request]
        return wire
    }

    private func approval(_ request: String) -> [String: Any] {
        Host.opened(1, request, "approval", "Run a command", ["approval": ["kind": "command", "prompt": "make"]])
    }

    // MARK: One list (P1-3)

    func testAHubsSummaryNeverReplacesOrDropsTheRequestOfTheComputerThatAsks() async throws {
        for hubFirst in [false, true] {
            let pair = try await pair()
            if hubFirst { await pair.list(Host.hubEnv, [namedSummary("a1")]) }
            await pair.list(Self.ownerEnv, [whole("a1")])
            if !hubFirst { await pair.list(Host.hubEnv, [namedSummary("a1")]) }
            XCTAssertEqual(pair.client.frames.liveInboxItems().map(\.id), ["pending:\(Host.thread):a1"], "one request, listed once")
            await pair.list(Host.hubEnv, [])
            XCTAssertEqual(pair.client.frames.liveInboxItems().map(\.id), ["pending:\(Host.thread):a1"])

            try await pair.client.resolveDecision(decisionID: "a1", action: .approve)
            let sent = try XCTUnwrap(pair.sent().last)
            XCTAssertEqual(sent.environmentID, Self.ownerEnv)
            XCTAssertNil(sent.params["machine"])
            XCTAssertEqual(sent.params["requestId"] as? String, "a1")
        }
    }

    // MARK: Rule 1: only a submit that was applied is sent

    func testASecondTapIsNotSentWhileTheFirstAnswerCounts() async throws {
        let pair = try await pair(), model = InboxViewModel()
        await pair.list(Self.ownerEnv, [whole("a1")])
        let item = try XCTUnwrap(pair.client.frames.liveInboxItems().first)
        await model.loadRequest(item, client: pair.client)
        let shown = model.access(for: item, client: pair.client).requestID
        XCTAssertEqual(shown, "a1")
        let first = await model.respondApprovalNow(item: item, action: .approve, client: pair.client, shown: shown)
        let second = await model.respondApprovalNow(item: item, action: .deny, client: pair.client, shown: shown)
        XCTAssertEqual([first, second], [true, false])
        XCTAssertEqual(pair.sent().count, 1)
        XCTAssertEqual(model.access(for: item, client: pair.client).state, .resolved, "the list has not caught up")
        XCTAssertFalse(model.presented(item, client: pair.client).canOperate)
    }

    func testAnUndoneApprovalCanBeAnsweredAgainAndAnotherChoiceReplacesIt() async throws {
        let pair = try await pair(), model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        await pair.list(Self.ownerEnv, [whole("a1")])
        let item = try XCTUnwrap(pair.client.frames.liveInboxItems().first)
        model.stageApproval(item: item, action: .approve, queue: [item], client: pair.client, shown: "a1")
        model.undoStaged(itemID: item.id)
        await model.flushStaged()
        XCTAssertEqual(pair.sent().count, 0)
        XCTAssertEqual(model.access(for: item, client: pair.client).state, .ready)
        model.stageApproval(item: item, action: .approve, queue: [item], client: pair.client, shown: "a1")
        model.stageApproval(item: item, action: .deny, queue: [item], client: pair.client, shown: "a1")
        await model.flushStaged()
        XCTAssertEqual(pair.sent().map { $0.params["outcome"] as? String }, ["decline"])
    }

    func testALateUndoTapDoesNotOpenAnAnswerThatWasSent() async throws {
        let pair = try await pair(), model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        await pair.list(Self.ownerEnv, [whole("a1")])
        let item = try XCTUnwrap(pair.client.frames.liveInboxItems().first), client = pair.client
        let answerID = try XCTUnwrap(model.beginAnswer(for: item, shown: "a1", client: client))
        model.undoStaged(itemID: item.id)
        let second = await model.respondApprovalNow(item: item, action: .deny, client: client, shown: "a1")
        XCTAssertFalse(second)
        try await client.resolveDecision(decisionID: answerID, action: .approve)
        XCTAssertEqual(pair.sent().map { $0.params["outcome"] as? String }, ["accept"])
    }

    func testAnAnswerThatWasRefusedLaterCanBeReadAgainAfterAFailedRead() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [approval("a1")]
        let item = try await host.list(Host.summary("approval", "Run a command"))
        await model.loadRequest(item, client: host.client)
        let sent = await model.respondApprovalNow(item: item.answerable(true), action: .approve, client: host.client, shown: "a1")
        XCTAssertTrue(sent)
        model.noteRefusedAnswers([RefusedOfflineApproval(
            id: InboxOutboxEntryID.approval("a1", key: UUID().uuidString), environmentID: Host.hubEnv, machineID: Host.workerNode,
            threadID: Host.thread, reason: nil
        )])
        host.server.readFails = true
        await model.loadRequest(item, client: host.client)
        XCTAssertEqual(model.access(for: item, client: host.client).state, .unreachable, "Retry is offered")
        host.server.readFails = false
        await model.loadRequest(item, client: host.client)
        XCTAssertEqual(model.access(for: item, client: host.client).state, .ready)
    }

    func testARequestThatTheComputerCallsClosedIsNotOfferedAgain() async throws {
        let pair = try await pair(), model = InboxViewModel()
        await pair.list(Self.ownerEnv, [whole("a1")])
        let item = try XCTUnwrap(pair.client.frames.liveInboxItems().first)
        pair.server.answerWith(ok: false, code: "request_not_found", message: "It is closed.")
        let sent = await model.respondApprovalNow(item: item, action: .approve, client: pair.client, shown: "a1")
        XCTAssertFalse(sent)
        await model.loadRequest(item, client: pair.client)
        XCTAssertEqual(model.access(for: item, client: pair.client).state, .stale)
    }

    // MARK: Rule 2: a notification names the thread

    func testANotificationReplyGoesToTheRequestOfItsThread() async throws {
        let pair = try await pair()
        await pair.list(Self.ownerEnv, [whole("same", thread: "thr-owner")])
        await pair.list(Host.hubEnv, [whole("same", thread: "thr-hub")])
        do {
            try await pair.client.resolveDecision(decisionID: "same", action: .approve)
            XCTFail("two computers have this request id")
        } catch {}
        XCTAssertEqual(pair.sent().count, 0)
        for (env, thread) in [(Self.ownerEnv, "thr-owner"), (Host.hubEnv, "thr-hub")] {
            let provenance = NotificationApprovalProvenance.verified(ApprovalAlertReceipt(
                receiptID: "rcpt-\(env)-same",
                source: .sealedPush,
                notificationIdentifier: "notif-\(env)-same",
                eventID: "ev-\(env)-same",
                environmentID: env,
                threadID: thread,
                requestID: "same",
                categoryIdentifier: InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
                shownTitle: "Run a command",
                shownSubtitle: "Approval needed",
                shownBody: "make",
                issuedAtMs: 1_800_000_000_000,
                expiresAtMs: 1_800_000_600_000
            ))
            let outcome = await InteractiveNotificationActionCoordinator.handleAction(
                actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier, userText: nil,
                payload: InteractiveNotificationPayload(environmentID: env, threadID: thread, requestID: "same", alertKind: "needs_you"),
                client: pair.client,
                provenance: provenance
            )
            XCTAssertEqual(outcome, .accepted)
            XCTAssertEqual(pair.sent().last?.environmentID, env)
            XCTAssertEqual(pair.sent().last?.params["threadId"] as? String, thread)
        }
    }

    func testANotificationThatComesBeforeTheListIsAnswered() async throws {
        let pair = try await pair()
        let provenance = NotificationApprovalProvenance.verified(ApprovalAlertReceipt(
            receiptID: "rcpt-prelist-a1",
            source: .sealedPush,
            notificationIdentifier: "notif-prelist-a1",
            eventID: "ev-prelist-a1",
            environmentID: Self.ownerEnv,
            threadID: Host.thread,
            requestID: "a1",
            categoryIdentifier: InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
            shownTitle: "Run a command",
            shownSubtitle: "Approval needed",
            shownBody: "make",
            issuedAtMs: 1_800_000_000_000,
            expiresAtMs: 1_800_000_600_000
        ))
        let outcome = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.denyActionIdentifier, userText: nil,
            payload: InteractiveNotificationPayload(environmentID: Self.ownerEnv, threadID: Host.thread, requestID: "a1", alertKind: "needs_you"),
            client: pair.client,
            provenance: provenance
        )
        XCTAssertEqual(outcome, .accepted)
        XCTAssertEqual(pair.sent().last?.environmentID, Self.ownerEnv)
        XCTAssertEqual(pair.sent().last?.params["threadId"] as? String, Host.thread)
    }

    func testANotificationWithoutAComputerNeverReachesAnotherThread() async throws {
        let pair = try await pair()
        pair.client.frames.recordThreadRequestTarget(requestID: "same", environmentID: Self.ownerEnv, threadID: "thr-other")
        let asked = InboxAnswerRef(threadID: Host.thread, requestID: "same").decisionID
        XCTAssertThrowsError(try pair.client.resolveInboxRPCTarget(decisionID: asked))
        XCTAssertEqual(try pair.client.resolveInboxRPCTarget(decisionID: InboxAnswerRef(threadID: "thr-other", requestID: "same").decisionID).rawThreadID, "thr-other")
    }

    func testANotificationForASummaryReadsTheThreadFirst() async throws {
        let host = try await Host()
        _ = try await host.list(namedSummary("a1"))
        func approve() async -> InteractiveNotificationActionOutcome {
            let provenance = NotificationApprovalProvenance.verified(ApprovalAlertReceipt(
                receiptID: "rcpt-summary-a1",
                source: .sealedPush,
                notificationIdentifier: "notif-summary-a1",
                eventID: "ev-summary-a1",
                environmentID: Host.hubEnv,
                threadID: Host.thread,
                requestID: "a1",
                categoryIdentifier: InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
                shownTitle: "Run a command",
                shownSubtitle: "Approval needed",
                shownBody: "make",
                issuedAtMs: 1_800_000_000_000,
                expiresAtMs: 1_800_000_600_000
            ))
            return await InteractiveNotificationActionCoordinator.handleAction(
                actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier, userText: nil,
                payload: InteractiveNotificationPayload(environmentID: Host.hubEnv, threadID: Host.thread, requestID: "a1", alertKind: "needs_you"),
                client: host.client,
                provenance: provenance
            )
        }
        host.server.lines = [approval("a2")]
        let closed = await approve()
        XCTAssertNotEqual(closed, .accepted, "the thread has another request")
        XCTAssertEqual(host.answers().count, 0)
        host.server.lines = [approval("a1")]
        let sent = await approve()
        XCTAssertEqual(sent, .accepted)
        XCTAssertEqual(host.answers().last?.params["requestId"] as? String, "a1")
        XCTAssertEqual((host.answers().last?.params["machine"] as? [String: Any])?["nodeId"] as? String, Host.workerNode)
    }

    // MARK: Rule 3: a listed secret is read from its thread

    func testAListedSecretLoadsItsThreadBeforeItIsAnswered() async throws {
        let pair = try await pair(), model = InboxViewModel()
        pair.server.lines = [Host.opened(1, "s1", "secret", "Mail", ["secret": ["kind": "login", "label": "Mail", "reason": "To send"]])]
        await pair.list(Self.ownerEnv, [whole("s1", kind: "secret")])
        let item = try XCTUnwrap(pair.client.frames.liveInboxItems().first)
        XCTAssertEqual(model.access(for: item, client: pair.client).state, .needsLoading)
        XCTAssertFalse(model.presented(item, client: pair.client).canOperate)
        do {
            try await pair.client.answerSecretRequest(decisionID: item.id, submission: InboxSecretSubmission(value: "test-value"))
            XCTFail("the phone does not know yet what it asks for")
        } catch {}
        XCTAssertEqual(pair.sent("answer_secret_request").count, 0)

        await model.loadRequest(item, client: pair.client)
        let card = model.presented(item, client: pair.client)
        XCTAssertTrue(card.canOperate)
        XCTAssertEqual(card.secret?.requestKind, .login)
        model.secretUsernames[card.id] = "jun"
        model.secretPasswords[card.id] = "test-value"
        let client = pair.client
        let routes = InboxRoutes(
            openDecisionInbox: nil, openMachines: nil, openAddEnvironment: nil, openThread: { _, _ in }, machineFilterID: { nil },
            answerUserInput: nil, answerSecretRequest: { try await client.answerSecretRequest(decisionID: $0, submission: $1) }, respondHandoff: nil
        )
        let saved = await model.submitSecret(item: card, routes: routes, declined: false, shown: "s1")
        XCTAssertTrue(saved)
        XCTAssertEqual((pair.sent("answer_secret_request").last?.params["answer"] as? [String: Any])?["type"] as? String, "save_login")
    }

    // MARK: Rule 4: acceptAlways

    func testAcceptAlwaysIsNeitherOfferedNorSentForAnApproval() async throws {
        let pair = try await pair(), model = InboxViewModel()
        let options = [["decision": "accept", "label": "Allow"], ["decision": "acceptAlways", "label": "Always"], ["decision": "decline", "label": "No"]]
        await pair.list(Self.ownerEnv, [whole("a1", options: options)])
        let listed = try XCTUnwrap(pair.client.frames.liveInboxItems().first)
        XCTAssertEqual(listed.approval?.options.map(\.decision), [.accept, .decline])
        do {
            try await pair.client.resolveDecision(decisionID: listed.id, action: .approveAlways)
            XCTFail("the host refuses it")
        } catch {}
        XCTAssertEqual(pair.sent().count, 0)

        let host = try await Host()
        host.server.lines = [Host.opened(1, "a1", "approval", "Run a command", ["item": ["type": "approval_request", "prompt": "make", "options": options]])]
        let summary = try await host.list(Host.summary("approval", "Run a command"))
        await model.loadRequest(summary, client: host.client)
        XCTAssertEqual(model.presented(summary, client: host.client).approval?.options.map(\.decision), [.accept, .decline])
    }
}
