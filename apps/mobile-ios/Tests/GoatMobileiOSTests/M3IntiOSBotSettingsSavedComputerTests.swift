import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// P19K-02 (P1): on hosts without Home claims, the GOAT Bot computer this device saved (goatBotRef) or picked
/// (goatBotEnvironmentId) owns Channels even while it is offline or is not the first connected computer by label,
/// as RN pickMobileGoatBotEnvironment (goatBotHomeMode.ts:117-137) and useMobileGoatBotHomeSettings.ts:81-101.
final class M3IntiOSBotSettingsSavedComputerTests: XCTestCase {

    private func record(_ envID: String, _ label: String) -> PersistedPairedMachineRecord {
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

    private func encode(_ obj: [String: Any]) -> String {
        String(decoding: (try? JSONSerialization.data(withJSONObject: obj)) ?? Data(), as: UTF8.self)
    }

    /// Alpha Mac sorts first by label; Zeta Mac is the device's saved or picked bot computer.
    private func makeClient(
        selection: GoatBotDeviceSelection,
        connectZeta: Bool,
        poolBrain: [String: Any]? = nil
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, [String: String]) {
        try await makeClient(selectionProvider: { selection }, connectZeta: connectZeta, poolBrain: poolBrain)
    }

    private func makeClient(
        selectionProvider: @escaping @Sendable () -> GoatBotDeviceSelection,
        connectZeta: Bool,
        poolBrain: [String: Any]? = nil
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, [String: String]) {
        let bridge = FakeNativeClientBridge()
        if !connectZeta { bridge.failingConnectEnvironments.insert("env-zeta") }
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([record("env-alpha", "Alpha Mac"), record("env-zeta", "Zeta Mac")])
        store.saveActiveMachineID("env-alpha")
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" { return (true, #"{"bots":[]}"#, nil) }
            return (true, #"{"botChannel":{"kind":"connections","connections":[]}}"#, nil)
        }
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 50_000_000,
            enableNetworkMonitor: false,
            goatBotSelection: selectionProvider
        )
        _ = try await client.loadWorkspaceSnapshot()
        // Only the home machine dials on load (two-socket governor); connecting another one is an explicit user action.
        if connectZeta { _ = try await client.reconnectMachine(id: "env-zeta") }
        var sockets: [String: String] = [:]
        for opened in bridge.openedSockets { sockets[opened.nodeID] = opened.socketID }
        client.drainQueue.sync {}
        for (envID, label) in [("env-alpha", "Alpha Mac"), ("env-zeta", "Zeta Mac")] {
            guard let socketID = sockets[envID], connectZeta || envID != "env-zeta" else { continue }
            bridge.emitInboundFrame(environmentID: envID, socketID: socketID, rawJSON: encode([
                "type": "phone_hello", "environmentId": envID, "label": label, "phoneId": "phone-1",
                "scopes": ["settings:write", "orchestration:operate"], "hello": ["capabilities": ["host_memory"]],
            ]))
            var status: [String: Any] = [
                "type": "host_status", "subId": "sub-hs", "botChannels": true, "slackChannel": false, "botModelPolicy": true,
            ]
            if let poolBrain { status["poolBrain"] = poolBrain }
            bridge.emitInboundFrame(environmentID: envID, socketID: socketID, rawJSON: encode(status))
        }
        client.drainQueue.sync {}
        return (client, bridge, sockets)
    }

    func testAnUnpairedChoiceShowsNoComputerAndNeverFallsOver() async throws {
        let (client, bridge, _) = try await makeClient(
            selection: GoatBotDeviceSelection(botEnvironmentID: "env-gone", pickedEnvironmentID: nil),
            connectZeta: true
        )
        let snap = try await client.loadBotSettingsChannels()
        XCTAssertEqual(snap, .noComputer, "RN pickMobileGoatBotEnvironment returns null for an unknown computer")
        XCTAssertTrue(bridge.recordedRPCs.filter { $0.method == "bot_channel" }.isEmpty)
    }

    func testAChoiceSavedThroughPreferencesSurvivesARestartAndKeepsTheOfflineComputer() async throws {
        let saved: Data? = await MainActor.run {
            let storage = MemoryPreferenceStorage()
            SettingsPreferences(storage: storage).update { $0.goatBotEnvironmentId = "env-zeta" }
            return storage.data
        }
        let savedData = try XCTUnwrap(saved)
        let (client, bridge, _) = try await makeClient(
            selectionProvider: { GoatBotDeviceSelection.read(from: MemoryPreferenceStorage(data: savedData)) },
            connectZeta: false
        )
        let channels = try await client.loadBotSettingsChannels()
        XCTAssertEqual(channels, .offline(computer: "Zeta Mac"))
        XCTAssertTrue(bridge.recordedRPCs.filter { $0.method == "bot_channel" }.isEmpty)
    }

    func testLiveBotSelectionUsesSavedMachineAndConfirmedProjectThread() async throws {
        let selection = GoatBotDeviceSelection(botEnvironmentID: "env-zeta", pickedEnvironmentID: nil,
            botRef: .init(environmentId: "env-zeta", projectId: "p", threadId: "t"))
        let (client, _, _) = try await makeClient(selection: selection, connectZeta: true)
        client.frames.botSettings.upsertBotProfileObject(environmentID: "env-zeta",
            botObject: ["botId": "main", "name": "Zeta", "role": "main", "sessionThreadId": "t"])
        let calls = try XCTUnwrap((client as any GoatCoreClientProtocol) as? any GoatBotClientCalls)
        let bots = try await calls.goatBotList()
        XCTAssertEqual(bots.first?.id, "env-zeta::main")
        XCTAssertEqual(bots.first?.chats.first?.id, "t")
    }
}
