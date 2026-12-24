import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 19 P0 regression suite (Part 1 — Resend/Drop card & Checkpoint openRequests hydration):
/// Covers unconfirmed-message `heldInputs`/`RequestKind::Resend`, runless checkpoint `openRequests`
/// (`approval`, `question`, `decision`, `usage_limit`), forked child history isolation, checkpoint
/// `itemId` deduping, `RequestKind::Decision` option vs free-text wire contracts, remote `machine`
/// routing for in-thread requests, paginated `request.resolved` feed suppression, and EN/KO copy.
final class Build19ModelSwitchResendTests: XCTestCase {

    static func makeConnectedLiveClient(
        environmentID: String = "env-hub",
        displayName: String = "Hub Mac",
        extraMachines: [PersistedPairedMachineRecord] = []
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, String) {
        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain, accessGroup: "test.b19.resend.\(UUID().uuidString)")
        let primary = PersistedPairedMachineRecord(
            environmentID: environmentID,
            nodeID: environmentID,
            displayName: displayName,
            remoteNoisePubB64: "bm9pc2VwdWI",
            relays: ["wss://relay.goat.si"],
            direct: [],
            hostAddress: "wss://relay.goat.si",
            routeKindRaw: "pen_relay"
        )
        store.savePairedMachines([primary] + extraMachines)

        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .dev,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(bridge.openedSockets.first(where: { $0.nodeID == environmentID })?.socketID)
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: socketID,
            rawJSON: #"{"type":"phone_hello","protocolVersion":2,"hostLabel":"Hub Mac","scopes":["threads:read","threads:write","approvals:decide"]}"#
        )
        for extra in extraMachines {
            if bridge.openedSockets.first(where: { $0.nodeID == extra.nodeID }) == nil {
                _ = try await client.reconnectMachine(id: extra.environmentID)
            }
            if let extraSock = bridge.openedSockets.last(where: { $0.nodeID == extra.nodeID })?.socketID {
                bridge.emitInboundFrame(
                    environmentID: extra.environmentID,
                    socketID: extraSock,
                    rawJSON: #"{"type":"phone_hello","protocolVersion":2,"hostLabel":"Secondary Mac","scopes":["threads:read","threads:write","approvals:decide"]}"#
                )
            }
        }
        return (client, bridge, socketID)
    }

    // MARK: - Checkpoint openRequests hydration (runless approval/question/decision) + itemId dedupe + fork isolation

    func testCheckpointFoldOpenRequestsHydratesRunlessApprovalQuestionDecisionAndDeduplicatesItemCompleted() throws {
        let checkpointPageJSON = """
        {
          "lines": [
            {
              "seq": 20,
              "type": "checkpoint",
              "at": "2026-12-22T02:00:00Z",
              "fold": {
                "openRequests": [
                  {
                    "requestId": "req-runless-appr",
                    "runId": null,
                    "itemId": "item-appr-9",
                    "kind": "approval",
                    "summary": "Allow running deploy script",
                    "context": "Run ./scripts/deploy.sh",
                    "openedAt": "2026-12-22T01:59:00Z"
                  },
                  {
                    "requestId": "req-runless-q",
                    "runId": null,
                    "kind": "question",
                    "summary": "Pick target environment",
                    "questions": [
                      {
                        "id": "env",
                        "question": "Which environment?",
                        "options": [
                          { "label": "Staging", "value": "staging" },
                          { "label": "Prod", "value": "prod" }
                        ]
                      }
                    ],
                    "openedAt": "2026-12-22T01:59:30Z"
                  },
                  {
                    "requestId": "req-runless-dec",
                    "runId": null,
                    "kind": "decision",
                    "summary": "Choose release track",
                    "context": "Ship to beta or hold for QA?",
                    "options": [
                      { "id": "opt_beta", "label": "Ship beta", "consequence": "Uploads to TestFlight" },
                      { "id": "opt_hold", "label": "Hold", "consequence": "Waits for manual check" }
                    ],
                    "openedAt": "2026-12-22T01:59:45Z"
                  }
                ]
              }
            },
            {
              "seq": 21,
              "type": "item.completed",
              "at": "2026-12-22T02:00:05Z",
              "item": {
                "id": "item-appr-9",
                "type": "approval_request",
                "requestKind": "command",
                "prompt": "Run ./scripts/deploy.sh"
              }
            }
          ]
        }
        """
        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            json: checkpointPageJSON,
            activeMarkdownOverride: nil
        )
        let approvals = ThreadPendingRequests.approvals(in: projected.messages)
        XCTAssertEqual(approvals.map(\.decisionID), ["req-runless-appr"], "Checkpoint itemId mapping must prevent duplicate item-appr-9 card")

        let questions = ThreadPendingRequests.questions(in: projected.messages)
        XCTAssertEqual(questions.map(\.decisionID), ["req-runless-q", "req-runless-dec"])
        let decisionCard = try XCTUnwrap(questions.first(where: { $0.decisionID == "req-runless-dec" }))
        XCTAssertEqual(decisionCard.questions.first?.id, "goat2:decision")
        XCTAssertEqual(decisionCard.questions.first?.options.map(\.submitValue), ["opt_beta", "opt_hold"])
        XCTAssertEqual(decisionCard.questions.first?.options.first?.description, "Uploads to TestFlight")
    }

    func testForkedChildThreadIgnoresPreForkParentCheckpointOpenRequestsAndUsageLimits() {
        let inheritedParentLines: [[String: Any]] = [
            [
                "seq": 5,
                "type": "checkpoint",
                "at": "2026-12-22T01:00:00Z",
                "fold": [
                    "openRequests": [
                        [
                            "requestId": "req-parent-ghost-appr",
                            "runId": NSNull(),
                            "kind": "approval",
                            "summary": "Parent ghost approval",
                        ],
                        [
                            "requestId": "usage_limit:1:run-parent",
                            "runId": "run-parent",
                            "kind": "usage_limit",
                            "summary": "Parent ghost usage limit",
                        ],
                    ],
                ],
            ],
        ]
        let ownChildLines: [[String: Any]] = [
            ["seq": 1, "type": "user_message", "id": "u-child-1", "text": "Continue on fork", "at": "2026-12-22T02:00:00Z"],
        ]
        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            lines: ownChildLines,
            inheritedLines: inheritedParentLines,
            activeMarkdownOverride: nil
        )
        XCTAssertTrue(ThreadPendingRequests.approvals(in: projected.messages).isEmpty, "Pre-fork parent checkpoint openRequests must not ghost into child")
        XCTAssertTrue(ThreadPendingRequests.usageLimitRecoveries(in: projected.messages).isEmpty, "Pre-fork parent usage_limit must not ghost into child")
    }

    // MARK: - Remote Checkpoint Decision (Option vs Free Text) & Approval Routing

    @MainActor
    func testRemoteCheckpointDecisionAndApprovalRouteWithRemoteMachineAndCanonicalDecisionOutcomes() async throws {
        let (client, bridge, socketID) = try await Self.makeConnectedLiveClient()
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "fleet_summary",
              "seq": 1,
              "machines": [{ "machine": { "nodeId": "node-mini", "name": "Mac Mini" }, "state": "online", "enabled": true }]
            }
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-rem-req",
                "machine": { "nodeId": "node-mini", "name": "Mac Mini" },
                "kind": "user",
                "title": "Remote Requests",
                "status": "needs_you",
                "updatedAt": "2026-12-22T02:00:00Z"
              }
            }
            """
        )

        let pageJSON = """
        {
          "lines": [
            {
              "seq": 10,
              "type": "checkpoint",
              "at": "2026-12-22T02:00:00Z",
              "fold": {
                "openRequests": [
                  {
                    "requestId": "req-rem-appr",
                    "runId": null,
                    "kind": "approval",
                    "summary": "Approve command on Mini"
                  },
                  {
                    "requestId": "req-rem-dec-opt",
                    "runId": null,
                    "kind": "decision",
                    "summary": "Pick deploy lane",
                    "options": [{ "id": "lane_a", "label": "Lane A" }]
                  },
                  {
                    "requestId": "req-rem-dec-text",
                    "runId": null,
                    "kind": "decision",
                    "summary": "Pick deploy lane",
                    "options": [{ "id": "lane_a", "label": "Lane A" }]
                  }
                ]
              }
            }
          ],
          "hasMore": false
        }
        """
        bridge.rpcResponder = { method, _ in
            if method == "read_page" { return (true, pageJSON, nil) }
            if method == "resolve_request" { return (true, #"{"ok":true}"#, nil) }
            return (true, "{}", nil)
        }

        let remoteThreadID = "env-hub::goat2-remote:node-mini:thr-rem-req"
        let vm = ThreadDetailViewModel(threadID: remoteThreadID, machineID: "env-hub", client: client)
        await vm.load()

        // 1. Approval routes with unwrapped wireThreadID and remote machine (no Inbox cache needed).
        await vm.resolveInlineApproval(decisionID: "req-rem-appr", action: .approve)
        let apprRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let apprParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(apprRPC.paramsJSON))
        XCTAssertEqual(apprParams["threadId"] as? String, "thr-rem-req")
        XCTAssertEqual(apprParams["requestId"] as? String, "req-rem-appr")
        XCTAssertEqual(apprParams["outcome"] as? String, "accept")
        XCTAssertEqual((apprParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-mini")

        // 2. Decision option pick sends outcome:"decided" + optionId + remote machine.
        let pickedOpt = await vm.answerPendingQuestion(decisionID: "req-rem-dec-opt", answers: ["goat2:decision": .text("lane_a")])
        XCTAssertTrue(pickedOpt)
        let optRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let optParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(optRPC.paramsJSON))
        XCTAssertEqual(optParams["outcome"] as? String, "decided")
        XCTAssertEqual(optParams["optionId"] as? String, "lane_a")
        XCTAssertNil(optParams["answers"])
        XCTAssertEqual((optParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-mini")

        // 3. Decision free text sends outcome:"answered" + text (NO optionId, NO answers) + remote machine.
        let typedText = await vm.answerPendingQuestion(decisionID: "req-rem-dec-text", answers: ["goat2:decision": .text("Wait for nightly build")])
        XCTAssertTrue(typedText)
        let textRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let textParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(textRPC.paramsJSON))
        XCTAssertEqual(textParams["outcome"] as? String, "answered")
        XCTAssertEqual(textParams["text"] as? String, "Wait for nightly build")
        XCTAssertNil(textParams["optionId"])
        XCTAssertNil(textParams["answers"])
        XCTAssertEqual((textParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-mini")
    }

    // MARK: - End-to-End Resend / Drop Card Unblocks Provider Switch

    @MainActor
    func testCheckpointFoldHeldInputsAndLiveResendHydrateResolveRemoteAndUnblockProviderSwitch() async throws {
        let (client, bridge, socketID) = try await Self.makeConnectedLiveClient()
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "fleet_summary",
              "seq": 1,
              "machines": [{ "machine": { "nodeId": "node-mini", "name": "Mac Mini" }, "state": "online", "enabled": true }]
            }
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "machine": { "nodeId": "node-mini", "name": "Mac Mini" },
              "providers": [
                { "instanceId": "codex-mini", "driver": "codex", "displayName": "Codex", "enabled": true, "probe": { "models": [{ "slug": "gpt-6.1-sol", "name": "GPT 6.1 Sol" }] } },
                { "instanceId": "claude-mini", "driver": "claudeAgent", "displayName": "Claude", "enabled": true, "probe": { "models": [{ "slug": "claude-opus-4-6", "name": "Claude Opus 4.6" }] } }
              ]
            }
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-held",
                "machine": { "nodeId": "node-mini", "name": "Mac Mini" },
                "kind": "user",
                "title": "Held resend thread",
                "status": "needs_you",
                "updatedAt": "2026-12-22T02:00:00Z",
                "engine": {
                  "providerInstanceId": "codex-mini",
                  "runtimeMode": "full-access",
                  "cwd": "/tmp/repo",
                  "modelSelection": { "instanceId": "codex-mini", "model": "gpt-6.1-sol" }
                }
              }
            }
            """
        )

        let checkpointWithResendJSON = """
        {
          "lines": [
            {
              "seq": 10,
              "type": "checkpoint",
              "at": "2026-12-22T02:00:00Z",
              "fold": {
                "queuedInputs": [],
                "heldInputs": [
                  {
                    "requestId": "resend:run-99",
                    "runId": "run-99",
                    "inputs": [{ "inputId": "in-held-1", "text": "Switch to Claude after finishing", "mode": "followup" }]
                  }
                ],
                "openRequests": [
                  {
                    "requestId": "resend:run-99",
                    "runId": "run-99",
                    "kind": "resend",
                    "summary": "Not sure the last message reached the agent. Resend or drop it?"
                  }
                ]
              }
            }
          ],
          "hasMore": false
        }
        """
        let clearedPageJSON = """
        {
          "lines": [
            {
              "seq": 10,
              "type": "checkpoint",
              "at": "2026-12-22T02:00:00Z",
              "fold": { "queuedInputs": [], "heldInputs": [], "openRequests": [] }
            },
            {
              "seq": 11,
              "type": "request.resolved",
              "requestId": "resend:run-99",
              "outcome": "dropped",
              "at": "2026-12-22T02:01:00Z"
            }
          ],
          "hasMore": false
        }
        """

        final class LockedFlag: @unchecked Sendable {
            private let lock = NSLock()
            private var value = false
            func get() -> Bool { lock.withLock { value } }
            func set(_ next: Bool) { lock.withLock { value = next } }
        }
        let resendResolved = LockedFlag()
        bridge.rpcResponder = { method, _ in
            switch method {
            case "read_page":
                return (true, resendResolved.get() ? clearedPageJSON : checkpointWithResendJSON, nil)
            case "change_thread":
                if !resendResolved.get() {
                    return (false, nil, "Resend or drop the unconfirmed message before switching providers.")
                }
                return (true, #"{"ok":true}"#, nil)
            case "resolve_request":
                resendResolved.set(true)
                return (true, #"{"ok":true}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let remoteThreadID = "env-hub::goat2-remote:node-mini:thr-held"
        let vm = ThreadDetailViewModel(threadID: remoteThreadID, machineID: "env-hub", client: client)
        await vm.load()

        XCTAssertEqual(vm.openResendRequests.count, 1)
        let card = try XCTUnwrap(vm.openResendRequests.first)
        XCTAssertEqual(card.requestID, "resend:run-99")
        XCTAssertEqual(card.heldInputs.map(\.text), ["Switch to Claude after finishing"])

        let targetClaude = ComposerConfiguration(
            modelID: "claude-opus-4-6",
            modelLabel: "Claude Opus 4.6",
            providerInstanceID: "claude-mini",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build
        )
        await vm.updateComposerConfiguration(targetClaude)
        XCTAssertEqual(vm.sendErrorMessage, "Resend or drop the unconfirmed message before switching providers.")
        XCTAssertEqual(vm.composerConfig.modelID, "gpt-6.1-sol")

        let dropped = await vm.resolveResendRequest(requestID: "resend:run-99", outcome: .dropped)
        XCTAssertTrue(dropped)
        XCTAssertTrue(vm.openResendRequests.isEmpty)
        XCTAssertNil(vm.sendErrorMessage)

        let resolveRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let resolveParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(resolveRPC.paramsJSON))
        XCTAssertEqual(resolveParams["threadId"] as? String, "thr-held")
        XCTAssertEqual(resolveParams["outcome"] as? String, "dropped")
        XCTAssertEqual((resolveParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-mini")

        await vm.updateComposerConfiguration(targetClaude)
        XCTAssertNil(vm.sendErrorMessage)
        XCTAssertEqual(vm.composerConfig.modelID, "claude-opus-4-6")
        XCTAssertEqual(vm.composerConfig.providerInstanceID, "claude-mini")
    }

    // MARK: - Unsorted Entries, canRespond:false Preservation, Paginated Feed Suppression & EN/KO Copy

    func testLiveResendUnsortedCanRespondPreservationAndPaginatedFeedSuppression() {
        // Out-of-order seqs + explicit canRespond:false must NOT be clobbered by heldInputs/run.finished.
        let unsortedOpenLines: [[String: Any]] = [
            ["seq": 4, "type": "run.finished", "runId": "run-7", "outcome": "unknown"],
            ["seq": 3, "type": "request.opened", "requestId": "resend:run-7", "runId": "run-7", "kind": "resend", "summary": "Engine could not start.", "canRespond": false],
            ["seq": 2, "type": "run.started", "runId": "run-7", "inputIds": ["in-1"]],
            ["seq": 1, "type": "input.accepted", "inputId": "in-1", "text": "Deploy now", "mode": "followup", "startsRun": true],
        ]
        let stateWhileOpen = LiveGoatCoreClientProjections.extractQueueAndHoldState(from: unsortedOpenLines)
        XCTAssertEqual(stateWhileOpen.openResendRequests.count, 1)
        XCTAssertEqual(stateWhileOpen.openResendRequests.first?.heldInputs.map(\.inputID), ["in-1"])
        XCTAssertEqual(stateWhileOpen.openResendRequests.first?.canRespond, false, "Explicit canRespond:false must not be overwritten to true")

        let resolvedResendLines = unsortedOpenLines + [
            ["seq": 5, "type": "request.resolved", "requestId": "resend:run-7", "outcome": "resend"],
        ]
        let stateAfterResend = LiveGoatCoreClientProjections.extractQueueAndHoldState(from: resolvedResendLines)
        XCTAssertTrue(stateAfterResend.openResendRequests.isEmpty)
        XCTAssertEqual(stateAfterResend.queuedInputs.map(\.inputID), ["in-1"])

        // Paginated request.resolved WITHOUT in-page request.opened must NOT leak approval/question feed rows.
        let paginatedOnlyResolved: [[String: Any]] = [
            ["seq": 50, "type": "request.resolved", "requestId": "resend:run-older", "outcome": "dropped", "at": "2026-12-22T02:00:00Z"],
            ["seq": 51, "type": "request.resolved", "requestId": "resend:run-older-2", "outcome": "resend", "at": "2026-12-22T02:00:01Z"],
            ["seq": 52, "type": "request.resolved", "requestId": "usage_limit:1:run-older", "outcome": "cancel", "at": "2026-12-22T02:00:02Z"],
        ]
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            lines: paginatedOnlyResolved,
            foldedTurns: nil,
            messages: [],
            isStreamingActive: false
        )
        let leakedActivities = (feed?.entries ?? []).compactMap { entry -> ThreadFeedActivity? in
            if case .activity(let act) = entry { return act }
            return nil
        }
        XCTAssertTrue(leakedActivities.isEmpty, "Paginated resend/usage_limit request.resolved must not leak into feed rows")

        // Localized EN/KO copy verification.
        XCTAssertEqual(ThreadResendCardCopy.badge(locale: Locale(identifier: "en_US")), "Unconfirmed message")
        XCTAssertEqual(ThreadResendCardCopy.resendLabel(locale: Locale(identifier: "en_US")), "Resend")
        XCTAssertEqual(ThreadResendCardCopy.dropLabel(locale: Locale(identifier: "en_US")), "Drop")
        XCTAssertEqual(ThreadResendCardCopy.badge(locale: Locale(identifier: "ko_KR")), "확인되지 않은 메시지")
        XCTAssertEqual(ThreadResendCardCopy.resendLabel(locale: Locale(identifier: "ko_KR")), "다시 보내기")
        XCTAssertEqual(ThreadResendCardCopy.dropLabel(locale: Locale(identifier: "ko_KR")), "버리기")
    }
}
