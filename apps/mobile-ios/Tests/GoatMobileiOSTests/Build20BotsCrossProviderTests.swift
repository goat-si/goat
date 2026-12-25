import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 20 P0 Lane iOS-20B regression & verification suite:
/// - `S1-P0-2`: Bot cross-provider switch sends target `instanceId`, populates `providerInstanceID`,
///   and sends `change_thread` with `machine` on remote secondary chat tabs instead of `update_bot`.
/// - `S1-P1-3`: `GoatBotFullViewModel.updateModel` serialization, anti-snap-back fencing, and
///   `deferred_bot_switch` UX ("Switching to <provider> next turn · Switch now").
/// - `S1-P1-4`: Remote Hub bot routines fail closed (never hitting the secondary transport host).
/// - `S1-P1-5`: `SettingsBot*Model` surfaces real redacted host rejection errors instead of swallowing them.
/// - `S2-P1-1`: Bot message actions include Quote Reply, Edit, Retry, Cancel queued, Delete.
/// - `S2-P1-5`: Bot Chat Find wires `onReveal:` and scrolls to matched rows.
/// - `S2-P1-10`: Bot Chat Stop button Dark Mode contrast meets WCAG AA (>= 4.5:1) across all palettes.
@MainActor
final class Build20BotsCrossProviderTests: XCTestCase {
    // MARK: - Helpers

    private final class CapturedRPCLog: @unchecked Sendable {
        private let lock = NSLock()
        private var entries: [(method: String, paramsJSON: String)] = []

        func record(method: String, paramsJSON: String) {
            lock.withLock { entries.append((method, paramsJSON)) }
        }

        var all: [(method: String, paramsJSON: String)] {
            lock.withLock { entries }
        }
    }

    private func waitUntil(
        maxYields: Int = 500,
        _ predicate: @MainActor () async -> Bool
    ) async {
        for _ in 0..<maxYields {
            if await predicate() { return }
            await Task.yield()
        }
    }

    private static var iosSourcesRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)
    }

    private static func readSource(_ relativePath: String) throws -> String {
        try String(
            contentsOf: iosSourcesRoot.appendingPathComponent(relativePath),
            encoding: .utf8
        )
    }

    private static func makeClient() -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend())
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        return (client, bridge)
    }

    private static func buildSamplePenQrV2Base64URL(nodeByte: UInt8, pubByte: UInt8) -> String {
        let expiresAt: UInt32 = 1_900_000_000
        var bytes: [UInt8] = [2]
        bytes.append(contentsOf: Array(repeating: nodeByte, count: 16))
        bytes.append(contentsOf: Array(repeating: pubByte, count: 32))
        bytes.append(contentsOf: Array(repeating: 0x33, count: 32))
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        let relayASCII = Array("wss://158-180-76-7.sslip.io".utf8)
        bytes.append(1)
        bytes.append(UInt8(relayASCII.count))
        bytes.append(contentsOf: relayASCII)
        bytes.append(0)
        return Data(bytes).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    @discardableResult
    private static func pairHost(
        client: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        environmentID: String,
        label: String,
        seedByte: UInt8,
        scopes: [String] = ["orchestration:read", "orchestration:operate", "settings:write", "filesystem:read"],
        capabilities: [String] = ["host_memory", "bot_chat_tabs/1", "artifacts/1", "mobile_routine_crud/1"]
    ) async throws -> String {
        let b64url = buildSamplePenQrV2Base64URL(nodeByte: seedByte, pubByte: seedByte &+ 1)
        bridge.pairHttpResponder = { method, path, _ in
            if method == "POST", path == "/api/pen/pair" {
                return PenPairingHttpResponse(status: 202, bodyText: #"{"status":"pending"}"#)
            }
            let bodyObj: [String: Any] = [
                "environmentId": environmentID,
                "label": label,
                "relays": ["wss://158-180-76-7.sslip.io"],
            ]
            return PenPairingHttpResponse(status: 200, bodyText: LiveGoatCoreClientProjections.encodeJSON(bodyObj))
        }
        _ = try await client.pairMachine(input: .pairingURI("goat2://pair?pen=\(b64url)"))
        await client.waitForDrainIdle()
        let req = try XCTUnwrap(bridge.openedSockets.last(where: { $0.socketID.contains(environmentID) }))
        let helloObj: [String: Any] = [
            "type": "phone_hello",
            "environmentId": environmentID,
            "label": label,
            "trustLevel": "owner",
            "scopes": scopes,
            "capabilities": capabilities,
        ]
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: req.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(helloObj)
        )
        await client.waitForDrainIdle()
        return req.socketID
    }

    private static func emitCatalogAndBot(
        bridge: FakeNativeClientBridge,
        environmentID: String,
        socketID: String,
        botID: String = "bot-main",
        sessionThreadID: String = "thr-bot-main",
        defaultInstanceID: String = "codex",
        defaultModelID: String = "gpt-5"
    ) {
        let catalogFrame: [String: Any] = [
            "type": "provider_catalog",
            "providers": [
                [
                    "instanceId": "codex",
                    "provider": "codex",
                    "label": "Codex",
                    "models": [
                        ["slug": "gpt-5", "name": "GPT-5", "supportsReasoning": true],
                    ],
                ],
                [
                    "instanceId": "claude",
                    "provider": "claude",
                    "label": "Claude",
                    "models": [
                        ["slug": "claude-opus-4", "name": "Claude Opus 4", "supportsReasoning": true],
                    ],
                ],
            ],
        ]
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(catalogFrame)
        )

        let botChangedFrame: [String: Any] = [
            "type": "bot_changed",
            "subId": "bot-sub",
            "bot": [
                "botId": botID,
                "name": "GOAT Bot",
                "role": "main",
                "sessionThreadId": sessionThreadID,
                "runtimeMode": "full-access",
                "defaultModelSelection": [
                    "instanceId": defaultInstanceID,
                    "model": defaultModelID,
                    "options": [["id": "reasoningEffort", "value": "high"]],
                ],
            ],
        ]
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(botChangedFrame)
        )
    }

    private static func setupRemotePoolHubBot(
        client: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        secondaryEnvID: String = "env-sec",
        hubNodeID: String = "hub-remote-1",
        botID: String = "bot-hub",
        sessionThreadID: String = "thr-hub-main",
        secondaryTabThreadID: String = "thr-hub-tab-2"
    ) async throws -> String {
        let sock = try await pairHost(
            client: client,
            bridge: bridge,
            environmentID: secondaryEnvID,
            label: "MacBook Secondary",
            seedByte: 0x51
        )
        let statusFrame: [String: Any] = [
            "type": "host_status",
            "subId": "hs",
            "mobileRoutineCrud": true,
            "poolOwner": [
                "v": 1,
                "phase": "ready",
                "clusterId": "cl-1",
                "nodeId": hubNodeID,
                "generation": "3",
                "rosterRevision": "1",
                "roster": ["main": botID],
            ],
            "poolMain": [
                "nodeId": hubNodeID,
                "botId": botID,
            ],
            "fleetPeers": [
                [
                    "nodeId": hubNodeID,
                    "label": "Mac Studio Hub",
                    "online": true,
                    "isHub": true,
                ],
            ],
        ]
        bridge.emitInboundFrame(
            environmentID: secondaryEnvID,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(statusFrame)
        )
        let catalogFrame: [String: Any] = [
            "type": "provider_catalog",
            "providers": [
                [
                    "instanceId": "codex",
                    "provider": "codex",
                    "label": "Codex",
                    "models": [["slug": "gpt-5", "name": "GPT-5"]],
                ],
                [
                    "instanceId": "claude",
                    "provider": "claude",
                    "label": "Claude",
                    "models": [["slug": "claude-opus-4", "name": "Claude Opus 4"]],
                ],
            ],
        ]
        bridge.emitInboundFrame(
            environmentID: secondaryEnvID,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(catalogFrame)
        )
        await client.waitForDrainIdle()

        let remoteBotProfile: [String: Any] = [
            "botId": botID,
            "name": "Hub Bot",
            "role": "main",
            "sessionThreadId": sessionThreadID,
            "runtimeMode": "full-access",
            "defaultModelSelection": [
                "instanceId": "codex",
                "model": "gpt-5",
            ],
            "chatTabs": [
                ["threadId": secondaryTabThreadID, "title": "Side Tab"],
            ],
        ]
        let remoteBotsReply = LiveGoatCoreClientProjections.encodeJSON(["bots": [remoteBotProfile]])
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" {
                return (true, remoteBotsReply, nil)
            }
            return (true, "{}", nil)
        }
        _ = try await client.goatBotList()
        return sock
    }

    // MARK: - S1-P0-2: Bot cross-provider switch + remote secondary tab change_thread

    func testS1P0_2_CrossProviderSwitchSendsTargetInstanceIDAndPopulatesModelOptionInstanceID() async throws {
        let (client, bridge) = Self.makeClient()
        let sock = try await Self.pairHost(
            client: client,
            bridge: bridge,
            environmentID: "env-local",
            label: "Mac Studio",
            seedByte: 0x41
        )
        Self.emitCatalogAndBot(bridge: bridge, environmentID: "env-local", socketID: sock)
        await client.waitForDrainIdle()

        let bots = try await client.goatBotList()
        let bot = try XCTUnwrap(bots.first)
        XCTAssertEqual(
            bot.modelState?.configuration.providerInstanceID,
            "codex",
            "buildModelState must populate configuration.providerInstanceID from defaultModelSelection"
        )

        let log = CapturedRPCLog()
        let updateReply = LiveGoatCoreClientProjections.encodeJSON([
            "bot": [
                "botId": "bot-main",
                "name": "GOAT Bot",
                "role": "main",
                "sessionThreadId": "thr-bot-main",
                "runtimeMode": "full-access",
                "defaultModelSelection": [
                    "instanceId": "claude",
                    "model": "claude-opus-4",
                ],
            ],
        ])
        bridge.rpcResponder = { method, paramsJSON in
            log.record(method: method, paramsJSON: paramsJSON)
            return (true, updateReply, nil)
        }

        // Cross-provider switch where caller passes providerInstanceID: nil.
        // Must NEVER fall back to the OLD existingInstanceID ("codex")!
        let nextConfig = ComposerConfiguration(
            modelID: "claude-opus-4",
            modelLabel: "Claude Opus 4",
            providerInstanceID: nil,
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build
        )
        let updated = try await client.goatBotUpdateModel(
            botID: "env-local::bot-main",
            chatID: "thr-bot-main",
            configuration: nextConfig
        )
        let lastCall = try XCTUnwrap(log.all.last)
        XCTAssertEqual(lastCall.method, "update_bot")
        let capturedParams = LiveGoatCoreClientProjections.parseJSONObject(lastCall.paramsJSON)
        let selection = try XCTUnwrap(capturedParams?["defaultModelSelection"] as? [String: Any])
        XCTAssertEqual(
            selection["instanceId"] as? String,
            "claude",
            "Cross-provider switch must send target provider instanceId 'claude', never old 'codex'"
        )
        XCTAssertEqual(selection["model"] as? String, "claude-opus-4")
        XCTAssertEqual(updated.configuration.providerInstanceID, "claude")
    }

    func testS1P0_2_RemoteHubSecondaryTabSendsChangeThreadWithMachineInsteadOfUpdateBot() async throws {
        let (client, bridge) = Self.makeClient()
        _ = try await Self.setupRemotePoolHubBot(client: client, bridge: bridge)

        let log = CapturedRPCLog()
        bridge.rpcResponder = { method, paramsJSON in
            log.record(method: method, paramsJSON: paramsJSON)
            return (true, "{}", nil)
        }

        let nextConfig = ComposerConfiguration(
            modelID: "claude-opus-4",
            modelLabel: "Claude Opus 4",
            providerInstanceID: "claude",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build
        )
        _ = try await client.goatBotUpdateModel(
            botID: "hub-remote-1::bot-hub",
            chatID: "thr-hub-tab-2",
            configuration: nextConfig
        )

        // The app can ask for other things meanwhile, so only the two calls this is about are read, and once.
        let changes = log.all.filter { ["change_thread", "update_bot"].contains($0.method) }
        XCTAssertEqual(
            changes.map(\.method),
            ["change_thread"],
            "Remote Hub bot secondary tab must send change_thread, never update_bot (which mutates global default)"
        )
        let capturedParams = changes.last.flatMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) }
        XCTAssertEqual(capturedParams?["threadId"] as? String, "thr-hub-tab-2")
        let machine = try XCTUnwrap(capturedParams?["machine"] as? [String: Any])
        XCTAssertEqual(machine["nodeId"] as? String, "hub-remote-1")
        let selection = try XCTUnwrap(capturedParams?["modelSelection"] as? [String: Any])
        XCTAssertEqual(selection["instanceId"] as? String, "claude")
        XCTAssertEqual(selection["model"] as? String, "claude-opus-4")
        XCTAssertNil(capturedParams?["runtimeMode"], "Remote Hub secondary tab must omit runtimeMode")
    }

    func testS1P0_2_ModelInstanceResolverAndMergeBotModelsPreserveMultiInstanceAndRejectStaleProvider() {
        let catalog = [
            ComposerModelOption(id: "gpt-5", displayName: "GPT-5", providerLabel: "Codex", providerInstanceID: "codex-work"),
            ComposerModelOption(id: "gpt-5-mini", displayName: "GPT-5 Mini", providerLabel: "Codex", providerInstanceID: "codex-work"),
            ComposerModelOption(id: "claude-opus-4", displayName: "Claude Opus 4", providerLabel: "Claude", providerInstanceID: nil),
        ]
        let choices = [
            SettingsBotModelChoice(instanceID: "codex-personal", model: "gpt-5", label: "GPT-5 Personal", providerLabel: "Codex"),
            SettingsBotModelChoice(instanceID: "claude-inst", model: "claude-opus-4", label: "Claude Opus 4", providerLabel: "Claude"),
        ]
        let merged = LiveGoatCoreClient.mergeBotModels(catalogModels: catalog, modelChoices: choices)
        XCTAssertEqual(
            merged.first(where: { $0.id == "claude-opus-4" })?.providerInstanceID,
            "claude-inst",
            "mergeBotModels must backfill nil providerInstanceID from modelChoices"
        )
        XCTAssertTrue(
            merged.contains(where: { $0.id == "gpt-5" && $0.providerInstanceID == "codex-personal" }),
            "mergeBotModels must preserve second provider instance with same model slug"
        )

        // Passing stale old instanceId ("codex-work") alongside "claude-opus-4" must resolve "claude-inst".
        let crossResolved = LiveGoatCoreClient.resolveBotModelInstanceID(
            requestedModelID: "claude-opus-4",
            requestedProviderInstanceID: "codex-work",
            existingInstanceID: "codex-work",
            catalogModels: merged,
            modelChoices: choices
        )
        XCTAssertEqual(crossResolved, "claude-inst")

        // Same-provider switch preserves existing multi-instance ID.
        let sameResolved = LiveGoatCoreClient.resolveBotModelInstanceID(
            requestedModelID: "gpt-5-mini",
            requestedProviderInstanceID: nil,
            existingInstanceID: "codex-work",
            catalogModels: merged,
            modelChoices: choices
        )
        XCTAssertEqual(sameResolved, "codex-work")
    }

    // MARK: - S1-P1-3: Serialized updateModel + anti-snap-back + deferred_bot_switch UX

    private actor SequencedModelSwitchService: GoatBotFullServicing {
        let bot: GoatBotFullBot
        var initialSnapshot: GoatBotChatSnapshot
        private var streamContinuation: AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation?
        private var pendingContinuations: [String: CheckedContinuation<GoatBotModelState, any Error>] = [:]
        private(set) var updateOrder: [String] = []
        private(set) var stopCalls = 0
        var delayUpdates = true

        init(bot: GoatBotFullBot, initialSnapshot: GoatBotChatSnapshot) {
            self.bot = bot
            self.initialSnapshot = initialSnapshot
        }

        func listBots() async throws -> [GoatBotFullBot] { [bot] }
        func loadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot { initialSnapshot }
        nonisolated func chatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
            AsyncThrowingStream { cont in
                Task { await self.setContinuation(cont) }
            }
        }
        private func setContinuation(_ cont: AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation) {
            streamContinuation = cont
        }
        func yieldEvent(_ event: GoatBotStreamEvent) {
            streamContinuation?.yield(event)
        }
        func send(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws {}
        func stopTurn(botID: String, chatID: String) async throws { stopCalls += 1 }
        func resetSession(botID: String, chatID: String) async throws {}
        func resetBotMemory(botID: String) async throws {}
        func respondToApproval(botID: String, chatID: String, requestID: String, decision: GoatBotApprovalDecision) async throws {}
        func openChat(botID: String) async throws -> GoatBotChat { GoatBotChat(id: "c2", title: "New") }
        func closeChat(botID: String, chatID: String) async throws {}
        func dismissBriefing(botID: String, briefingID: String) async throws {}
        func snoozeBriefingItem(botID: String, briefingID: String, causeKey: String, duration: GoatBotSnoozeDuration) async throws {}
        func muteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws {}
        func loadHome(botID: String) async throws -> GoatBotHomeSnapshot {
            GoatBotHomeSnapshot(botID: botID, machineLabel: "Mac", routines: [], channels: .ready([]))
        }
        func setRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine {
            throw GoatBotServiceError.failed("unused")
        }
        func runRoutineNow(botID: String, routineID: String) async throws {}
        func upsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws {}
        func deleteRoutine(botID: String, routineID: String) async throws {}

        func updateModel(botID: String, chatID: String, configuration: ComposerConfiguration) async throws -> GoatBotModelState {
            updateOrder.append(configuration.modelID)
            if !delayUpdates {
                return GoatBotModelState(
                    providerID: configuration.providerInstanceID ?? "provider",
                    configuration: configuration,
                    availableModels: bot.modelState?.availableModels ?? [],
                    canChange: true,
                    canUpdateRuntime: true
                )
            }
            return try await withCheckedThrowingContinuation { cont in
                pendingContinuations[configuration.modelID] = cont
            }
        }

        func finishUpdate(modelID: String, result: Result<GoatBotModelState, any Error>) {
            guard let cont = pendingContinuations.removeValue(forKey: modelID) else { return }
            cont.resume(with: result)
        }

        func hasPendingUpdate(for modelID: String) -> Bool {
            pendingContinuations[modelID] != nil
        }

        func setDelayUpdates(_ delay: Bool) {
            delayUpdates = delay
        }

        var cancelQueuedCalls: [String] = []
        var cancelQueuedError: (any Error)?
        func setCancelQueuedError(_ err: (any Error)?) { cancelQueuedError = err }
        func cancelQueued(botID: String, chatID: String, inputID: String) async throws {
            cancelQueuedCalls.append(inputID)
            if let cancelQueuedError { throw cancelQueuedError }
        }
    }

    func testS1P1_3_UpdateModelSerializesRapidSwitchesAndFencesStaleSnapshotSnapBack() async throws {
        let models = [
            ComposerModelOption(id: "gpt-5", displayName: "GPT-5", providerLabel: "Codex", providerInstanceID: "codex"),
            ComposerModelOption(id: "claude-opus-4", displayName: "Claude Opus 4", providerLabel: "Claude", providerInstanceID: "claude"),
            ComposerModelOption(id: "gemini-2.5-pro", displayName: "Gemini 2.5 Pro", providerLabel: "Gemini", providerInstanceID: "gemini"),
        ]
        let codexState = GoatBotModelState(
            providerID: "codex",
            configuration: ComposerConfiguration(modelID: "gpt-5", modelLabel: "GPT-5", providerInstanceID: "codex"),
            availableModels: models,
            canChange: true,
            canUpdateRuntime: true
        )
        let bot = GoatBotFullBot(
            id: "env::bot",
            name: "GOAT Bot",
            machineName: "Mac",
            machineID: "env",
            isConnected: true,
            chats: [GoatBotChat(id: "thr-1", title: "GOAT Bot")],
            isMain: true,
            modelState: codexState
        )
        let snap = GoatBotChatSnapshot(botID: bot.id, chatID: "thr-1", rows: [], turnRunning: false, modelState: codexState)
        let service = SequencedModelSwitchService(bot: bot, initialSnapshot: snap)
        let vm = GoatBotFullViewModel(service: service)
        await vm.start()
        await waitUntil { vm.loadPhase == .loaded }

        let claudeConfig = ComposerConfiguration(modelID: "claude-opus-4", modelLabel: "Claude Opus 4", providerInstanceID: "claude")
        let geminiConfig = ComposerConfiguration(modelID: "gemini-2.5-pro", modelLabel: "Gemini 2.5 Pro", providerInstanceID: "gemini")
        let claudeState = GoatBotModelState(providerID: "claude", configuration: claudeConfig, availableModels: models)
        let geminiState = GoatBotModelState(providerID: "gemini", configuration: geminiConfig, availableModels: models)

        // Fire first switch (codex -> claude)
        vm.updateModel(claudeConfig)
        await waitUntil { await service.hasPendingUpdate(for: "claude-opus-4") }

        // While updateModel(claude) is in flight, a stale snapshot arrives with old codex model!
        await service.yieldEvent(.snapshot(snap))
        await waitUntil(maxYields: 30) { false }
        XCTAssertEqual(
            vm.activeModelState?.configuration.modelID,
            "claude-opus-4",
            "Stale snapshot arriving while updateModel is in flight must never snap back to old model"
        )

        // Fire second switch (claude -> gemini) before first resolves.
        vm.updateModel(geminiConfig)
        await waitUntil(maxYields: 30) { false }

        let geminiStartedConcurrently = await service.hasPendingUpdate(for: "gemini-2.5-pro")
        XCTAssertFalse(geminiStartedConcurrently, "Second updateModel must wait for in-flight switch instead of racing concurrently")

        await service.finishUpdate(modelID: "claude-opus-4", result: .success(claudeState))
        await waitUntil { await service.hasPendingUpdate(for: "gemini-2.5-pro") }
        XCTAssertEqual(
            vm.activeModelState?.configuration.modelID,
            "gemini-2.5-pro",
            "Completion of superseded first switch must never overwrite the newer pending selection"
        )

        await service.finishUpdate(modelID: "gemini-2.5-pro", result: .success(geminiState))
        await waitUntil { await !service.hasPendingUpdate(for: "gemini-2.5-pro") && vm.modelSwitchState.inFlightCount == 0 }
        XCTAssertEqual(vm.activeModelState?.configuration.modelID, "gemini-2.5-pro")
    }

    func testS1P1_3_DeferredBotSwitchBannerSourceMountedInComposer() throws {
        let composerSource = try Self.readSource("Features/Bots/Chat/GoatBotComposerViews.swift")
        XCTAssertTrue(
            composerSource.contains("GoatBotDeferredSwitchBanner"),
            "GoatBotComposerBar must mount GoatBotDeferredSwitchBanner above the composer"
        )
        XCTAssertEqual(
            GoatBotDeferredSwitchBanner.statusText(provider: "Claude", locale: Locale(identifier: "en")),
            "Switching to Claude next turn"
        )
        XCTAssertEqual(
            GoatBotDeferredSwitchBanner.switchNowLabel(locale: Locale(identifier: "en")),
            "Switch now"
        )
        XCTAssertEqual(
            GoatBotDeferredSwitchBanner.statusText(provider: "Claude", locale: Locale(identifier: "ko")),
            "다음 턴에 Claude(으)로 전환"
        )
        XCTAssertEqual(
            GoatBotDeferredSwitchBanner.switchNowLabel(locale: Locale(identifier: "ko")),
            "지금 전환"
        )
    }

    func testS1P1_3_DeferredBotSwitchLifecycleAndSharedStopGuard() async throws {
        let models = [
            ComposerModelOption(id: "gpt-5", displayName: "GPT-5", providerLabel: "Codex", providerInstanceID: "codex"),
            ComposerModelOption(id: "claude-opus-4", displayName: "Claude Opus 4", providerLabel: "Claude", providerInstanceID: "claude"),
        ]
        let codexState = GoatBotModelState(
            providerID: "codex",
            configuration: ComposerConfiguration(modelID: "gpt-5", modelLabel: "GPT-5", providerInstanceID: "codex"),
            availableModels: models
        )
        let bot = GoatBotFullBot(
            id: "env::bot",
            name: "GOAT Bot",
            machineName: "Mac",
            machineID: "env",
            isConnected: true,
            chats: [GoatBotChat(id: "thr-1", title: "GOAT Bot")],
            isMain: true,
            modelState: codexState
        )
        let runningSnap = GoatBotChatSnapshot(
            botID: bot.id,
            chatID: "thr-1",
            rows: [],
            turnRunning: true,
            modelState: codexState,
            activeTurnProviderInstanceID: "codex"
        )
        let service = SequencedModelSwitchService(bot: bot, initialSnapshot: runningSnap)
        await service.setDelayUpdates(false)
        let vm = GoatBotFullViewModel(service: service)
        await vm.start()
        await waitUntil { vm.loadPhase == .loaded }
        XCTAssertNil(vm.deferredProviderSwitch, "Same provider while running must not show deferred switch")

        // Switch cross-provider while turn is running -> shows deferred switch banner immediately.
        let claudeConfig = ComposerConfiguration(modelID: "claude-opus-4", modelLabel: "Claude Opus 4", providerInstanceID: "claude")
        vm.updateModel(claudeConfig)
        await waitUntil { vm.modelSwitchState.inFlightCount == 0 && vm.deferredProviderSwitch != nil }
        let deferred = try XCTUnwrap(vm.deferredProviderSwitch)
        XCTAssertEqual(deferred.targetProviderLabel, "Claude")
        XCTAssertEqual(deferred.targetModelID, "claude-opus-4")

        // Switch now must work even when composer has a draft, and must share stopPending guard with stop().
        vm.composerText = "Next prompt draft"
        await vm.switchNowFromDeferredSwitch()
        await vm.switchNowFromDeferredSwitch()
        let stops = await service.stopCalls
        XCTAssertEqual(stops, 1, "Shared stopPending guard must prevent duplicate stopTurn interrupts")

        // Switching back to original running provider clears deferred switch banner.
        vm.updateModel(codexState.configuration)
        await waitUntil { vm.modelSwitchState.inFlightCount == 0 && vm.deferredProviderSwitch == nil }
        XCTAssertNil(vm.deferredProviderSwitch, "Switching back to running provider clears deferred switch")

        // Re-trigger cross-provider switch, then complete turn -> banner clears automatically.
        vm.updateModel(claudeConfig)
        await waitUntil { vm.modelSwitchState.inFlightCount == 0 && vm.deferredProviderSwitch != nil }
        XCTAssertNotNil(vm.deferredProviderSwitch)
        await service.yieldEvent(.turnRunning(false))
        await waitUntil { !vm.turnRunning && vm.deferredProviderSwitch == nil }
        XCTAssertNil(vm.deferredProviderSwitch, "Finishing the active turn clears deferred switch banner")
    }

    // MARK: - S1-P1-4: Remote Hub bot routines must not drop remoteMachine / hit secondary host

    func testS1P1_4_RemoteHubBotRoutinesFailClosedAndNeverHitSecondaryHost() async throws {
        let (client, bridge) = Self.makeClient()
        _ = try await Self.setupRemotePoolHubBot(client: client, bridge: bridge)

        let log = CapturedRPCLog()
        let emptyTasksReply = LiveGoatCoreClientProjections.encodeJSON(["scheduledTasks": []])
        bridge.rpcResponder = { method, paramsJSON in
            if ["list_scheduled_tasks", "update_scheduled_task", "run_scheduled_task", "delete_scheduled_task", "create_scheduled_task"].contains(method) {
                log.record(method: method, paramsJSON: paramsJSON)
            }
            if method == "list_scheduled_tasks" {
                return (true, emptyTasksReply, nil)
            }
            return (true, "{}", nil)
        }

        // 1. loadHome must NOT query secondary's list_scheduled_tasks; returns empty read-only routines.
        let home = try await client.goatBotLoadHome(botID: "hub-remote-1::bot-hub")
        XCTAssertTrue(home.routines.isEmpty)
        XCTAssertEqual(home.routineAccess, GoatBotRoutineAccess.readOnly)

        // 2. All 4 routine mutations must fail closed without touching secondary host.
        do {
            _ = try await client.goatBotSetRoutineEnabled(botID: "hub-remote-1::bot-hub", routineID: "rt-1", enabled: false)
            XCTFail("Expected remote Hub setRoutineEnabled to fail closed")
        } catch {}

        do {
            try await client.goatBotRunRoutineNow(botID: "hub-remote-1::bot-hub", routineID: "rt-1")
            XCTFail("Expected remote Hub runRoutineNow to fail closed")
        } catch {}

        do {
            try await client.goatBotDeleteRoutine(botID: "hub-remote-1::bot-hub", routineID: "rt-1")
            XCTFail("Expected remote Hub deleteRoutine to fail closed")
        } catch {}

        do {
            try await client.goatBotUpsertCheckIn(botID: "hub-remote-1::bot-hub", botThreadID: "thr-hub-main", timeOfDay: "08:30", weekdays: [1, 2, 3, 4, 5])
            XCTFail("Expected remote Hub upsertCheckIn to fail closed")
        } catch {}

        XCTAssertEqual(
            log.all.map(\.method),
            [],
            "Remote Hub bot routines must NEVER dispatch 1-hop scheduled task RPCs to the secondary host"
        )
    }

    // MARK: - S1-P1-5: SettingsBot*Model surfaces real host rejection errors

    func testS1P1_5_SettingsBotModelsSurfaceHostRejectionErrorsInsteadOfSwallowing() async {
        let hostReason = "Switch blocked: answer the open approval before changing models."

        // 1. SettingsBotModelsModel
        let primary = SettingsBotModelChoice(instanceID: "codex", model: "gpt-5", label: "GPT-5", providerLabel: "Codex")
        let next = SettingsBotModelChoice(instanceID: "claude", model: "claude-opus-4", label: "Claude Opus 4", providerLabel: "Claude")
        let modelsModel = SettingsBotModelsModel(
            load: {
                .init(
                    environmentID: "studio",
                    botID: "main",
                    connected: true,
                    writable: true,
                    selected: primary,
                    choices: [primary, next],
                    backupsSupported: true,
                    fallbacks: [],
                    sessionRouting: "session",
                    autoPlacement: false,
                    settingsWritable: true
                )
            },
            saveFallbacks: { _, _, _ in throw GoatCoreError.rpcFailure(message: hostReason) },
            selectModel: { _, _, _ in throw GoatCoreError.rpcFailure(message: hostReason) },
            saveRouting: { _, _ in throw GoatCoreError.rpcFailure(message: hostReason) }
        )
        await modelsModel.refresh()
        await modelsModel.select(next)
        XCTAssertEqual(modelsModel.error, hostReason, "SettingsBotModelsModel.select must surface host rejection")

        await modelsModel.setSessionRouting(false)
        XCTAssertEqual(modelsModel.error, hostReason, "SettingsBotModelsModel.setSessionRouting must surface host rejection")

        // 2. SettingsBotProfileModel
        let profile = SettingsBotProfile(
            id: "main",
            name: "GOAT Bot",
            isMain: true,
            archived: false,
            sessionThreadID: "thr-1"
        )
        let profileReason = "bot instructions must fit in 16384 UTF-8 bytes"
        let profileModel = SettingsBotProfileModel(
            load: {
                .init(
                    environmentID: "studio",
                    connected: true,
                    writable: true,
                    supportsProfileEditing: true,
                    canManage: true,
                    supportsMemoryIsolation: true,
                    supportsAvatarUpload: true,
                    supportsColor: true,
                    supportsInstructions: true,
                    supportsTools: true,
                    imageModels: ["img-1"],
                    bots: [profile]
                )
            },
            rename: { _, _, _ in throw GoatCoreError.rpcFailure(message: profileReason) },
            resetMemory: { _, _ in throw GoatCoreError.rpcFailure(message: profileReason) },
            resetSession: { _, _ in throw GoatCoreError.rpcFailure(message: profileReason) },
            saveProfile: { _, _, _ in throw GoatCoreError.rpcFailure(message: profileReason) }
        )
        await profileModel.refresh()
        await profileModel.saveName(botID: "main", name: "New Name")
        XCTAssertEqual(profileModel.error, profileReason, "SettingsBotProfileModel.saveName must surface host rejection")
        await profileModel.resetSession(botID: "main")
        XCTAssertEqual(profileModel.error, profileReason, "SettingsBotProfileModel.resetSession must surface host rejection")

        // 3. SettingsBotProactiveModel
        let proactiveReason = "Proactive briefing requires at least one enabled channel."
        let proactiveModel = SettingsBotProactiveModel(
            load: { .preview(environmentID: "studio") },
            save: { _, _ in throw GoatCoreError.rpcFailure(message: proactiveReason) },
            run: { _ in throw GoatCoreError.rpcFailure(message: proactiveReason) }
        )
        await proactiveModel.refresh()
        await proactiveModel.runNow()
        XCTAssertEqual(proactiveModel.error, proactiveReason, "SettingsBotProactiveModel.runNow must surface host rejection")

        // 4. SettingsBotHomeModel
        let homeReason = "Hub handoff blocked while runs are active."
        let homeModel = SettingsBotHomeModel(
            load: {
                .init(
                    supported: true,
                    homeID: "a",
                    targets: [
                        .init(id: "a", label: "A", connected: true, supportsHome: true, supportsBot: true, writable: true),
                        .init(id: "b", label: "B", connected: true, supportsHome: true, supportsBot: true, writable: true),
                    ],
                    resolutionKnown: true
                )
            },
            changeHome: { _ in throw GoatCoreError.rpcFailure(message: homeReason) }
        )
        await homeModel.refresh()
        await homeModel.selectHome("b")
        XCTAssertEqual(homeModel.error, homeReason, "SettingsBotHomeModel.selectHome must surface host rejection")

        // 5. SettingsBotChannelsModel.run (also verifies secret redaction!)
        let channelReason = "Channel ping rejected: invalid token."
        let channelsModel = SettingsBotChannelsModel(
            load: { .available(computer: "Studio", connections: []) },
            run: { _ in throw GoatCoreError.rpcFailure(message: channelReason) }
        )
        await channelsModel.refresh()
        let ok = await channelsModel.run(.testPing(platform: .slack, connectionID: "c1"))
        XCTAssertFalse(ok)
        XCTAssertEqual(channelsModel.actionError, channelReason, "SettingsBotChannelsModel.run must surface host rejection")

        let secretFormatted = SettingsBotErrorFormatter.message(
            GoatCoreError.rpcFailure(message: "Failed with token xoxb-1234567890-secretvalue"),
            fallback: "Fallback"
        )
        XCTAssertFalse(secretFormatted.contains("xoxb-1234567890-secretvalue"), "Host rejection errors must redact Slack tokens")
    }

    // MARK: - S2-P1-1: Bot message actions include Quote Reply, Edit, Retry, Cancel queued, Delete

    func testS2P1_1_BotMessageActionsIncludeQuoteReplyEditRetryCancelQueuedDelete() async throws {
        let source = try Self.readSource("Features/Bots/Chat/GoatBotMessageActions.swift")
        XCTAssertTrue(source.contains("quoteReply"), "GoatBotMessageActions must support Quote reply")
        XCTAssertTrue(source.contains("cancelQueued"), "GoatBotMessageActions must support Cancel queued")
        XCTAssertTrue(source.contains("case retry"), "GoatBotMessageActions must support Retry")
        XCTAssertTrue(source.contains("case edit"), "GoatBotMessageActions must support Edit")
        XCTAssertTrue(source.contains("case delete"), "GoatBotMessageActions must support Delete")

        // Resolver matrix: bot settled vs streaming
        XCTAssertEqual(
            GoatBotMessageActionsResolver.actionsForBotMessage(text: "Hello", isStreaming: false, canQuote: true),
            [.copy, .selectText, .share, .quoteReply, .report]
        )
        XCTAssertEqual(
            GoatBotMessageActionsResolver.actionsForBotMessage(text: "Hello", isStreaming: true, canQuote: true),
            [.copy, .selectText, .share]
        )

        // Resolver matrix: failed user row & queued user row
        let failedRow = GoatBotChatRow(
            id: "local-1",
            kind: .user,
            text: "Failed msg",
            createdAt: Date(),
            delivery: .failed(rejection: nil, reason: .connection)
        )
        XCTAssertEqual(
            GoatBotMessageActionsResolver.actionsForUserMessage(
                row: failedRow, canRetry: true, canEdit: true, canQuote: true, canCancelQueued: true, canDelete: true
            ),
            [.retry, .edit, .copy, .selectText, .share, .quoteReply, .delete]
        )
        let queuedRow = GoatBotChatRow(
            id: "inp-server-9",
            kind: .user,
            text: "Queued msg",
            createdAt: Date(),
            delivery: .queued
        )
        XCTAssertEqual(
            GoatBotMessageActionsResolver.actionsForUserMessage(
                row: queuedRow, canRetry: true, canEdit: true, canQuote: true, canCancelQueued: true, canDelete: true
            ),
            [.edit, .copy, .selectText, .share, .quoteReply, .cancelQueued]
        )

        // Quote formatting & idempotent merge
        let longText = String(repeating: "a", count: 450)
        let formattedLong = GoatBotMessageActionsResolver.formatQuotedReply(longText)
        XCTAssertTrue(formattedLong.hasPrefix("> "))
        XCTAssertTrue(formattedLong.contains("…\n\n"))
        let merged = GoatBotMessageActionsResolver.mergeQuotedReplyIntoDraft(existingDraft: "My reply", messageText: "Line 1\nLine 2")
        XCTAssertEqual(merged, "> Line 1\n> Line 2\n\nMy reply")
        XCTAssertEqual(
            GoatBotMessageActionsResolver.mergeQuotedReplyIntoDraft(existingDraft: merged, messageText: "Line 1\nLine 2"),
            merged
        )

        // ViewModel quoteReply + cancelQueued + editMessageAction on server-queued row + error propagation
        let bot = GoatBotFullBot(
            id: "env::bot", name: "GOAT Bot", machineName: "Mac", machineID: "env",
            isConnected: true, chats: [GoatBotChat(id: "thr-1", title: "GOAT Bot")], isMain: true
        )
        let snap = GoatBotChatSnapshot(botID: bot.id, chatID: "thr-1", rows: [queuedRow])
        let service = SequencedModelSwitchService(bot: bot, initialSnapshot: snap)
        let vm = GoatBotFullViewModel(service: service)
        await vm.start()
        await waitUntil { vm.loadPhase == .loaded }

        let focusBefore = vm.composerFocusRequestRevision
        vm.quoteReply(text: "Bot answer")
        XCTAssertEqual(vm.composerText, "> Bot answer\n\n")
        XCTAssertGreaterThan(vm.composerFocusRequestRevision, focusBefore)

        // Server cancel_queued failure must propagate to banner and keep row visible
        await service.setCancelQueuedError(GoatCoreError.rpcFailure(message: "Queue revision mismatch"))
        await vm.cancelQueued(rowID: "inp-server-9")
        XCTAssertEqual(vm.banner, "Queue revision mismatch")
        XCTAssertTrue(vm.rows.contains(where: { $0.id == "inp-server-9" }))

        // Clear quote draft so editMessageAction can proceed without triggering the unsent-draft guard.
        vm.composerText = ""
        // Editing loads the text into the composer. The message stays in the queue, with its files, until Send (Build 26 D2-NEW-01).
        await service.setCancelQueuedError(nil)
        await vm.editMessageAction(rowID: "inp-server-9")
        let cancels = await service.cancelQueuedCalls
        XCTAssertEqual(cancels, ["inp-server-9"])
        XCTAssertEqual(vm.composerText, "Queued msg")
        XCTAssertTrue(vm.rows.contains(where: { $0.id == "inp-server-9" }))

        // Live RPC cancel_queued includes machine for remote Pool Hub bot
        let (client, bridge) = Self.makeClient()
        _ = try await Self.setupRemotePoolHubBot(client: client, bridge: bridge)
        let log = CapturedRPCLog()
        bridge.rpcResponder = { method, paramsJSON in
            log.record(method: method, paramsJSON: paramsJSON)
            return (true, "{}", nil)
        }
        try await client.goatBotCancelQueued(botID: "hub-remote-1::bot-hub", chatID: "thr-hub-main", inputID: "inp-77")
        let cancelCall = try XCTUnwrap(log.all.last)
        XCTAssertEqual(cancelCall.method, "cancel_queued")
        let cancelParams = LiveGoatCoreClientProjections.parseJSONObject(cancelCall.paramsJSON)
        XCTAssertEqual(cancelParams?["inputId"] as? String, "inp-77")
        XCTAssertEqual((cancelParams?["machine"] as? [String: Any])?["nodeId"] as? String, "hub-remote-1")
    }

    // MARK: - S2-P1-5: Bot Chat Find wires onReveal

    func testS2P1_5_BotChatFindWiresOnRevealScrollHandler() throws {
        let source = try Self.readSource("Features/Bots/Chat/GoatBotChatView.swift")
        XCTAssertTrue(
            source.contains("onReveal:"),
            "GoatBotChatView ConversationFindBarView must wire onReveal: to scroll to matched rows"
        )
        let rows = [
            GoatBotChatRow(id: "row-1", kind: .user, text: "alpha", createdAt: Date()),
            GoatBotChatRow(id: "row-2", kind: .bot, text: "beta", createdAt: Date()),
        ]
        XCTAssertEqual(GoatBotFindRevealCoordinator.resolveRowID(requestedID: "row-2", rows: rows), "row-2")
        XCTAssertNil(GoatBotFindRevealCoordinator.resolveRowID(requestedID: "missing", rows: rows))
        XCTAssertNil(GoatBotFindRevealCoordinator.resolveRowID(requestedID: "   ", rows: rows))
    }

    // MARK: - S2-P1-10: Bot Chat Stop button Dark Mode contrast

    func testS2P1_10_BotChatStopButtonDoesNotUseLowContrastWhiteOnDanger() throws {
        let source = try Self.readSource("Features/Bots/Chat/GoatBotComposerViews.swift")
        XCTAssertFalse(
            source.contains("foregroundStyle(GoatHexColor(hex: 0xFFFFFF).color)\n                    .frame(width: 34, height: 34)\n                    .background(palette.danger.color"),
            "Stop button must not paint #FFFFFF on palette.danger (#FF7B86 = 2.49:1 in Dark Mode)"
        )
        XCTAssertTrue(
            source.contains("ComposerCapsuleStyle.resolved(for: palette)"),
            "Stop button must derive its colors from ComposerCapsuleStyle"
        )
        for preset in GoatThemePaletteID.allCases {
            for isDark in [false, true] {
                let palette = GoatThemePaletteBridge.palette(for: preset, isDark: isDark)
                let style = ComposerCapsuleStyle.resolved(for: palette)
                let contrast = style.stopForeground.contrastRatio(against: style.stopBackground)
                XCTAssertGreaterThanOrEqual(
                    contrast,
                    4.5,
                    "Stop button contrast on \(preset.rawValue) dark=\(isDark) must be >= 4.5:1 (was \(contrast))"
                )
                let pendingContrast = style.stopForeground.contrastRatio(against: style.stopPendingBackground)
                XCTAssertGreaterThanOrEqual(
                    pendingContrast,
                    4.5,
                    "Stop button pending contrast on \(preset.rawValue) dark=\(isDark) must be >= 4.5:1 (was \(pendingContrast))"
                )
            }
        }
        XCTAssertTrue(
            source.contains("OpaqueComposerActionButtonStyle()"),
            "Stop button must use OpaqueComposerActionButtonStyle so disabled stopPending keeps WCAG contrast"
        )
    }

    // MARK: - C-Gate R1 Regression Coverage (P1-1..P1-6, P2-1..P2-4) + Live QA Seq 920 Table Preview

    func testCGateR1_P1_1_And_P1_2_DistinctSameFamilyInstancesDeferredSwitchAndExternalSnapshotRollback() async throws {
        let models = [
            ComposerModelOption(id: "gpt-5", displayName: "GPT-5 Work", providerLabel: "Codex", providerInstanceID: "codex-work"),
            ComposerModelOption(id: "gpt-5", displayName: "GPT-5 Personal", providerLabel: "Codex", providerInstanceID: "codex-personal"),
            ComposerModelOption(id: "claude-opus-4", displayName: "Claude Opus 4", providerLabel: "Claude", providerInstanceID: "claude"),
        ]
        let workState = GoatBotModelState(
            providerID: "codex",
            configuration: ComposerConfiguration(modelID: "gpt-5", modelLabel: "GPT-5 Work", providerInstanceID: "codex-work"),
            availableModels: models
        )
        let personalConfig = ComposerConfiguration(modelID: "gpt-5", modelLabel: "GPT-5 Personal", providerInstanceID: "codex-personal")
        let claudeState = GoatBotModelState(
            providerID: "claude",
            configuration: ComposerConfiguration(modelID: "claude-opus-4", modelLabel: "Claude Opus 4", providerInstanceID: "claude"),
            availableModels: models
        )
        let bot = GoatBotFullBot(
            id: "env::bot", name: "GOAT Bot", machineName: "Mac", machineID: "env",
            isConnected: true, chats: [GoatBotChat(id: "thr-1", title: "GOAT Bot")], isMain: true, modelState: workState
        )
        let runningSnap = GoatBotChatSnapshot(
            botID: bot.id, chatID: "thr-1", rows: [], turnRunning: true,
            modelState: workState, activeTurnProviderInstanceID: "codex-work"
        )
        let service = SequencedModelSwitchService(bot: bot, initialSnapshot: runningSnap)
        await service.setDelayUpdates(false)
        let vm = GoatBotFullViewModel(service: service)
        await vm.start()
        await waitUntil { vm.loadPhase == .loaded }

        // P1-1: switching codex-work -> codex-personal while running MUST show deferred switch banner
        // AND must not snap back to codex-work on a stale snapshot carrying the same slug.
        vm.updateModel(personalConfig)
        await waitUntil { vm.modelSwitchState.inFlightCount == 0 && vm.deferredProviderSwitch != nil }
        let deferred = try XCTUnwrap(vm.deferredProviderSwitch)
        XCTAssertEqual(deferred.targetProviderID, "codex-personal")
        XCTAssertEqual(deferred.targetProviderLabel, "codex-personal")
        await service.yieldEvent(.snapshot(runningSnap))
        await waitUntil(maxYields: 30) { false }
        XCTAssertEqual(vm.activeModelState?.configuration.providerInstanceID, "codex-personal")

        // P1-2: external snapshot changes active model to Claude; subsequent failing updateModel (incl. CancellationError)
        // must roll back to Claude (currentState), NOT stale earlier codex-personal.
        await service.yieldEvent(.turnRunning(false))
        await waitUntil { !vm.turnRunning }
        vm.modelSwitchState.lastCommittedAt = nil
        await service.yieldEvent(.snapshot(GoatBotChatSnapshot(botID: bot.id, chatID: "thr-1", rows: [], modelState: claudeState)))
        await waitUntil { vm.activeModelState?.configuration.modelID == "claude-opus-4" }

        await service.setDelayUpdates(true)
        vm.updateModel(workState.configuration)
        await waitUntil { await service.hasPendingUpdate(for: "gpt-5") }
        await service.finishUpdate(modelID: "gpt-5", result: .failure(CancellationError()))
        await waitUntil { vm.modelSwitchState.inFlightCount == 0 }
        XCTAssertEqual(
            vm.activeModelState?.configuration.modelID,
            "claude-opus-4",
            "Non-chat-switch CancellationError must roll back to currentState (claude-opus-4), not stick on optimistic gpt-5 or stale codex-personal"
        )
        XCTAssertNil(vm.banner, "CancellationError rollback must not pop an error banner")
    }

    func testCGateR1_P1_3_And_P2_4_PageWrappedLinesAndSecondaryTabCardReconciliation() async throws {
        let (client, bridge) = Self.makeClient()
        let sock = try await Self.setupRemotePoolHubBot(client: client, bridge: bridge)

        // P1-3: page-wrapped `read_page` response (`{"page":{"lines":[...]}}`) yields activeTurnProviderInstanceID.
        let wrappedPageJSON = LiveGoatCoreClientProjections.encodeJSON([
            "page": [
                "lines": [
                    ["type": "thread.created", "engine": ["providerInstanceId": "codex", "modelSelection": ["instanceId": "codex", "model": "gpt-5"]]],
                    ["type": "run.started", "runId": "run-42", "inputIds": []],
                ],
            ],
        ])
        bridge.rpcResponder = { method, _ in
            if method == "read_page" { return (true, wrappedPageJSON, nil) }
            return (true, "{}", nil)
        }
        let snap = try await client.goatBotLoadChat(botID: "hub-remote-1::bot-hub", chatID: "thr-hub-main")
        XCTAssertEqual(snap.activeTurnProviderInstanceID, "codex")

        // P2-4: secondary tab cache clears once card_changed advances past baseline.
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        _ = try await client.goatBotUpdateModel(
            botID: "hub-remote-1::bot-hub",
            chatID: "thr-hub-tab-2",
            configuration: ComposerConfiguration(modelID: "claude-opus-4", modelLabel: "Claude Opus 4", providerInstanceID: "claude")
        )
        let cardFrame: [String: Any] = [
            "type": "card_changed",
            "card": [
                "id": "thr-hub-tab-2",
                "title": "Side Tab",
                "machine": ["nodeId": "hub-remote-1", "name": "Mac Studio Hub"],
                "engine": [
                    "providerInstanceId": "codex",
                    "modelSelection": ["instanceId": "codex", "model": "gpt-5"],
                    "runtimeMode": "full-access",
                ],
            ],
        ]
        bridge.emitInboundFrame(
            environmentID: "env-sec",
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(cardFrame)
        )
        await client.waitForDrainIdle()
        bridge.rpcResponder = { method, _ in
            if method == "read_page" { return (true, #"{"lines":[]}"#, nil) }
            return (true, "{}", nil)
        }
        let reloadedTab = try await client.goatBotLoadChat(botID: "hub-remote-1::bot-hub", chatID: "thr-hub-tab-2")
        XCTAssertEqual(reloadedTab.modelState?.configuration.modelID, "gpt-5")
        XCTAssertEqual(reloadedTab.modelState?.configuration.providerInstanceID, "codex")
    }

    func testCGateR1_P1_4_PageProjectionProjectsLiveQueuedEditedAndCheckpointQueuedInputs() {
        let pageJSON = LiveGoatCoreClientProjections.encodeJSON([
            "lines": [
                [
                    "type": "checkpoint",
                    "at": "2026-12-22T05:00:00Z",
                    "fold": [
                        "activeRunId": "run-1",
                        "queuedInputs": [
                            [
                                "inputId": "inp-checkpoint",
                                "text": "From checkpoint",
                                "source": ["kind": "user"],
                                "at": "2026-12-22T05:00:01Z",
                            ],
                        ],
                    ],
                ],
                [
                    "type": "input.accepted",
                    "inputId": "inp-live",
                    "text": "Original queued text",
                    "source": ["kind": "user"],
                    "at": "2026-12-22T05:00:02Z",
                ],
                [
                    "type": "input.changed",
                    "inputId": "inp-live",
                    "text": "Edited queued text",
                    "at": "2026-12-22T05:00:03Z",
                ],
                [
                    "type": "input.accepted",
                    "inputId": "inp-cancelled",
                    "text": "Should disappear",
                    "source": ["kind": "user"],
                    "at": "2026-12-22T05:00:04Z",
                ],
                [
                    "type": "input.changed",
                    "inputId": "inp-cancelled",
                    "cancelled": true,
                    "at": "2026-12-22T05:00:05Z",
                ],
            ],
        ])
        let snap = GoatBotPageProjection.project(
            pageJSON: pageJSON,
            activeMarkdownOverride: nil,
            botID: "env::bot",
            chatID: "thr-1",
            canOperate: true
        )
        let liveRow = snap.rows.first(where: { $0.id == "inp-live" })
        XCTAssertEqual(liveRow?.delivery, .queued, "Live input.accepted without startsRun:true must project as .queued")
        XCTAssertEqual(liveRow?.text, "Edited queued text", "input.changed {text} must update queued row text")
        XCTAssertNil(snap.rows.first(where: { $0.id == "inp-cancelled" }), "Cancelled input must not project")
        let cpRow = snap.rows.first(where: { $0.id == "inp-checkpoint" })
        XCTAssertEqual(cpRow?.delivery, .queued, "Checkpoint fold.queuedInputs entry predating page must synthesize as .queued")
        XCTAssertEqual(cpRow?.text, "From checkpoint")
    }

    func testCGateR1_P1_5_And_P1_6_And_P2_1_DraftGuardDoubleTapConnectorRedactionAndNoAnyView() async throws {
        // P1-5: editMessageAction must NOT clobber unsent draft or cancel server queued input when hasDraft == true.
        let queuedRow = GoatBotChatRow(id: "inp-q1", kind: .user, text: "Queued message", createdAt: Date(), delivery: .queued)
        let bot = GoatBotFullBot(
            id: "env::bot", name: "GOAT Bot", machineName: "Mac", machineID: "env",
            isConnected: true, chats: [GoatBotChat(id: "thr-1", title: "GOAT Bot")], isMain: true
        )
        let service = SequencedModelSwitchService(bot: bot, initialSnapshot: GoatBotChatSnapshot(botID: bot.id, chatID: "thr-1", rows: [queuedRow]))
        let vm = GoatBotFullViewModel(service: service)
        await vm.start()
        await waitUntil { vm.loadPhase == .loaded }

        vm.composerText = "Important unsent draft"
        await vm.editMessageAction(rowID: "inp-q1")
        let cancels = await service.cancelQueuedCalls
        XCTAssertTrue(cancels.isEmpty, "editMessageAction with unsent draft must NOT cancel server queued input")
        XCTAssertEqual(vm.composerText, "Important unsent draft", "Unsent draft must be preserved")
        XCTAssertNotNil(vm.alert, "Unsent draft guard must surface an alert")

        // P1-6: SettingsBotConnectorsModel.hostRefusal redacts secrets.
        let connectorErr = SettingsBotConnectorsModel.hostRefusal(
            GoatCoreError.rpcFailure(message: "Failed with bearer xoxb-9999999-secret")
        )
        XCTAssertFalse(connectorErr.contains("xoxb-9999999-secret"))

        // P2-1: No nested AnyView wrapping in GoatBotMessageActions.swift.
        let actionsSource = try Self.readSource("Features/Bots/Chat/GoatBotMessageActions.swift")
        XCTAssertFalse(actionsSource.contains("AnyView("), "Message actions must use native .accessibilityActions without AnyView")
    }

    func testLiveQASeq920_BotListPreviewStripsMarkdownTableSeparatorsENAndKO() {
        BotStatusLinePlainLineCache.clear()
        // Korean table observed on bot "아이린"
        let koTable = """
        | 항목 | 상태 |
        | --- | --- |
        | 빌드 19 | 완료 |
        """
        let koPreview = BotStatusLine.sanitizedRosterExcerpt(koTable)
        XCTAssertEqual(koPreview, "항목 상태 빌드 19 완료")
        XCTAssertFalse(koPreview?.contains("---") == true)

        // Pre-flattened wire excerpt with "--- ---" and alignment colons
        let flattened = "상태 요약 | --- | --- | :----: | ---: | 정상 동작 중"
        let flatPreview = BotStatusLine.sanitizedRosterExcerpt(flattened)
        XCTAssertEqual(flatPreview, "상태 요약 정상 동작 중")

        // English table with alignment markers
        let enTable = "| Service | Result |\n| :--- | ---: |\n| Build | Passing |"
        let enPreview = BotStatusLine.sanitizedRosterExcerpt(enTable)
        XCTAssertEqual(enPreview, "Service Result Build Passing")

        // Separator-only excerpt must return nil so row falls back cleanly instead of rendering "--- ---"
        XCTAssertNil(BotStatusLine.sanitizedRosterExcerpt("| --- | --- |"))
        XCTAssertNil(BotStatusLine.sanitizedRosterExcerpt("--- --- ---"))
    }
}
