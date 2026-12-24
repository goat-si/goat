import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Regression tests covering C4 review findings (#1-#5) and rn-golden device defects (#1-#3)
/// for `#6758` live BotSettings.
final class M3IntiOSBotSettingsDeviceFixesTests: XCTestCase {

    private func encode(_ obj: [String: Any]) -> String {
        let data = (try? JSONSerialization.data(withJSONObject: obj, options: [])) ?? Data()
        return String(decoding: data, as: UTF8.self)
    }

    private func makeRecord(envID: String, label: String) -> PersistedPairedMachineRecord {
        PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: envID,
            displayName: label,
            remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
            relays: ["wss://158-180-76-7.sslip.io"],
            direct: ["100.64.0.2:47021"],
            hostAddress: "100.64.0.2:47021",
            routeKindRaw: "tailscale_direct"
        )
    }

    private func emitHello(
        bridge: FakeNativeClientBridge,
        envID: String,
        socketID: String,
        label: String,
        scopes: [String] = ["settings:write", "orchestration:operate"]
    ) {
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: socketID,
            rawJSON: encode([
                "type": "phone_hello",
                "environmentId": envID,
                "label": label,
                "phoneId": "phone-1",
                "scopes": scopes,
                "hello": ["capabilities": ["host_memory", "bot_model_policy/1"]],
            ])
        )
    }

    // MARK: - Device Defect #1: Real subscribe_cards `bot_changed` + `cards_caught_up` populates Profile & Models without `list_bots`

    func testDeviceDefect1RealHostBotChangedStreamPopulatesProfileAndModelsWithoutSendingListBots() async throws {
        let bridge = FakeNativeClientBridge()
        // Simulate a real live host where `ClientFrame::ListBots` without `machine` is PhoneFramePolicy::LocalUiOnly!
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" {
                return (false, nil, "PhoneFramePolicy::LocalUiOnly")
            }
            return (true, "{}", nil)
        }
        bridge.penHttpRequestHandler = { _ in
            PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"models":[]}"#)
        }
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([makeRecord(envID: "029133dd-6064-4900-9ec2-004328548c01", label: "Demo Mac")])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        client.drainQueue.sync {}
        let envID = "029133dd-6064-4900-9ec2-004328548c01"
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        emitHello(bridge: bridge, envID: envID, socketID: sock, label: "Demo Mac")

        // Real host at goat2 d5287d171323+ streams BotProfile via `subscribe_cards` (`bot_changed` + `cards_caught_up`).
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: sock,
            rawJSON: #"{"type":"cards_reset","subId":"cards-1","seq":0}"#
        )
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: sock,
            rawJSON: #"{"type":"bot_changed","subId":"cards-1","bot":{"botId":"goat","name":"GOAT Bot","purpose":"Coordinates work on this Mac","face":{"shape":"classic","color":"slate","goat":true},"role":"main","sessionThreadId":"channel-bot:goat","defaultModelSelection":{"instanceId":"codex","model":"gpt-5.4","options":[{"id":"reasoningEffort","value":"high"}]},"excludeSharedMemory":false,"finalConfirm":false,"runtimeMode":"full-access","approvedFallbacks":[{"selection":{"instanceId":"claude","model":"claude-sonnet-4-6"}}],"tools":{"mcpServers":"all","skills":"all"}}}"#
        )
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: sock,
            rawJSON: #"{"type":"cards_caught_up","subId":"cards-1"}"#
        )
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: sock,
            rawJSON: #"{"type":"providers","subId":"p-1","providers":[{"instanceId":"codex","driver":"codex","displayName":"Codex","enabled":true,"probe":{"models":[{"slug":"gpt-5.4","label":"GPT-5.4"}]}},{"instanceId":"claude","driver":"claude","displayName":"Claude","enabled":true,"probe":{"models":[{"slug":"claude-sonnet-4-6","label":"Claude Sonnet 4.6"}]}}]}"#
        )
        let rpcsBefore = bridge.recordedRPCs.filter { $0.method == "list_bots" }.count

        let profileSnap = try await client.loadBotProfileSettings(environmentID: envID)
        XCTAssertTrue(profileSnap.connected)
        XCTAssertTrue(profileSnap.writable)
        XCTAssertEqual(profileSnap.bots.count, 1)
        XCTAssertEqual(profileSnap.bots.first?.id, "goat")
        XCTAssertEqual(profileSnap.bots.first?.isMain, true)
        XCTAssertEqual(profileSnap.bots.first?.runtimeMode, "full-access")

        let modelsSnap = try await client.loadSettingsBotModels(environmentID: envID)
        XCTAssertTrue(modelsSnap.connected)
        XCTAssertTrue(modelsSnap.writable)
        XCTAssertEqual(modelsSnap.botID, "goat")
        XCTAssertEqual(modelsSnap.selected.instanceID, "codex")
        XCTAssertEqual(modelsSnap.selected.model, "gpt-5.4")
        XCTAssertEqual(modelsSnap.fallbacks.count, 1)
        XCTAssertEqual(modelsSnap.fallbacks.first?.selection.model, "claude-sonnet-4-6")

        let rpcsAfter = bridge.recordedRPCs.filter { $0.method == "list_bots" }.count
        XCTAssertEqual(rpcsAfter, rpcsBefore, "Must serve local bots from subscribe_cards bot_changed without sending PhoneFramePolicy::LocalUiOnly list_bots")
    }

    // MARK: - Device Defect #2: Offline error names machine display label instead of raw UUID

    func testDeviceDefect2OfflineBotSettingsErrorNamesMachineLabelNotUUID() async throws {
        let bridge = FakeNativeClientBridge()
        let envUUID = "029133dd-6064-4900-9ec2-004328548c01"
        bridge.failingConnectEnvironments.insert(envUUID)
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([makeRecord(envID: envUUID, label: "Demo Mac")])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()

        do {
            try await client.setBotAlertSettings(environmentID: envUUID, choice: .off)
            XCTFail("Expected offline error")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Demo Mac"), "Expected machine label in error, got: \(error.localizedDescription)")
            XCTAssertFalse(error.localizedDescription.contains(envUUID), "Offline error must not leak raw UUID: \(error.localizedDescription)")
        }
    }

    // MARK: - Device Defect #3: Host refusal message preserved instead of 'RPC error -32001'

    func testDeviceDefect3UniFFIBridgePreservesHostRpcRefusalMessageInsteadOfNumericCode() {
        let raw = #"{"type":"command_result","reqId":"req-42","ok":false,"error":{"code":"permission_denied","reason":"account_required","message":"Sign in to your GOAT account for 1-Click channel onboarding, or use BYOB mode.","retryable":false}}"#
        let extracted = UniFFINativeClientBridge.extractRpcErrorMessage(from: raw)
        XCTAssertEqual(extracted?.requestID, "req-42")
        XCTAssertEqual(
            extracted?.message,
            "Sign in to your GOAT account for 1-Click channel onboarding, or use BYOB mode."
        )
        let resolved = UniFFINativeClientBridge.resolveRpcErrorMessage(
            ok: false,
            resultJSON: nil,
            cachedMessage: extracted?.message,
            errorCode: "-32001"
        )
        XCTAssertEqual(
            resolved,
            "Sign in to your GOAT account for 1-Click channel onboarding, or use BYOB mode."
        )
    }

    // MARK: - C4 Finding #1: Connectors fails closed when loaded machine disconnects (never routes secrets to another online machine)

    func testC4Finding1ConnectorsMutationsFailClosedWhenLoadedMachineGoesOffline() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.failingConnectEnvironments.insert("env-1")
        bridge.rpcResponder = { _, _ in (true, #"{"bots":[]}"#, nil) }
        bridge.penHttpRequestHandler = { req in
            if req.path == "/api/connectors/snapshot" {
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"connectors":[{"id":"gmail","displayName":"Gmail","enabled":true,"onboardingState":"ready","health":"healthy"}],"channels":[],"standingGrants":[],"pendingApprovals":[]}"#)
            }
            return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"ok":true}"#)
        }
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            makeRecord(envID: "env-1", label: "Mac One"),
            makeRecord(envID: "env-2", label: "Mac Two"),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        // Only the home machine dials on load (two-socket governor); connecting another one is an explicit user action.
        _ = try await client.reconnectMachine(id: "env-2")
        client.drainQueue.sync {}
        let sock2 = try XCTUnwrap(bridge.openedSockets.first(where: { $0.nodeID == "env-2" })?.socketID)

        _ = try await client.loadBotSettingsConnectors()
        XCTAssertTrue(bridge.recordedPenHttpRequests.allSatisfy { $0.nodeID == "env-2" })

        // Now env-1 comes online while env-2 goes offline.
        bridge.failingConnectEnvironments.remove("env-1")
        _ = try await client.loadWorkspaceSnapshot()
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-2", socketID: sock2, state: "closed", detail: nil)],
            hasMore: false
        ))
        client.drainQueue.sync {}

        let countBefore = bridge.recordedPenHttpRequests.count
        do {
            _ = try await client.performSettingsConnectorAction(.saveSecret(connectorID: "gmail", slotName: "api_key", value: "secret"))
            XCTFail("Vault secret save must fail closed when loaded Connectors machine goes offline")
        } catch {}
        XCTAssertEqual(bridge.recordedPenHttpRequests.count, countBefore, "Must NEVER route vault secret to env-1 when env-2 went offline")
    }

    // MARK: - C4 Finding #3: Channels re-resolves GOAT Bot home after waitForHostStatus reveals poolBrain primary

    func testC4Finding3ChannelsReResolvesHomeAfterHostStatusRevealsPoolPrimary() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { method, _ in
            if method == "bot_channel" {
                return (true, #"{"botChannel":{"kind":"connections","connections":[]}}"#, nil)
            }
            return (true, #"{"bots":[]}"#, nil)
        }
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            makeRecord(envID: "env-a", label: "Alpha Mac"),
            makeRecord(envID: "env-z", label: "Zeta Home"),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 500_000_000,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        // Only the home machine dials on load (two-socket governor); connecting another one is an explicit user action.
        _ = try await client.reconnectMachine(id: "env-z")
        client.drainQueue.sync {}
        let sockA = try XCTUnwrap(bridge.openedSockets.first(where: { $0.nodeID == "env-a" })?.socketID)
        let sockZ = try XCTUnwrap(bridge.openedSockets.first(where: { $0.nodeID == "env-z" })?.socketID)
        emitHello(bridge: bridge, envID: "env-a", socketID: sockA, label: "Alpha Mac")
        emitHello(bridge: bridge, envID: "env-z", socketID: sockZ, label: "Zeta Home")
        // host_status has NOT arrived on env-a yet; alphabetically env-a comes before env-z.
        bridge.emitInboundFrame(
            environmentID: "env-z",
            socketID: sockZ,
            rawJSON: encode(["type": "host_status", "subId": "hs-z", "botChannels": true])
        )

        let loadTask = Task { try await client.loadBotSettingsChannels() }
        await Task.yield()
        await Task.yield()
        // host_status arrives on env-a revealing that Zeta Home (`env-z`) is the Pool primary!
        bridge.emitInboundFrame(
            environmentID: "env-a",
            socketID: sockA,
            rawJSON: encode([
                "type": "host_status",
                "subId": "hs-a",
                "botChannels": true,
                "poolBrain": ["machine": "env-a", "primarySet": "env-z", "primary": "env-z"],
            ])
        )

        let snap = try await loadTask.value
        guard case let .available(computer, _) = snap else {
            return XCTFail("Expected .available on Zeta Home, got \(snap)")
        }
        XCTAssertEqual(computer, "Zeta Home")
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "bot_channel" }.map(\.environmentID), ["env-z"])
    }

    // MARK: - C4 Finding #4: Unpaired Pool/Fleet home fails closed (never redirects to another paired machine)

    func testC4Finding4UnpairedPoolAndFleetHomeFailsClosedInsteadOfRedirecting() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _, _ in (true, #"{"bots":[]}"#, nil) }
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([makeRecord(envID: "env-local", label: "Local Mac")])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        client.drainQueue.sync {}
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        emitHello(bridge: bridge, envID: "env-local", socketID: sock, label: "Local Mac")
        bridge.emitInboundFrame(
            environmentID: "env-local",
            socketID: sock,
            rawJSON: encode([
                "type": "host_status",
                "subId": "hs",
                "botChannels": true,
                "poolBrain": ["machine": "env-local", "primarySet": "unpaired-hub", "primary": "unpaired-hub", "answering": "env-local"],
            ])
        )

        let home = try await client.loadBotSettingsHome()
        XCTAssertEqual(home.homeID, "unpaired-hub")
        XCTAssertNil(home.resolvedProactiveTargetID)
        let channels = try await client.loadBotSettingsChannels()
        XCTAssertEqual(channels, .offline(computer: "unpaired-hub"))
        do {
            _ = try await client.performBotChannelOperation(.testPing(platform: .slack, connectionID: "c1"))
            XCTFail("Channel operation must fail closed when Pool home is unpaired")
        } catch {}
        XCTAssertTrue(bridge.recordedRPCs.filter { $0.method == "bot_channel" }.isEmpty)
    }

    // MARK: - C4 Finding #5: Client-side scope checks block writes/secrets when required scope is absent

    func testC4Finding5MissingScopesBlockMutatingAndSecretCarryingBotSettingsRPCs() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([makeRecord(envID: "env-ro", label: "ReadOnly Mac")])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        client.drainQueue.sync {}
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        emitHello(bridge: bridge, envID: "env-ro", socketID: sock, label: "ReadOnly Mac", scopes: ["orchestration:read"])
        bridge.emitInboundFrame(
            environmentID: "env-ro",
            socketID: sock,
            rawJSON: encode(["type": "host_status", "subId": "hs", "botChannels": true])
        )
        let rpcsBefore = bridge.recordedRPCs.count

        do {
            _ = try await client.performBotChannelOperation(.configureByob(platform: .slack, connectionID: nil, botToken: "xoxb-secret", appToken: nil, signingSecret: nil))
            XCTFail("configureByob must fail closed without settings:write")
        } catch {}
        do {
            try await client.setSettingsBotProactiveDiscordToken(environmentID: "env-ro", token: "disc-secret")
            XCTFail("setSettingsBotProactiveDiscordToken must fail closed without settings:write")
        } catch {}
        do {
            try await client.renameBotProfile(environmentID: "env-ro", botID: "goat", name: "Renamed")
            XCTFail("renameBotProfile must fail closed without orchestration:operate")
        } catch {}
        do {
            try await client.setSettingsBotModel(environmentID: "env-ro", botID: "goat", selection: .init(instanceID: "codex", model: "gpt-5.4", label: "GPT-5.4", providerLabel: "Codex"))
            XCTFail("setSettingsBotModel must fail closed without orchestration:operate")
        } catch {}
        do {
            _ = try await client.runSettingsBotProactive(environmentID: "env-ro")
            XCTFail("runSettingsBotProactive must fail closed without orchestration:operate")
        } catch {}

        XCTAssertEqual(bridge.recordedRPCs.count, rpcsBefore, "No mutating or secret-carrying RPC may leave the device without required scopes")
    }
}
