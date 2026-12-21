import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 19 P0 regression suite (Part 2 — Model & Provider Switching, Option Sanitization,
/// Snap-Back Race Prevention, and Remote Catalog / Scoped Cache Isolation).
final class Build19ModelSwitchConfigTests: XCTestCase {

    // MARK: - Failure Mode 1: Same-Provider Instance Preservation & Explicit "default" Handling

    func testSameProviderSwitchPreservesProviderInstanceIdAndCrossProviderUsesTargetCatalog() async throws {
        let (client, bridge, socketID) = try await Build19ModelSwitchResendTests.makeConnectedLiveClient()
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
                  "probe": { "models": [{ "slug": "gpt-6.1-sol", "name": "GPT 6.1 Sol" }] }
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
                            { "id": "fastMode", "label": "Fast", "type": "boolean", "currentValue": false }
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

        // Catalog misses gemini-4-carbon, and caller passes "default": must resolve priorEngine "antigravity-personal".
        let sameSwitch = ComposerConfiguration(
            modelID: "gemini-4-carbon",
            modelLabel: "Gemini 4 Carbon",
            providerInstanceID: "default",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build
        )
        let savedSame = try await client.updateComposerConfiguration(threadID: "env-hub::thr-ag", configuration: sameSwitch)
        XCTAssertEqual(savedSame.providerInstanceID, "antigravity-personal")
        let sameRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let sameSel = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sameRPC.paramsJSON)?["modelSelection"] as? [String: Any])
        XCTAssertEqual(sameSel["instanceId"] as? String, "antigravity-personal")

        // Cross-provider switch with nil providerInstanceID picks target model's provider ("claude-work"), NOT stale priorEngine.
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

    // MARK: - Failure Mode 2: Stale optionSelections Cleanup, .max->xhigh, Non-Reasoning Guard & Dedupe

    func testStaleOptionSelectionsAreFilteredDedupedMappedAndSyncedWithWireOptions() async throws {
        let (client, bridge, socketID) = try await Build19ModelSwitchResendTests.makeConnectedLiveClient()
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "providers": [
                {
                  "instanceId": "codex-work",
                  "driver": "codex",
                  "displayName": "Codex",
                  "enabled": true,
                  "probe": {
                    "models": [
                      {
                        "slug": "gpt-6.1-terra",
                        "name": "GPT 6.1 Terra",
                        "capabilities": {
                          "optionDescriptors": [
                            { "id": "reasoningEffort", "label": "Effort", "type": "select", "role": "reasoning", "options": [{"id":"low","label":"Low"},{"id":"high","label":"High"},{"id":"xhigh","label":"Extra High"}] }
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
                        "slug": "claude-no-reason",
                        "name": "Claude Instant",
                        "capabilities": {
                          "supportsReasoning": true,
                          "optionDescriptors": [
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
                  "probe": { "models": [{ "slug": "replay", "name": "Replay (dev)", "capabilities": { "supportsReasoning": false } }] }
                }
              ]
            }
            """
        )
        bridge.rpcResponder = { method, _ in
            if method == "change_thread" { return (true, #"{"ok":true}"#, nil) }
            return (true, "{}", nil)
        }

        // 1. .max maps to "xhigh" on Codex and syncs into sanitizedConfig.optionSelections while stripping stale fastMode.
        let codexMax = ComposerConfiguration(
            modelID: "gpt-6.1-terra",
            modelLabel: "GPT 6.1 Terra",
            providerInstanceID: "codex-work",
            effort: .max,
            runtimeMode: .fullAccess,
            interactionMode: .build,
            optionSelections: [ProviderOptionSelection(id: "fastMode", value: .bool(true))]
        )
        let savedCodex = try await client.updateComposerConfiguration(threadID: "env-hub::thr-opt", configuration: codexMax)
        XCTAssertEqual(savedCodex.optionSelections, [ProviderOptionSelection(id: "reasoningEffort", value: .string("xhigh"))])
        let codexRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let codexOpts = try XCTUnwrap((LiveGoatCoreClientProjections.parseJSONObject(codexRPC.paramsJSON)?["modelSelection"] as? [String: Any])?["options"] as? [[String: Any]])
        XCTAssertEqual(codexOpts.count, 1)
        XCTAssertEqual(codexOpts.first?["id"] as? String, "reasoningEffort")
        XCTAssertEqual(codexOpts.first?["value"] as? String, "xhigh")

        // 2. Non-empty optionDescriptors WITHOUT reasoning must NOT inject legacy reasoningEffort even if supportsReasoning=true.
        let noReasonConfig = ComposerConfiguration(
            modelID: "claude-no-reason",
            modelLabel: "Claude Instant",
            providerInstanceID: "claude-work",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build,
            optionSelections: [
                ProviderOptionSelection(id: "fastMode", value: .bool(false)),
                ProviderOptionSelection(id: "fastMode", value: .bool(true)),
                ProviderOptionSelection(id: "reasoningEffort", value: .string("high")),
            ]
        )
        let savedNoReason = try await client.updateComposerConfiguration(threadID: "env-hub::thr-opt", configuration: noReasonConfig)
        XCTAssertEqual(savedNoReason.optionSelections, [ProviderOptionSelection(id: "fastMode", value: .bool(true))], "Duplicates dedupe (last wins) and reasoningEffort is not injected")
        let noReasonRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let noReasonOpts = try XCTUnwrap((LiveGoatCoreClientProjections.parseJSONObject(noReasonRPC.paramsJSON)?["modelSelection"] as? [String: Any])?["options"] as? [[String: Any]])
        XCTAssertEqual(noReasonOpts.count, 1)
        XCTAssertEqual(noReasonOpts.first?["id"] as? String, "fastMode")
        XCTAssertEqual(noReasonOpts.first?["value"] as? Bool, true)

        // 3. Prompt-injected option values are stripped.
        let model = ComposerModelOption(
            id: "m1", displayName: "M1", providerLabel: "P", providerInstanceID: "p1",
            optionDescriptors: [
                .select(
                    id: "thought_level", label: "Thinking", description: nil,
                    options: [ProviderOptionChoice(id: "low", label: "Low"), ProviderOptionChoice(id: "injected", label: "Injected")],
                    currentValue: "low", promptInjectedValues: ["injected"], role: .reasoning
                ),
            ]
        )
        XCTAssertTrue(ComposerProviderOptions.selections(validOn: model, from: [ProviderOptionSelection(id: "thought_level", value: .string("injected"))]).isEmpty)
        XCTAssertEqual(LiveThreadEngineConfig.resolveEffort(from: [ProviderOptionSelection(id: "thought_level", value: .string("xhigh"))]), .max)
    }

    // MARK: - Failure Mode 4: Effort Write, Rapid A->B->C, Split card_changed, & ViewModel Error Gate

    func testEffortChangeRapidABCAndPartialCardChangedDoNotSnapBack() async throws {
        let (client, bridge, socketID) = try await Build19ModelSwitchResendTests.makeConnectedLiveClient()
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "providers": [
                {
                  "instanceId": "codex", "driver": "codex", "displayName": "Codex", "enabled": true,
                  "probe": { "models": [{ "slug": "gpt-6.1-sol", "name": "GPT 6.1 Sol", "capabilities": { "optionDescriptors": [{ "id": "reasoningEffort", "label": "Effort", "type": "select", "role": "reasoning", "options": [{"id":"low","label":"Low"},{"id":"high","label":"High"}] }] } }] }
                },
                {
                  "instanceId": "claude", "driver": "claudeAgent", "displayName": "Claude", "enabled": true,
                  "probe": { "models": [{ "slug": "claude-opus-4-6", "name": "Claude Opus 4.6" }] }
                },
                {
                  "instanceId": "antigravity", "driver": "antigravity", "displayName": "Antigravity", "enabled": true,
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
                "id": "thr-race", "kind": "user", "title": "Race", "status": "idle", "interactionMode": "default", "updatedAt": "2026-12-22T02:00:00Z",
                "engine": {
                  "providerInstanceId": "codex", "runtimeMode": "full-access", "cwd": "/tmp/repo",
                  "modelSelection": { "instanceId": "codex", "model": "gpt-6.1-sol", "options": [{"id":"reasoningEffort","value":"low"}] }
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

        // 1. Effort-only change (low -> high) must NOT be wiped by stale card still showing "low"!
        let highEffort = ComposerConfiguration(
            modelID: "gpt-6.1-sol", modelLabel: "GPT 6.1 Sol", providerInstanceID: "codex",
            effort: .high, runtimeMode: .fullAccess, interactionMode: .build
        )
        _ = try await client.updateComposerConfiguration(threadID: "env-hub::thr-race", configuration: highEffort)
        let afterEffort = try await client.loadThreadDetail(threadID: "env-hub::thr-race")
        XCTAssertEqual(afterEffort.composerConfig.effort, .high, "Effort-only change must stick before card_changed catches up")

        // 2. Rapid A -> B (Claude) -> C (Antigravity + Plan): late card_changed(B) must NOT snap back to B!
        let modelB = ComposerConfiguration(modelID: "claude-opus-4-6", modelLabel: "Claude Opus 4.6", providerInstanceID: "claude", effort: .high, runtimeMode: .fullAccess, interactionMode: .build)
        let modelC = ComposerConfiguration(modelID: "gemini-4-neon", modelLabel: "Gemini 4 Neon", providerInstanceID: "antigravity", effort: .high, runtimeMode: .fullAccess, interactionMode: .plan)
        _ = try await client.updateComposerConfiguration(threadID: "env-hub::thr-race", configuration: modelB)
        _ = try await client.updateComposerConfiguration(threadID: "env-hub::thr-race", configuration: modelC)

        // Emit late card_changed(B):
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-race", "kind": "user", "title": "Race", "status": "idle", "interactionMode": "default", "updatedAt": "2026-12-22T02:00:01Z",
                "engine": { "providerInstanceId": "claude", "runtimeMode": "full-access", "cwd": "/tmp/repo", "modelSelection": { "instanceId": "claude", "model": "claude-opus-4-6" } }
              }
            }
            """
        )
        let afterLateB = try await client.loadThreadDetail(threadID: "env-hub::thr-race")
        XCTAssertEqual(afterLateB.composerConfig.modelID, "gemini-4-neon", "Late intermediate card_changed(B) must not snap back rapid A->B->C write")
    }

    @MainActor
    func testViewModelStaleRefreshAndSupersededWriteFailureNeverSnapBackOrLeaveStaleError() async throws {
        let modelA = ComposerConfiguration(modelID: "gpt-6.1-sol", modelLabel: "GPT 6.1 Sol", providerInstanceID: "codex")
        let modelB = ComposerConfiguration(modelID: "claude-opus-4-6", modelLabel: "Claude Opus 4.6", providerInstanceID: "claude")
        let modelC = ComposerConfiguration(modelID: "gemini-4-neon", modelLabel: "Gemini 4 Neon", providerInstanceID: "antigravity")

        let client = Build19ConfigRaceSpyClient(initialConfig: modelA)
        let vm = ThreadDetailViewModel(threadID: "thr-snap", machineID: "env-hub", client: client)
        await vm.load()

        // 1. Stale refresh started before write does not snap back.
        client.holdNextLoad = true
        let staleRefreshTask = Task { await vm.refreshSilently(afterSave: false) }
        await client.waitUntilLoadStarted()

        // 2. Write 1 (modelB) fails while Write 2 (modelC) is already queued and succeeds:
        //    Write 1's failure must NOT leave a stale error banner after Write 2 succeeds.
        client.resultsByModelID = [
            "claude-opus-4-6": .failure(GoatCoreError.rpcFailure(message: "Temporary error")),
            "gemini-4-neon": .success(modelC),
        ]
        let write1 = Task { await vm.updateComposerConfiguration(modelB) }
        let write2 = Task { await vm.updateComposerConfiguration(modelC) }
        await write1.value
        await write2.value

        client.releaseHeldLoad(with: modelA)
        await staleRefreshTask.value

        XCTAssertEqual(vm.composerConfig.modelID, "gemini-4-neon")
        XCTAssertNil(vm.sendErrorMessage, "Superseded Write 1 failure must not leave stale sendErrorMessage after Write 2 succeeds")
    }

    // MARK: - Failure Mode 5: Remote Catalog Isolation, Canonical cacheScopedID & Secondary Host Routing

    func testRemoteMachineCatalogIsolationCanonicalCacheKeyAndSecondaryHostRouting() async throws {
        let secondaryMachine = PersistedPairedMachineRecord(
            environmentID: "env-secondary",
            nodeID: "env-secondary",
            displayName: "Secondary Mac",
            remoteNoisePubB64: "bm9pc2VwdWIy",
            relays: ["wss://relay.goat.si"],
            direct: [],
            hostAddress: "wss://relay.goat.si",
            routeKindRaw: "pen_relay"
        )
        let (client, bridge, socketID) = try await Build19ModelSwitchResendTests.makeConnectedLiveClient(
            extraMachines: [secondaryMachine]
        )

        // Hub has hub-only catalog; remote `node-studio` has NOT pushed its providers yet.
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "providers": [{ "instanceId": "codex-hub", "driver": "codex", "displayName": "Codex Hub", "enabled": true, "probe": { "models": [{ "slug": "gpt-6.1-sol", "name": "GPT 6.1 Sol" }] } }]
            }
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "fleet_summary",
              "seq": 1,
              "machines": [{ "machine": { "nodeId": "node-studio", "name": "Mac Studio" }, "state": "online", "enabled": true }]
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
                "id": "thr-rem-1",
                "machine": { "nodeId": "node-studio", "name": "Mac Studio" },
                "kind": "user",
                "title": "Remote Thread",
                "status": "idle",
                "updatedAt": "2026-12-22T02:00:00Z",
                "engine": {
                  "providerInstanceId": "codex-studio",
                  "runtimeMode": "full-access",
                  "cwd": "/Users/studio/repo",
                  "modelSelection": { "instanceId": "codex-studio", "model": "gpt-6.1-sol" }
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

        // 1. Before remote providers arrive, Hub's `codex-hub` must NEVER leak into remote thread's availableModels or override `codex-studio`.
        let preCatalogDetail = try await client.loadThreadDetail(threadID: "node-studio::thr-rem-1", machineID: "env-hub")
        XCTAssertTrue(preCatalogDetail.availableModels.isEmpty, "Hub catalog must not poison remote machine thread")
        let switchedBeforeCatalog = try await client.updateComposerConfiguration(
            threadID: "node-studio::thr-rem-1",
            configuration: ComposerConfiguration(modelID: "gpt-6.1-terra", modelLabel: "GPT 6.1 Terra", providerInstanceID: nil, effort: .high, runtimeMode: .fullAccess, interactionMode: .build)
        )
        XCTAssertEqual(switchedBeforeCatalog.providerInstanceID, "codex-studio")

        // 2. Canonical cacheScopedID: loadThreadDetail(threadID: "node-studio::thr-rem-1", machineID: "env-hub")
        //    must hit the EXACT same cache key written by updateComposerConfiguration(threadID: "node-studio::thr-rem-1", machineID: nil)!
        let reloaded = try await client.loadThreadDetail(threadID: "node-studio::thr-rem-1", machineID: "env-hub")
        XCTAssertEqual(reloaded.composerConfig.modelID, "gpt-6.1-terra", "Canonical cacheScopedID must prevent snap-back when machineID differs from threadID scope")

        // 3. Bare threadID on secondary paired host routes change_thread to env-secondary (NOT primary env-hub).
        _ = try await client.updateThreadComposerConfiguration(
            threadID: "thr-sec-1",
            machineID: "env-secondary",
            configuration: ComposerConfiguration(modelID: "gemini-4-neon", modelLabel: "Gemini 4 Neon", providerInstanceID: "antigravity")
        )
        let secRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        XCTAssertEqual(secRPC.environmentID, "env-secondary")
    }
}

// MARK: - Spy Client for ViewModel Snap-Back & Supersede Race

private final class Build19ConfigRaceSpyClient: GoatCoreClientForwarding, @unchecked Sendable {
    let base = PreviewGoatCoreClient()
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    private let lock = NSLock()
    var currentConfig: ComposerConfiguration
    var resultsByModelID: [String: Result<ComposerConfiguration, any Error>] = [:]
    var holdNextLoad = false
    private var loadStartedContinuation: CheckedContinuation<Void, Never>?
    private var heldLoadContinuation: CheckedContinuation<ComposerConfiguration, Never>?

    init(initialConfig: ComposerConfiguration) {
        self.currentConfig = initialConfig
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
            if holdNextLoad { holdNextLoad = false; return true }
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
        let outcome = lock.withLock { resultsByModelID[configuration.modelID] }
        switch outcome {
        case .success(let saved):
            lock.withLock { currentConfig = saved }
            return saved
        case .failure(let error):
            throw error
        case nil:
            lock.withLock { currentConfig = configuration }
            return configuration
        }
    }
}
