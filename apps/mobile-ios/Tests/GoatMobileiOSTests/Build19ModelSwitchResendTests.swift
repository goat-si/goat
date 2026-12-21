import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 19 P0 regression suite covering all 5 model-switch & unconfirmed-message resend failure modes:
/// 1. Same-provider model switch preserves exact `providerInstanceId` (never downgrades to `"default"`).
/// 2. Stale `optionSelections` are filtered/sanitized strictly against target model `optionDescriptors`.
/// 3. Unconfirmed held inputs / `RequestKind::Resend` AND open runless requests in `checkpoint.fold.openRequests`
///    hydrate cleanly into Thread Detail, resolve via `resolve_request` (with remote `machine`), and unblock switching.
/// 4. Optimistic snap-back race: in-flight/stale refreshes and partial `card_changed` frames never snap back.
/// 5. Remote machine threads (`goat2-remote:<nodeId>:<rawThreadId>`) use the target remote machine's catalog & card metadata.
final class Build19ModelSwitchResendTests: XCTestCase {

    private static func makeConnectedLiveClient(
        environmentID: String = "env-hub",
        displayName: String = "Hub Mac"
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, String) {
        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain, accessGroup: "test.b19.modelswitch.\(UUID().uuidString)")
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: environmentID,
                nodeID: environmentID,
                displayName: displayName,
                remoteNoisePubB64: "bm9pc2VwdWI",
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: "pen_relay"
            ),
        ])

        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .dev,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: socketID,
            rawJSON: #"{"type":"phone_hello","protocolVersion":2,"hostLabel":"Hub Mac","scopes":["threads:read","threads:write","approvals:decide"]}"#
        )
        return (client, bridge, socketID)
    }

    // MARK: - Failure Mode 1: Same-provider switch preserves exact providerInstanceId

    func testSameProviderModelSwitchPreservesProviderInstanceIdOnCatalogMissAndCrossProviderUsesTargetCatalog() async throws {
        let (client, bridge, socketID) = try await Self.makeConnectedLiveClient()

        // Emit providers for codex-primary + claude-work, intentionally omitting antigravity from catalog
        // to simulate a stale/incomplete catalog when switching models within the thread's own provider.
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "providers": [
                {
                  "instanceId": "codex-primary",
                  "driver": "codex",
                  "displayName": "Codex",
                  "enabled": true,
                  "probe": {
                    "models": [
                      {
                        "slug": "gpt-6.1-sol",
                        "name": "GPT 6.1 Sol",
                        "capabilities": {
                          "optionDescriptors": [
                            { "id": "reasoningEffort", "label": "Reasoning", "type": "select", "options": [{"id":"low","label":"Low"},{"id":"high","label":"High"}] },
                            { "id": "serviceTier", "label": "Speed", "type": "select", "options": [{"id":"standard","label":"Standard"},{"id":"fast","label":"Fast"}] }
                          ]
                        }
                      }
                    ]
                  }
                },
                {
                  "instanceId": "claude-work",
                  "driver": "claudeAgent",
                  "displayName": "Claude",
                  "enabled": true,
                  "probe": {
                    "models": [
                      {
                        "slug": "claude-opus-4-6",
                        "name": "Claude Opus 4.6",
                        "capabilities": {
                          "optionDescriptors": [
                            { "id": "effort", "label": "Effort", "type": "select", "options": [{"id":"low","label":"Low"},{"id":"medium","label":"Medium"},{"id":"high","label":"High"}] },
                            { "id": "fastMode", "label": "Fast mode", "type": "boolean", "currentValue": false }
                          ]
                        }
                      }
                    ]
                  }
                }
              ]
            }
            """
        )

        // Thread is currently on antigravity-personal (not in hub catalog yet) -> switching model with nil providerInstanceID
        // must preserve priorEngine.providerInstanceID ("antigravity-personal"), NEVER downgrade to "default" or another provider.
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-ag",
                "kind": "user",
                "title": "AG thread",
                "status": "idle",
                "updatedAt": "2026-12-22T02:00:00Z",
                "engine": {
                  "providerInstanceId": "antigravity-personal",
                  "runtimeMode": "full-access",
                  "cwd": "/tmp/repo",
                  "modelSelection": { "instanceId": "antigravity-personal", "model": "gemini-4-neon" }
                }
              }
            }
            """
        )
        bridge.rpcResponder = { method, _ in
            if method == "change_thread" { return (true, #"{"ok":true}"#, nil) }
            if method == "read_page" { return (true, #"{"lines":[],"hasMore":false}"#, nil) }
            return (true, "{}", nil)
        }

        let sameProviderSwitch = ComposerConfiguration(
            modelID: "gemini-4-carbon",
            modelLabel: "Gemini 4 Carbon",
            providerInstanceID: nil,
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build
        )
        let savedSame = try await client.updateComposerConfiguration(threadID: "env-hub::thr-ag", configuration: sameProviderSwitch)
        XCTAssertEqual(savedSame.providerInstanceID, "antigravity-personal")
        let sameRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let sameSel = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sameRPC.paramsJSON)?["modelSelection"] as? [String: Any])
        XCTAssertEqual(sameSel["instanceId"] as? String, "antigravity-personal")
        XCTAssertEqual(sameSel["model"] as? String, "gemini-4-carbon")

        // Now switch from codex-primary to claude-opus-4-6 WITHOUT explicit providerInstanceID:
        // must pick claude-work from catalog, NOT stale priorEngine "codex-primary"!
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-cross",
                "kind": "user",
                "title": "Cross switch",
                "status": "idle",
                "updatedAt": "2026-12-22T02:00:00Z",
                "engine": {
                  "providerInstanceId": "codex-primary",
                  "runtimeMode": "full-access",
                  "cwd": "/tmp/repo",
                  "modelSelection": { "instanceId": "codex-primary", "model": "gpt-6.1-sol" }
                }
              }
            }
            """
        )
        let crossSwitch = ComposerConfiguration(
            modelID: "claude-opus-4-6",
            modelLabel: "Claude Opus 4.6",
            providerInstanceID: nil,
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build
        )
        let savedCross = try await client.updateComposerConfiguration(threadID: "env-hub::thr-cross", configuration: crossSwitch)
        XCTAssertEqual(savedCross.providerInstanceID, "claude-work")
        let crossRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let crossSel = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(crossRPC.paramsJSON)?["modelSelection"] as? [String: Any])
        XCTAssertEqual(crossSel["instanceId"] as? String, "claude-work")
    }

    // MARK: - Failure Mode 2: Stale optionSelections cleanup

    func testStaleOptionSelectionsAreFilteredAgainstTargetModelDescriptorsOnChangeThread() async throws {
        let (client, bridge, socketID) = try await Self.makeConnectedLiveClient()
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "providers": [
                {
                  "instanceId": "claude-work",
                  "driver": "claudeAgent",
                  "displayName": "Claude",
                  "enabled": true,
                  "probe": {
                    "models": [
                      {
                        "slug": "claude-opus-4-6",
                        "name": "Claude Opus 4.6",
                        "capabilities": {
                          "optionDescriptors": [
                            { "id": "effort", "label": "Effort", "type": "select", "options": [{"id":"low","label":"Low"},{"id":"high","label":"High"}] },
                            { "id": "fastMode", "label": "Fast", "type": "boolean", "currentValue": false }
                          ]
                        }
                      }
                    ]
                  }
                },
                {
                  "instanceId": "replay",
                  "driver": "replay",
                  "displayName": "Replay",
                  "enabled": true,
                  "probe": {
                    "models": [
                      { "slug": "replay", "name": "Replay (dev)", "capabilities": { "supportsReasoning": false } }
                    ]
                  }
                }
              ]
            }
            """
        )
        bridge.rpcResponder = { method, _ in
            if method == "change_thread" { return (true, #"{"ok":true}"#, nil) }
            return (true, "{}", nil)
        }

        // Switching to Claude while carrying stale Codex options (`reasoningEffort`, `serviceTier`) must strip them.
        let dirtyClaudeConfig = ComposerConfiguration(
            modelID: "claude-opus-4-6",
            modelLabel: "Claude Opus 4.6",
            providerInstanceID: "claude-work",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build,
            optionSelections: [
                ProviderOptionSelection(id: "reasoningEffort", value: .string("xhigh")),
                ProviderOptionSelection(id: "serviceTier", value: .string("fast")),
                ProviderOptionSelection(id: "fastMode", value: .bool(true)),
            ]
        )
        let savedClaude = try await client.updateComposerConfiguration(threadID: "env-hub::thr-opt", configuration: dirtyClaudeConfig)
        let claudeRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let claudeSel = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(claudeRPC.paramsJSON)?["modelSelection"] as? [String: Any])
        let claudeOpts = try XCTUnwrap(claudeSel["options"] as? [[String: Any]])
        let optIDs = Set(claudeOpts.compactMap { $0["id"] as? String })
        XCTAssertFalse(optIDs.contains("reasoningEffort"), "Stale codex reasoningEffort must be stripped for Claude")
        XCTAssertFalse(optIDs.contains("serviceTier"), "Stale codex serviceTier must be stripped for Claude")
        XCTAssertTrue(optIDs.contains("fastMode"))
        XCTAssertTrue(optIDs.contains("effort"))
        XCTAssertFalse(savedClaude.optionSelections.contains(where: { $0.id == "reasoningEffort" || $0.id == "serviceTier" }))

        // Switching to non-reasoning Replay while carrying stale options must send zero options.
        let dirtyReplayConfig = ComposerConfiguration(
            modelID: "replay",
            modelLabel: "Replay (dev)",
            providerInstanceID: "replay",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build,
            optionSelections: [
                ProviderOptionSelection(id: "effort", value: .string("high")),
                ProviderOptionSelection(id: "fastMode", value: .bool(true)),
            ]
        )
        let savedReplay = try await client.updateComposerConfiguration(threadID: "env-hub::thr-opt", configuration: dirtyReplayConfig)
        let replayRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let replaySel = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(replayRPC.paramsJSON)?["modelSelection"] as? [String: Any])
        XCTAssertNil(replaySel["options"], "Replay model has no options and must not receive stale selections")
        XCTAssertTrue(savedReplay.optionSelections.isEmpty)
    }

    // MARK: - Failure Mode 3: Checkpoint openRequests hydration (runless approval/question + resend)

    func testCheckpointFoldOpenRequestsHydratesRunlessApprovalAndQuestionIntoThreadPage() throws {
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
                  }
                ]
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
        let questions = ThreadPendingRequests.questions(in: projected.messages)
        XCTAssertEqual(approvals.map(\.decisionID), ["req-runless-appr"])
        XCTAssertEqual(questions.map(\.decisionID), ["req-runless-q"])
    }

    // MARK: - Failure Mode 4: Optimistic snap-back race (ViewModel + LiveGoatCoreClient partial card_changed)

    @MainActor
    func testViewModelDoesNotSnapBackModelWhenStaleRefreshCompletesDuringOrAfterConfigWrite() async throws {
        let modelA = ComposerConfiguration(modelID: "gpt-6.1-sol", modelLabel: "GPT 6.1 Sol", providerInstanceID: "codex")
        let modelB = ComposerConfiguration(modelID: "gemini-4-neon", modelLabel: "Gemini 4 Neon", providerInstanceID: "antigravity")

        let client = Build19SnapBackSpyClient(initialConfig: modelA)
        let vm = ThreadDetailViewModel(threadID: "thr-snap", machineID: "env-hub", client: client)
        await vm.load()
        XCTAssertEqual(vm.composerConfig.modelID, "gpt-6.1-sol")

        // Start a refresh that will return stale Model A AFTER updateComposerConfiguration begins.
        client.holdNextLoad = true
        let staleRefreshTask = Task { await vm.refreshSilently(afterSave: false) }
        await client.waitUntilLoadStarted()

        // While stale refresh is in-flight, user switches to Model B (and write completes).
        client.configToReturn = modelB
        await vm.updateComposerConfiguration(modelB)
        XCTAssertEqual(vm.composerConfig.modelID, "gemini-4-neon")

        // Now release the stale refresh returning Model A: MUST NOT snap back!
        client.releaseHeldLoad(with: modelA)
        await staleRefreshTask.value
        XCTAssertEqual(vm.composerConfig.modelID, "gemini-4-neon", "Stale refresh started before model switch must not snap back to old model")
    }

    func testPartialCardChangedUpdatingInteractionModeDoesNotSnapBackPendingModelSwitch() async throws {
        let (client, bridge, socketID) = try await Self.makeConnectedLiveClient()
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "providers": [
                {
                  "instanceId": "codex",
                  "driver": "codex",
                  "displayName": "Codex",
                  "enabled": true,
                  "probe": { "models": [{ "slug": "gpt-6.1-sol", "name": "GPT 6.1 Sol" }] }
                },
                {
                  "instanceId": "antigravity",
                  "driver": "antigravity",
                  "displayName": "Antigravity",
                  "enabled": true,
                  "probe": { "models": [{ "slug": "gemini-4-neon", "name": "Gemini 4 Neon" }] }
                }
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
                "id": "thr-split",
                "kind": "user",
                "title": "Split event test",
                "status": "idle",
                "interactionMode": "default",
                "updatedAt": "2026-12-22T02:00:00Z",
                "engine": {
                  "providerInstanceId": "codex",
                  "runtimeMode": "full-access",
                  "cwd": "/tmp/repo",
                  "modelSelection": { "instanceId": "codex", "model": "gpt-6.1-sol" }
                }
              }
            }
            """
        )
        bridge.rpcResponder = { method, _ in
            if method == "change_thread" { return (true, #"{"ok":true}"#, nil) }
            if method == "read_page" { return (true, #"{"lines":[],"hasMore":false}"#, nil) }
            return (true, "{}", nil)
        }

        // User switches model + interactionMode simultaneously.
        let picked = ComposerConfiguration(
            modelID: "gemini-4-neon",
            modelLabel: "Gemini 4 Neon",
            providerInstanceID: "antigravity",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .plan
        )
        _ = try await client.updateComposerConfiguration(threadID: "env-hub::thr-split", configuration: picked)

        // Host first emits intermediate card_changed #1 where interactionMode became "plan"
        // BEFORE SwitchProvider emits card_changed #2 with gemini-4-neon.
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-split",
                "kind": "user",
                "title": "Split event test",
                "status": "idle",
                "interactionMode": "plan",
                "updatedAt": "2026-12-22T02:00:01Z",
                "engine": {
                  "providerInstanceId": "codex",
                  "runtimeMode": "full-access",
                  "cwd": "/tmp/repo",
                  "modelSelection": { "instanceId": "codex", "model": "gpt-6.1-sol" }
                }
              }
            }
            """
        )

        let midDetail = try await client.loadThreadDetail(threadID: "env-hub::thr-split")
        XCTAssertEqual(midDetail.composerConfig.modelID, "gemini-4-neon", "Partial card_changed updating interactionMode must not wipe pending modelSelection")
        XCTAssertEqual(midDetail.composerConfig.providerInstanceID, "antigravity")
    }

    // MARK: - Failure Mode 5: Remote machine thread uses target remote machine's catalog & card metadata

    func testRemoteMachineThreadUsesRemoteCatalogAndRoutesChangeThreadWithRemoteMachine() async throws {
        let (client, bridge, socketID) = try await Self.makeConnectedLiveClient()

        // Hub catalog has ONLY replay.
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "providers": [
                {
                  "instanceId": "hub-replay",
                  "driver": "replay",
                  "displayName": "Replay",
                  "enabled": true,
                  "probe": { "models": [{ "slug": "replay", "name": "Replay (hub)" }] }
                }
              ]
            }
            """
        )

        // Remote machine `node-studio` has its own catalog with `antigravity-studio` / `gemini-4-neon`.
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "machine": { "nodeId": "node-studio", "name": "Mac Studio" },
              "providers": [
                {
                  "instanceId": "antigravity-studio",
                  "driver": "antigravity",
                  "displayName": "Antigravity",
                  "enabled": true,
                  "probe": {
                    "models": [
                      {
                        "slug": "gemini-4-neon",
                        "name": "Gemini 4 Neon",
                        "capabilities": {
                          "optionDescriptors": [
                            { "id": "thoughtLevel", "label": "Thinking", "type": "select", "role": "reasoning", "options": [{"id":"low","label":"Low"},{"id":"high","label":"High"}] }
                          ]
                        }
                      },
                      {
                        "slug": "gemini-4-carbon",
                        "name": "Gemini 4 Carbon",
                        "capabilities": {
                          "optionDescriptors": [
                            { "id": "thoughtLevel", "label": "Thinking", "type": "select", "role": "reasoning", "options": [{"id":"low","label":"Low"},{"id":"high","label":"High"}] }
                          ]
                        }
                      }
                    ]
                  }
                }
              ]
            }
            """
        )

        // Fleet peer & remote thread card.
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "fleet_summary",
              "seq": 1,
              "machines": [
                { "machine": { "nodeId": "node-studio", "name": "Mac Studio" }, "state": "online", "enabled": true }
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
                "id": "thr-remote-1",
                "machine": { "nodeId": "node-studio", "name": "Mac Studio" },
                "kind": "user",
                "title": "Remote Studio Thread",
                "status": "idle",
                "updatedAt": "2026-12-22T02:00:00Z",
                "engine": {
                  "providerInstanceId": "antigravity-studio",
                  "runtimeMode": "full-access",
                  "cwd": "/Users/studio/repo",
                  "modelSelection": { "instanceId": "antigravity-studio", "model": "gemini-4-neon" }
                }
              }
            }
            """
        )

        bridge.rpcResponder = { method, _ in
            if method == "read_page" { return (true, #"{"lines":[],"hasMore":false}"#, nil) }
            if method == "change_thread" { return (true, #"{"ok":true}"#, nil) }
            return (true, "{}", nil)
        }

        let remoteThreadID = "env-hub::goat2-remote:node-studio:thr-remote-1"
        let detail = try await client.loadThreadDetail(threadID: remoteThreadID)
        XCTAssertEqual(detail.availableModels.map(\.id), ["gemini-4-neon", "gemini-4-carbon"], "Remote thread must expose target machine's catalog, not Hub's")
        XCTAssertEqual(detail.composerConfig.modelID, "gemini-4-neon")
        XCTAssertEqual(detail.composerConfig.providerInstanceID, "antigravity-studio")

        let nextConfig = ComposerConfiguration(
            modelID: "gemini-4-carbon",
            modelLabel: "Gemini 4 Carbon",
            providerInstanceID: nil,
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build
        )
        _ = try await client.updateComposerConfiguration(threadID: remoteThreadID, configuration: nextConfig)
        let rpc = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
        XCTAssertEqual(params["threadId"] as? String, "thr-remote-1")
        let machine = try XCTUnwrap(params["machine"] as? [String: Any])
        XCTAssertEqual(machine["nodeId"] as? String, "node-studio")
        let sel = try XCTUnwrap(params["modelSelection"] as? [String: Any])
        XCTAssertEqual(sel["instanceId"] as? String, "antigravity-studio")
        XCTAssertEqual(sel["model"] as? String, "gemini-4-carbon")
        let opts = try XCTUnwrap(sel["options"] as? [[String: Any]])
        XCTAssertEqual(opts.first?["id"] as? String, "thoughtLevel")
        XCTAssertEqual(opts.first?["value"] as? String, "high")
    }

    // MARK: - Failure Mode 3 (End-to-End): Resend / Drop Card Hydration, Remote Routing & Unblocking Provider Switch

    @MainActor
    func testCheckpointFoldHeldInputsAndLiveResendHydrateResolveRemoteAndUnblockProviderSwitch() async throws {
        let (client, bridge, socketID) = try await Self.makeConnectedLiveClient()

        // Register providers & fleet peer for a remote machine thread holding an unconfirmed message.
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "fleet_summary",
              "seq": 1,
              "machines": [
                { "machine": { "nodeId": "node-mini", "name": "Mac Mini" }, "state": "online", "enabled": true }
              ]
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
                    "inputs": [
                      { "inputId": "in-held-1", "text": "Switch to Claude after finishing", "mode": "followup" }
                    ]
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

        // 1. Hydrated Resend/Drop card is immediately visible above composer.
        XCTAssertEqual(vm.openResendRequests.count, 1)
        let card = try XCTUnwrap(vm.openResendRequests.first)
        XCTAssertEqual(card.requestID, "resend:run-99")
        XCTAssertEqual(card.runID, "run-99")
        XCTAssertEqual(card.summary, "Not sure the last message reached the agent. Resend or drop it?")
        XCTAssertEqual(card.heldInputs.map(\.text), ["Switch to Claude after finishing"])

        // 2. Trying to switch providers before resolving fails with the exact host blocker error.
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

        // 3. Tapping Drop sends resolve_request { outcome: "dropped", machine: { nodeId: "node-mini" } },
        //    clears the card + stale blocker error banner immediately!
        let dropped = await vm.resolveResendRequest(requestID: "resend:run-99", outcome: .dropped)
        XCTAssertTrue(dropped)
        XCTAssertTrue(vm.openResendRequests.isEmpty)
        XCTAssertNil(vm.sendErrorMessage, "Resolving unconfirmed message must clear stale switch blocker error")

        let resolveRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let resolveParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(resolveRPC.paramsJSON))
        XCTAssertEqual(resolveParams["threadId"] as? String, "thr-held")
        XCTAssertEqual(resolveParams["requestId"] as? String, "resend:run-99")
        XCTAssertEqual(resolveParams["outcome"] as? String, "dropped")
        XCTAssertEqual((resolveParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-mini")

        // 4. Provider switch now succeeds immediately and sticks!
        await vm.updateComposerConfiguration(targetClaude)
        XCTAssertNil(vm.sendErrorMessage)
        XCTAssertEqual(vm.composerConfig.modelID, "claude-opus-4-6")
        XCTAssertEqual(vm.composerConfig.providerInstanceID, "claude-mini")
    }

    func testLiveResendOpenedAndResolvedTransitionsHeldInputsAndDoesNotLeakFeedRows() throws {
        let openLines: [[String: Any]] = [
            ["seq": 1, "type": "input.accepted", "inputId": "in-1", "text": "Deploy now", "mode": "followup", "startsRun": true],
            ["seq": 2, "type": "run.started", "runId": "run-7", "inputIds": ["in-1"]],
            ["seq": 3, "type": "request.opened", "requestId": "resend:run-7", "runId": "run-7", "kind": "resend", "summary": "Engine could not start. Retry or drop?"],
            ["seq": 4, "type": "run.finished", "runId": "run-7", "outcome": "unknown"],
        ]
        let stateWhileOpen = LiveGoatCoreClientProjections.extractQueueAndHoldState(from: openLines)
        XCTAssertEqual(stateWhileOpen.openResendRequests.count, 1)
        XCTAssertEqual(stateWhileOpen.openResendRequests.first?.requestID, "resend:run-7")
        XCTAssertEqual(stateWhileOpen.openResendRequests.first?.heldInputs.map(\.inputID), ["in-1"])

        let resolvedResendLines = openLines + [
            ["seq": 5, "type": "request.resolved", "requestId": "resend:run-7", "outcome": "resend"],
        ]
        let stateAfterResend = LiveGoatCoreClientProjections.extractQueueAndHoldState(from: resolvedResendLines)
        XCTAssertTrue(stateAfterResend.openResendRequests.isEmpty)
        XCTAssertEqual(stateAfterResend.queuedInputs.map(\.inputID), ["in-1"], "Resend returns held inputs to front of queue")

        // Feed projection must NOT emit a spurious approval/question work-log row for resolved resend holds.
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            lines: resolvedResendLines,
            foldedTurns: nil,
            messages: [],
            isStreamingActive: false
        )
        let leakedActivities = (feed?.entries ?? []).compactMap { entry -> ThreadFeedActivity? in
            if case .activity(let act) = entry { return act }
            return nil
        }
        XCTAssertTrue(leakedActivities.isEmpty, "Resolved resend request must not leak into approval/question feed work-log rows")
    }

    func testResendCardLocalizedCopyAndPromptInjectedOptionFiltering() {
        XCTAssertEqual(ThreadResendCardCopy.badge(locale: Locale(identifier: "en_US")), "Unconfirmed message")
        XCTAssertEqual(ThreadResendCardCopy.resendLabel(locale: Locale(identifier: "en_US")), "Resend")
        XCTAssertEqual(ThreadResendCardCopy.dropLabel(locale: Locale(identifier: "en_US")), "Drop")
        XCTAssertEqual(ThreadResendCardCopy.badge(locale: Locale(identifier: "ko_KR")), "확인되지 않은 메시지")
        XCTAssertEqual(ThreadResendCardCopy.resendLabel(locale: Locale(identifier: "ko_KR")), "다시 보내기")
        XCTAssertEqual(ThreadResendCardCopy.dropLabel(locale: Locale(identifier: "ko_KR")), "삭제")

        let model = ComposerModelOption(
            id: "test-model",
            displayName: "Test Model",
            providerLabel: "Test",
            providerInstanceID: "test-inst",
            optionDescriptors: [
                .select(
                    id: "effort",
                    label: "Effort",
                    description: nil,
                    options: [
                        ProviderOptionChoice(id: "low", label: "Low"),
                        ProviderOptionChoice(id: "injected_only", label: "Injected"),
                    ],
                    currentValue: "low",
                    promptInjectedValues: ["injected_only"],
                    role: .reasoning
                ),
            ]
        )
        let filtered = ComposerProviderOptions.selections(
            validOn: model,
            from: [
                ProviderOptionSelection(id: "effort", value: .string("injected_only")),
                ProviderOptionSelection(id: "stale", value: .bool(true)),
            ]
        )
        XCTAssertTrue(filtered.isEmpty, "Prompt-injected select values and unknown options must be excluded")
    }
}

// MARK: - Spy Client for ViewModel Snap-Back Race

private final class Build19SnapBackSpyClient: GoatCoreClientForwarding, @unchecked Sendable {
    let base: PreviewGoatCoreClient = PreviewGoatCoreClient()
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    private let lock = NSLock()
    var currentConfig: ComposerConfiguration
    var configToReturn: ComposerConfiguration
    var holdNextLoad = false
    private var loadStartedContinuation: CheckedContinuation<Void, Never>?
    private var heldLoadContinuation: CheckedContinuation<ComposerConfiguration, Never>?

    init(initialConfig: ComposerConfiguration) {
        self.currentConfig = initialConfig
        self.configToReturn = initialConfig
    }

    func waitUntilLoadStarted() async {
        await withCheckedContinuation { cont in
            lock.withLock {
                if heldLoadContinuation != nil {
                    cont.resume()
                } else {
                    loadStartedContinuation = cont
                }
            }
        }
    }

    func releaseHeldLoad(with config: ComposerConfiguration) {
        let cont: CheckedContinuation<ComposerConfiguration, Never>? = lock.withLock {
            let c = heldLoadContinuation
            heldLoadContinuation = nil
            return c
        }
        cont?.resume(returning: config)
    }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        let shouldHold = lock.withLock { () -> Bool in
            if holdNextLoad {
                holdNextLoad = false
                return true
            }
            return false
        }
        let cfg: ComposerConfiguration
        if shouldHold {
            cfg = await withCheckedContinuation { cont in
                let started = lock.withLock { () -> CheckedContinuation<Void, Never>? in
                    heldLoadContinuation = cont
                    let s = loadStartedContinuation
                    loadStartedContinuation = nil
                    return s
                }
                started?.resume()
            }
        } else {
            cfg = lock.withLock { currentConfig }
        }
        return ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: threadID, title: "Snap test", projectName: "Repo", machineName: "Hub",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false,
                machineID: machineID ?? "env-hub", projectID: "p1"
            ),
            messages: [],
            activeModelLabel: cfg.modelLabel,
            composerConfig: cfg
        )
    }

    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration {
        let ret = lock.withLock {
            currentConfig = configToReturn
            return configToReturn
        }
        return ret
    }
}
