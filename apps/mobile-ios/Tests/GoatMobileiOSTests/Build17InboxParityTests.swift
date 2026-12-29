import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 17 Wave-1 Lane C (iOS Inbox P0 Parity) regression suite:
/// - S3-01: Decision History from the host's inbox list (offline target exclusion and source thread lookup).
/// - S3-02: Exclude offline / connecting / auth-expired hosts from Inbox `needsYouCount`,
///          grouped machine cards, kind chips, and Focus queue projections.
/// - S3-05: Two-step Human Handoff (`HandoffHuman` instructions + completion `resolve_request`
///          with `outcome: "accept"`), error/loading handling, and secret/usage-limit parity.
@MainActor
final class Build17InboxParityTests: XCTestCase {
    private static let sampleNode = "node-b17-inbox-1"
    private static let samplePub = Data(repeating: 0x42, count: 32).base64EncodedString()

    override func tearDown() {
        DecisionHistoryThreadLookup.resetForTesting()
        super.tearDown()
    }

    private func makeConnectedLiveClient(
        envID: String = "env-b17-1",
        displayName: String = "Mac Studio"
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, String) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: Self.sampleNode,
                displayName: displayName,
                remoteNoisePubB64: Self.samplePub,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: socketID, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        return (client, bridge, socketID)
    }

    private func makeApproval(
        id: String,
        machineID: String,
        routedToParent: Bool = false
    ) -> InboxDecisionItem {
        InboxDecisionItem(
            id: id,
            threadID: "\(machineID)::thr-\(id)",
            kind: .approval,
            title: "Approve \(id)",
            summary: "Summary \(id)",
            requiresBiometricApproval: false,
            machineID: machineID,
            routedToParent: routedToParent,
            approval: InboxApprovalRequest(detail: "Detail \(id)")
        )
    }

    // MARK: - S3-05: Human Handoff (`HandoffHuman`) & Secret/Usage-Limit Inbox Actions

    func testS305HumanHandoffTwoStepOpenReturnsHandoffHumanAndCompleteSendsAccept() async throws {
        let (client, bridge, socketID) = try await makeConnectedLiveClient()
        let inboxFrame = """
        {
          "type": "inbox",
          "items": [
            {
              "id": "pending:thr-ho:req-ho-1",
              "source": "pending_request",
              "kind": "handoff",
              "status": "open",
              "title": "Sign in to GitHub",
              "context": "Complete SSO in the browser tab",
              "from": { "threadId": "thr-ho", "threadTitle": "Release PR" },
              "pending": {
                "threadId": "thr-ho",
                "requestId": "req-ho-1",
                "kind": "handoff",
                "handoff": {
                  "target": { "kind": "browser", "tabId": "tab-1" },
                  "title": "Sign in to GitHub",
                  "location": "The agent's browser tab (GitHub)",
                  "reason": "Complete 2FA challenge",
                  "kind": "handoff",
                  "state": "pending",
                  "canCancel": true
                }
              }
            },
            {
              "id": "pending:thr-ho:req-limit",
              "source": "pending_request",
              "kind": "usage_limit",
              "status": "open",
              "title": "Usage limit",
              "from": { "threadId": "thr-ho" },
              "pending": { "threadId": "thr-ho", "requestId": "req-limit", "kind": "usage_limit" }
            }
          ]
        }
        """
        bridge.inboundFrameHandler?("env-b17-1", socketID, inboxFrame)
        let snapshot = try await client.loadWorkspaceSnapshot()
        XCTAssertNil(snapshot.inboxItems.first(where: { $0.id == "pending:thr-ho:req-limit" }), "usage_limit must be dropped")
        let handoffItem = try XCTUnwrap(snapshot.inboxItems.first(where: { $0.id == "pending:thr-ho:req-ho-1" }))
        XCTAssertEqual(handoffItem.handoff?.location, "The agent's browser tab (GitHub)")

        bridge.rpcResponder = { method, _ in
            if method == "handoff_take_over" {
                let takeOverJSON = """
                {
                  "handoffTakeOver": {
                    "requestId": "req-ho-1",
                    "takenOver": true,
                    "human": {
                      "location": "The agent's browser tab (GitHub)",
                      "url": "https://github.com/login/device",
                      "userCode": "ABCD-1234",
                      "command": "gh auth login",
                      "fingerprint": "SHA256:abcdef123456"
                    }
                  }
                }
                """
                return (true, takeOverJSON, nil)
            }
            return (true, "{}", nil)
        }

        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let routes = InboxRoutes.workspaceDefault(workspace)
        let vm = InboxViewModel(scheduler: ManualInboxUndoScheduler())

        // Step 1: Review request opens HandoffHuman instructions via `handoff_take_over`.
        let human = await vm.openHandoff(item: handoffItem, routes: routes)
        XCTAssertEqual(human?.location, "The agent's browser tab (GitHub)")
        XCTAssertEqual(human?.url, "https://github.com/login/device")
        XCTAssertEqual(human?.userCode, "ABCD-1234")
        XCTAssertEqual(human?.command, "gh auth login")
        XCTAssertEqual(human?.fingerprint, "SHA256:abcdef123456")
        XCTAssertEqual(vm.openedHandoffs[handoffItem.id], human)

        // Step 2: Confirm completion sends `resolve_request` with `outcome: "accept"` and clears opened state.
        let completed = await vm.respondHandoff(item: handoffItem, response: .complete, routes: routes)
        XCTAssertTrue(completed)
        XCTAssertNil(vm.openedHandoffs[handoffItem.id])

        let resolveRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let resolveParams = LiveGoatCoreClientProjections.parseJSONObject(resolveRPC.paramsJSON) ?? [:]
        XCTAssertEqual(resolveParams["threadId"] as? String, "thr-ho")
        XCTAssertEqual(resolveParams["requestId"] as? String, "req-ho-1")
        XCTAssertEqual(resolveParams["outcome"] as? String, "accept")
    }

    func testS305HumanHandoffErrorPreservesInstructionsAndDeclineCancelSendCancelOutcome() async throws {
        let (client, bridge, socketID) = try await makeConnectedLiveClient()
        let inboxFrame = """
        {
          "type": "inbox",
          "items": [
            {
              "id": "pending:thr-ho2:req-ho-2",
              "source": "pending_request",
              "kind": "handoff",
              "status": "open",
              "title": "Desktop step",
              "context": "Approve dialog on Mac",
              "from": { "threadId": "thr-ho2" },
              "pending": {
                "threadId": "thr-ho2",
                "requestId": "req-ho-2",
                "kind": "handoff",
                "handoff": {
                  "target": { "kind": "desktop", "controlId": "ctrl-1" },
                  "title": "Desktop step",
                  "location": "The computer this environment runs on",
                  "kind": "approval",
                  "state": "pending",
                  "canCancel": true
                }
              }
            }
          ]
        }
        """
        bridge.inboundFrameHandler?("env-b17-1", socketID, inboxFrame)
        let snapshot = try await client.loadWorkspaceSnapshot()
        let handoffItem = try XCTUnwrap(snapshot.inboxItems.first(where: { $0.id == "pending:thr-ho2:req-ho-2" }))
        XCTAssertEqual(InboxHandoffOpenedDetailsView.completionButtonTitle(for: handoffItem.handoff), "Approve")

        // When host returns bare `handoffTakeOver` without `human`, fallback uses `handoff.location`.
        bridge.rpcResponder = { method, _ in
            if method == "handoff_take_over" {
                return (true, #"{"handoffTakeOver":{"requestId":"req-ho-2","takenOver":true}}"#, nil)
            }
            if method == "resolve_request" {
                return (false, nil, "Handoff conflict: already closed")
            }
            return (true, "{}", nil)
        }

        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let routes = InboxRoutes.workspaceDefault(workspace)
        let vm = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        vm.toggleRow(handoffItem.id)

        let human = await vm.openHandoff(item: handoffItem, routes: routes)
        XCTAssertEqual(human?.location, "The computer this environment runs on")

        // Failed completion records error and preserves `openedHandoffs` so the user can retry.
        let failedComplete = await vm.respondHandoff(item: handoffItem, response: .complete, routes: routes)
        XCTAssertFalse(failedComplete)
        XCTAssertEqual(vm.itemErrors[handoffItem.id], "Handoff conflict: already closed")
        XCTAssertNotNil(vm.openedHandoffs[handoffItem.id])

        // Collapsing the row drops transient opened handoff instructions (RN unmount parity).
        vm.toggleRow(handoffItem.id)
        XCTAssertNil(vm.openedHandoffs[handoffItem.id])

        // Decline and Cancel both send `resolve_request` with `outcome: "cancel"`.
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let declined = await vm.respondHandoff(item: handoffItem, response: .decline, routes: routes)
        XCTAssertTrue(declined)
        let declineRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(declineRPC.paramsJSON)?["outcome"] as? String, "cancel")

        let cancelled = await vm.respondHandoff(item: handoffItem, response: .cancel, routes: routes)
        XCTAssertTrue(cancelled)
        let cancelRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(cancelRPC.paramsJSON)?["outcome"] as? String, "cancel")
    }

    func testS305SecretRequestAnswerAndDeclineSendCanonicalPayloadAndClearDrafts() async throws {
        let (client, bridge, socketID) = try await makeConnectedLiveClient()
        let inboxFrame = """
        {
          "type": "inbox",
          "items": [
            {
              "id": "pending:thr-sec:req-sec-1",
              "source": "pending_request",
              "kind": "secret",
              "status": "open",
              "title": "API Token",
              "context": "Needed for deploy",
              "from": { "threadId": "thr-sec" },
              "pending": {
                "threadId": "thr-sec",
                "requestId": "req-sec-1",
                "kind": "secret",
                "secret": {
                  "label": "API Token",
                  "reason": "Needed for deploy",
                  "kind": "value"
                }
              }
            }
          ]
        }
        """
        bridge.inboundFrameHandler?("env-b17-1", socketID, inboxFrame)
        let snapshot = try await client.loadWorkspaceSnapshot()
        let secretItem = try XCTUnwrap(snapshot.inboxItems.first(where: { $0.id == "pending:thr-sec:req-sec-1" }))

        bridge.rpcResponder = Self.secretThread("thr-sec", [("req-sec-1", "value")])
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let routes = InboxRoutes.workspaceDefault(workspace)
        let vm = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        // A list never says what a secret asks for, so the card reads its thread first.
        await vm.loadRequest(secretItem, client: client)
        vm.secretValues[secretItem.id] = "tok_live_123"

        let saved = await vm.submitSecret(item: secretItem, routes: routes, declined: false, shown: "req-sec-1")
        XCTAssertTrue(saved)
        XCTAssertNil(vm.secretValues[secretItem.id], "Secret draft must clear after send")

        let saveRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "answer_secret_request" }))
        let saveParams = LiveGoatCoreClientProjections.parseJSONObject(saveRPC.paramsJSON) ?? [:]
        let answerObj = saveParams["answer"] as? [String: Any]
        XCTAssertEqual(answerObj?["type"] as? String, "save")
        XCTAssertEqual(answerObj?["secret"] as? String, "tok_live_123")

        let other = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        await other.loadRequest(secretItem, client: client)
        let declined = await other.submitSecret(item: secretItem, routes: routes, declined: true, shown: "req-sec-1")
        XCTAssertTrue(declined)
        let declineRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "answer_secret_request" }))
        let declineParams = LiveGoatCoreClientProjections.parseJSONObject(declineRPC.paramsJSON) ?? [:]
        XCTAssertEqual((declineParams["answer"] as? [String: Any])?["type"] as? String, "decline")
    }

    /// The host's answers, with the open secret requests of one thread.
    private nonisolated static func secretThread(
        _ thread: String, _ secrets: [(id: String, kind: String)]
    ) -> @Sendable (String, String) -> (ok: Bool, resultJSON: String?, error: String?) {
        let lines: [[String: Any]] = secrets.enumerated().map { index, secret in
            ["seq": index + 1, "at": "2026-12-23T08:00:00Z", "type": "request.opened", "requestId": secret.id, "kind": "secret",
             "summary": secret.id, "secret": ["kind": secret.kind, "label": secret.id, "reason": "To deploy"]]
        }
        let page = LiveGoatCoreClientProjections.encodeJSON(["page": ["threadId": thread, "lines": lines, "hasMore": false]])
        return { method, _ in (true, method == "read_page" ? page : "{}", nil) }
    }

    func testS305SecretLoginAndCardEncodingAndRelayedMachineForwarding() async throws {
        let (client, bridge, socketID) = try await makeConnectedLiveClient(
            envID: "env-hub-sec",
            displayName: "Hub"
        )
        let inboxFrame = """
        {
          "type": "inbox",
          "items": [
            {
              "id": "pending:thr-rem:req-login",
              "source": "pending_request",
              "kind": "secret",
              "status": "open",
              "title": "Portal Login",
              "machine": { "nodeId": "node-remote-9", "name": "Build Box" },
              "from": { "threadId": "thr-rem" },
              "pending": {
                "threadId": "thr-rem",
                "requestId": "req-login",
                "kind": "secret",
                "secret": { "label": "Portal Login", "reason": "Sign in", "kind": "login" }
              }
            },
            {
              "id": "pending:thr-rem:req-card",
              "source": "pending_request",
              "kind": "secret",
              "status": "open",
              "title": "Billing Card",
              "machine": { "nodeId": "node-remote-9", "name": "Build Box" },
              "from": { "threadId": "thr-rem" },
              "pending": {
                "threadId": "thr-rem",
                "requestId": "req-card",
                "kind": "secret",
                "secret": { "label": "Billing Card", "reason": "Checkout", "kind": "card" }
              }
            },
            {
              "id": "pending:thr-rem:req-ho-rem",
              "source": "pending_request",
              "kind": "handoff",
              "status": "open",
              "title": "Remote Handoff",
              "machine": { "nodeId": "node-remote-9", "name": "Build Box" },
              "from": { "threadId": "thr-rem" },
              "pending": {
                "threadId": "thr-rem",
                "requestId": "req-ho-rem",
                "kind": "handoff",
                "handoff": {
                  "target": { "kind": "browser", "tabId": "tab-9" },
                  "title": "Remote Handoff",
                  "location": "Remote browser tab",
                  "kind": "handoff",
                  "state": "pending",
                  "canCancel": true
                }
              }
            }
          ]
        }
        """
        bridge.inboundFrameHandler?("env-hub-sec", socketID, inboxFrame)
        let snapshot = try await client.loadWorkspaceSnapshot()
        bridge.rpcResponder = Self.secretThread("thr-rem", [("req-login", "login"), ("req-card", "card")])

        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let routes = InboxRoutes.workspaceDefault(workspace)
        let vm = InboxViewModel(scheduler: ManualInboxUndoScheduler())

        // 1. Login secret with optional authenticatorSetupKey + relayed machine forwarding.
        let loginItem = try XCTUnwrap(snapshot.inboxItems.first(where: { $0.id == "pending:thr-rem:req-login" }))
        await vm.loadRequest(loginItem, client: client)
        vm.secretUsernames[loginItem.id] = "jun"
        vm.secretPasswords[loginItem.id] = "s3cret"
        vm.secretAuthenticators[loginItem.id] = "JBSWY3DPEHPK3PXP"
        let loginSent = await vm.submitSecret(item: loginItem, routes: routes, declined: false, shown: "req-login")
        XCTAssertTrue(loginSent)
        let loginRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "answer_secret_request" }))
        let loginParams = LiveGoatCoreClientProjections.parseJSONObject(loginRPC.paramsJSON) ?? [:]
        XCTAssertEqual((loginParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-remote-9")
        let loginAnswer = loginParams["answer"] as? [String: Any]
        XCTAssertEqual(loginAnswer?["type"] as? String, "save_login")
        XCTAssertEqual(loginAnswer?["username"] as? String, "jun")
        XCTAssertEqual(loginAnswer?["password"] as? String, "s3cret")
        XCTAssertEqual(loginAnswer?["authenticatorSetupKey"] as? String, "JBSWY3DPEHPK3PXP")

        // 2. Login secret without authenticatorSetupKey omits the optional key. The first card answered already, so this is another one.
        let other = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        await other.loadRequest(loginItem, client: client)
        other.secretUsernames[loginItem.id] = "jun"
        other.secretPasswords[loginItem.id] = "s3cret"
        let loginNoAuthSent = await other.submitSecret(item: loginItem, routes: routes, declined: false, shown: "req-login")
        XCTAssertTrue(loginNoAuthSent)
        let loginNoAuthRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "answer_secret_request" }))
        let loginNoAuthAnswer = (LiveGoatCoreClientProjections.parseJSONObject(loginNoAuthRPC.paramsJSON)?["answer"]) as? [String: Any]
        XCTAssertNil(loginNoAuthAnswer?["authenticatorSetupKey"])

        // 3. Card secret normalizes spaces/dashes + forwards machine.
        let cardItem = try XCTUnwrap(snapshot.inboxItems.first(where: { $0.id == "pending:thr-rem:req-card" }))
        await vm.loadRequest(cardItem, client: client)
        vm.secretCardFields[cardItem.id] = [
            "number": "4242-4242 4242 4242",
            "expiryMonth": "09",
            "expiryYear": "2029",
            "cvc": "123",
            "name": "Jun",
        ]
        let cardSent = await vm.submitSecret(item: cardItem, routes: routes, declined: false, shown: "req-card")
        XCTAssertTrue(cardSent)
        let cardRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "answer_secret_request" }))
        let cardParams = LiveGoatCoreClientProjections.parseJSONObject(cardRPC.paramsJSON) ?? [:]
        XCTAssertEqual((cardParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-remote-9")
        let cardAnswer = cardParams["answer"] as? [String: Any]
        XCTAssertEqual(cardAnswer?["type"] as? String, "save_card")
        XCTAssertEqual(cardAnswer?["number"] as? String, "4242424242424242")

        // 4. Relayed handoff openHandoff + complete forward `machine: { nodeId, name }`.
        let hoItem = try XCTUnwrap(snapshot.inboxItems.first(where: { $0.id == "pending:thr-rem:req-ho-rem" }))
        let human = await vm.openHandoff(item: hoItem, routes: routes)
        XCTAssertEqual(human?.location, "Remote browser tab")
        let takeOverRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "handoff_take_over" }))
        let takeOverParams = LiveGoatCoreClientProjections.parseJSONObject(takeOverRPC.paramsJSON) ?? [:]
        XCTAssertEqual((takeOverParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-remote-9")

        let completed = await vm.respondHandoff(item: hoItem, response: .complete, routes: routes)
        XCTAssertTrue(completed)
        let completeRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let completeParams = LiveGoatCoreClientProjections.parseJSONObject(completeRPC.paramsJSON) ?? [:]
        XCTAssertEqual((completeParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-remote-9")
        XCTAssertEqual(completeParams["outcome"] as? String, "accept")
    }

    func testS305InFlightOpenHandoffRaceDropsStaleInstructionsAndValidatesURL() async {
        let handoffItem = InboxDecisionItem(
            id: "ho-race",
            threadID: "env-1::thr-race",
            kind: .handoff,
            title: "Verify login",
            summary: "2FA",
            requiresBiometricApproval: false,
            machineID: "env-1",
            handoff: InboxHandoffRequest(
                title: "Verify login",
                reason: "2FA",
                target: .browser,
                kindLabel: "handoff",
                stateLabel: "pending",
                canCancel: true,
                location: "Browser tab"
            )
        )

        var resumeOpen: CheckedContinuation<InboxHandoffHuman, any Error>?
        let routes = InboxRoutes(
            openDecisionInbox: nil,
            openMachines: nil,
            openAddEnvironment: nil,
            openThread: { _, _ in },
            machineFilterID: { nil },
            answerUserInput: nil,
            answerSecretRequest: nil,
            respondHandoff: { _, _ in },
            openHandoff: { _ in
                try await withCheckedThrowingContinuation { cont in
                    resumeOpen = cont
                }
            }
        )

        let vm = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        vm.toggleRow(handoffItem.id)
        vm.reportActionError("Previous stale error")

        // Collapse row while openHandoff is still in flight -> late completion must be dropped!
        let openTask = Task { await vm.openHandoff(item: handoffItem, routes: routes) }
        while resumeOpen == nil { await Task.yield() }
        XCTAssertNil(vm.actionErrorMessage, "Starting a new action must clear stale actionErrorMessage")
        vm.toggleRow(handoffItem.id)
        resumeOpen?.resume(returning: InboxHandoffHuman(location: "Leaked location", userCode: "9999-8888"))
        let resultAfterCollapse = await openTask.value
        XCTAssertNil(resultAfterCollapse)
        XCTAssertNil(vm.openedHandoffs[handoffItem.id], "Stale in-flight openHandoff must not populate openedHandoffs after collapse")

        // Hide inbox while openHandoff is in flight -> late completion must also be dropped!
        resumeOpen = nil
        let openTask2 = Task { await vm.openHandoff(item: handoffItem, routes: routes) }
        while resumeOpen == nil { await Task.yield() }
        await vm.inboxHidden()
        resumeOpen?.resume(returning: InboxHandoffHuman(location: "Hidden leak", userCode: "1111-2222"))
        let resultAfterHide = await openTask2.value
        XCTAssertNil(resultAfterHide)
        XCTAssertNil(vm.openedHandoffs[handoffItem.id])

        // Advance focus while openHandoff is in flight -> late completion must also be dropped!
        resumeOpen = nil
        let secondItem = makeApproval(id: "next-item", machineID: "env-1")
        let openTask3 = Task { await vm.openHandoff(item: handoffItem, routes: routes) }
        while resumeOpen == nil { await Task.yield() }
        vm.advanceFocus(in: [handoffItem, secondItem])
        resumeOpen?.resume(returning: InboxHandoffHuman(location: "Focus leak", userCode: "3333-4444"))
        let resultAfterAdvance = await openTask3.value
        XCTAssertNil(resultAfterAdvance)
        XCTAssertNil(vm.openedHandoffs[handoffItem.id])

        // Sign-in URL validation & per-item error reporting.
        XCTAssertNil(InboxHandoffOpenedDetailsView.validatedSignInURL(from: ""))
        XCTAssertNil(InboxHandoffOpenedDetailsView.validatedSignInURL(from: "https://"))
        XCTAssertNil(InboxHandoffOpenedDetailsView.validatedSignInURL(from: "javascript:alert(1)"))
        XCTAssertNil(InboxHandoffOpenedDetailsView.validatedSignInURL(from: "file:///etc/passwd"))
        XCTAssertEqual(
            InboxHandoffOpenedDetailsView.validatedSignInURL(from: "https://github.com/login/device")?.absoluteString,
            "https://github.com/login/device"
        )

        vm.reportItemError("Could not open the sign-in page.", for: handoffItem.id)
        XCTAssertEqual(vm.itemErrors[handoffItem.id], "Could not open the sign-in page.")
        var freshRoutes = routes
        freshRoutes.openHandoff = { _ in InboxHandoffHuman(location: "Fresh") }
        let reopened = await vm.openHandoff(item: handoffItem, routes: freshRoutes)
        XCTAssertEqual(reopened?.location, "Fresh")
        XCTAssertNil(vm.itemErrors[handoffItem.id])
    }
}
