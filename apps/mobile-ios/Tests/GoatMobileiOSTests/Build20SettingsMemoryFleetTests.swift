import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Forwarding bridge over `FakeNativeClientBridge` that deterministically answers one-shot
/// `subscribe_settings` and `subscribe_memory_status` frames for Build 20 iOS-20C tests.
private final class B20SettingsFeedBridge: NativeClientBridgeProtocol, @unchecked Sendable {
    let inner = FakeNativeClientBridge()
    private let lock = NSLock()
    private var envID: String
    private var settingsBodyJSON: String?
    private var memoryStatusBodyJSON: String?
    private var recordedRawFrames: [String] = []

    init(envID: String, settingsBodyJSON: String? = nil, memoryStatusBodyJSON: String? = nil) {
        self.envID = envID
        self.settingsBodyJSON = settingsBodyJSON
        self.memoryStatusBodyJSON = memoryStatusBodyJSON
    }

    func setHostSettingsBodyJSON(_ json: String?) {
        lock.withLock { settingsBodyJSON = json }
    }

    var rawSentFrames: [String] { lock.withLock { recordedRawFrames } }

    func sendRawText(socketID: String, text: String) throws {
        lock.withLock { recordedRawFrames.append(text) }
        try inner.sendRawText(socketID: socketID, text: text)
        guard let obj = LiveGoatCoreClientProjections.parseJSONObject(text),
              let type = obj["type"] as? String,
              let subID = obj["subId"] as? String else { return }
        if type == "subscribe_settings", let body = lock.withLock({ settingsBodyJSON }) {
            let targetEnv = lock.withLock { envID }
            let frame = #"{"type":"settings","subId":"\#(subID)","settings":\#(body)}"#
            Task { [inner] in
                inner.emitInboundFrame(environmentID: targetEnv, socketID: socketID, rawJSON: frame)
            }
        } else if type == "subscribe_memory" || type == "subscribe_memory_status",
                  let body = lock.withLock({ memoryStatusBodyJSON }) {
            let targetEnv = lock.withLock { envID }
            let frame = #"{"type":"memory_status","subId":"\#(subID)","status":\#(body)}"#
            Task { [inner] in
                inner.emitInboundFrame(environmentID: targetEnv, socketID: socketID, rawJSON: frame)
            }
        }
    }

    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
    func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
    func setInboundFrameHandler(
        _ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ rawJSON: String) -> Void)?
    ) {
        inner.setInboundFrameHandler(handler)
    }
    func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
    func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
    func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
        try inner.openManagedSocket(environmentID: environmentID, request: request)
    }
    func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
    func sendRpcRequest(
        socketID: String, environmentID: String, method: String,
        paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?
    ) throws -> String {
        try inner.sendRpcRequest(
            socketID: socketID, environmentID: environmentID, method: method,
            paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs
        )
    }
    func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
    func subscribeTopic(
        socketID: String, environmentID: String, topic: String,
        paramsJSON: String?, cursor: String?
    ) throws {
        try inner.subscribeTopic(
            socketID: socketID, environmentID: environmentID, topic: topic,
            paramsJSON: paramsJSON, cursor: cursor
        )
    }
    func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
    func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
        try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64)
    }
    func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
    func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
    }
    func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
        try inner.queryShellCards(environmentID: environmentID, limit: limit)
    }
    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
        try inner.listActivityItems(environmentID: environmentID)
    }
    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
        inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID)
    }
    func enqueueOutbox(
        entryID: String, clientRequestID: String, environmentID: String,
        scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
    ) throws -> NativeOutboxEntryRecord {
        try inner.enqueueOutbox(
            entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
            scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths
        )
    }
    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
        try inner.listOutbox(environmentID: environmentID, scopeID: scopeID)
    }
    func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
    func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
    func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
    func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
        try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs)
    }
    func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
    func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
    func trimMemory() -> NativeTrimReport { inner.trimMemory() }
    func compiledRelays() -> [String] { inner.compiledRelays() }
    func shellSummary() -> NativeShellSummaryRecord? { inner.shellSummary() }
}

@MainActor
private final class ControlledHubNodesService: SettingsHubNodesServing {
    var targets: [SettingsHubTarget] = [
        SettingsHubTarget(id: "hub-a", label: "Hub A", connected: true),
        SettingsHubTarget(id: "hub-b", label: "Hub B", connected: true),
    ]
    var snapshotsByHub: [String: SettingsHubNodesSnapshot] = [:]
    var autoJoinContinuations: [CheckedContinuation<Void, any Error>] = []
    var connectProxyContinuations: [CheckedContinuation<Void, any Error>] = []
    var removeNodeContinuations: [CheckedContinuation<Void, any Error>] = []

    func loadTargets() async -> [SettingsHubTarget] { targets }

    func loadSnapshot(hubID: String, hubLabel: String, hubConnected: Bool) async throws -> SettingsHubNodesSnapshot {
        snapshotsByHub[hubID] ?? SettingsHubNodesSnapshot(
            hubID: hubID,
            hubLabel: hubLabel,
            hubConnected: hubConnected,
            nodes: []
        )
    }

    func setAutoJoinCloudMachines(hubID: String, enabled: Bool) async throws {
        try await withCheckedThrowingContinuation { cont in
            autoJoinContinuations.append(cont)
        }
    }

    func setAttachDisposableMachines(hubID: String, enabled: Bool) async throws {}
    func refreshDisposableMachines(hubID: String) async throws {}

    func setConnectProxy(hubID: String, enabled: Bool) async throws {
        try await withCheckedThrowingContinuation { cont in
            connectProxyContinuations.append(cont)
        }
    }

    func checkAll(hubID: String) async throws {}
    func checkNode(hubID: String, nodeID: String) async throws {}

    func removeNode(hubID: String, nodeID: String) async throws {
        try await withCheckedThrowingContinuation { cont in
            removeNodeContinuations.append(cont)
        }
    }

    func dismissNotice(hubID: String, noticeID: String) async throws {}
    func setChildOptIn(hubID: String, nodeID: String, enabled: Bool) async throws {}
    func triggerChildSetup(hubID: String, nodeID: String) async throws {}
}

@MainActor
private final class FailingExecutionService: SettingsHostExecutionMachineServing {
    var snapshot: SettingsHostExecutionSnapshot
    var saveError: (any Error)?

    init(snapshot: SettingsHostExecutionSnapshot) {
        self.snapshot = snapshot
    }

    func load() async throws -> SettingsHostExecutionSnapshot? { snapshot }

    func save(machineID: String) async throws -> Bool {
        if let saveError { throw saveError }
        return true
    }
}

@MainActor
private final class StaticMachinesClient: SettingsMachinesClienting {
    var records: [SettingsMachineRecord]
    init(_ records: [SettingsMachineRecord]) { self.records = records }
    func loadMachines() async throws -> [SettingsMachineRecord] { records }
    func removeMachine(id: String) async throws { records.removeAll { $0.id == id } }
    func reconnectMachine(id: String) async throws -> SettingsMachineRecord {
        if let idx = records.firstIndex(where: { $0.id == id }) {
            records[idx].status = .online
            return records[idx]
        }
        throw GoatCoreError.environmentOffline(environmentID: id)
    }
}

@MainActor
private final class ControlledServerControlsService: SettingsServerControlsServing {
    var loadContinuations: [CheckedContinuation<[ServerControlsEnvironmentState], any Error>] = []
    var updatedPatches: [ServerControlsPatch] = []

    func loadEnvironments(environmentIDs: [String]) async throws -> [ServerControlsEnvironmentState] {
        try await withCheckedThrowingContinuation { cont in
            loadContinuations.append(cont)
        }
    }

    func updateSettings(environmentID: String, patch: ServerControlsPatch) async throws -> ServerControlsSettings {
        updatedPatches.append(patch)
        var settings = ServerControlsSettings()
        settings.apply(patch)
        return settings
    }

    func removeComputerUseAllowedApp(environmentID: String, app: String) async throws -> [String] { [] }
    func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        ComputerUseControlSnapshot(emergencyStopped: false)
    }
    func checkFleetUpdates(environmentID: String) async throws -> FleetUpdateCheckSnapshot {
        FleetUpdateCheckSnapshot(checkedAt: "", checkingMore: false)
    }
}

/// Red-first regression suite for Build 20 P0 Lane iOS-20C:
/// `S1-P0-4`, `S1-P0-5`, `S1-P1-7`, `S1-P1-8`, `S1-P2-1`, `S2-P1-9`, `S2-P1-14` (Fleet KO).
final class Build20SettingsMemoryFleetTests: XCTestCase {
    private static func makeConnectedLiveClient(
        records: [PersistedPairedMachineRecord],
        primaryEnvID: String,
        scopes: [String] = ["orchestration:read", "orchestration:operate", "settings:write", "memory:read", "memory:write"],
        settingsBodyJSON: String? = nil,
        memoryStatusBodyJSON: String? = nil
    ) async -> (LiveGoatCoreClient, B20SettingsFeedBridge) {
        let bridge = B20SettingsFeedBridge(
            envID: primaryEnvID,
            settingsBodyJSON: settingsBodyJSON,
            memoryStatusBodyJSON: memoryStatusBodyJSON
        )
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.b20c.\(UUID().uuidString)"
        )
        store.savePairedMachines(records)
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000,
            enableNetworkMonitor: false
        )
        client.workspaceBurstCoalesceNanoseconds = 0
        bridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [
                .socketStateChanged(environmentID: primaryEnvID, socketID: "sock-1", state: "connected", detail: nil),
            ],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        let helloPayload: [String: Any] = [
            "type": "phone_hello",
            "environmentId": primaryEnvID,
            "label": records.first(where: { $0.environmentID == primaryEnvID })?.displayName ?? "Mac Studio",
            "trustLevel": "owner",
            "scopes": scopes,
            "capabilities": ["host_memory", "host_memory_settings", "computer_use_stop"],
            "hello": ["capabilities": ["host_memory", "host_memory_settings", "computer_use_stop"]],
        ]
        bridge.inner.emitInboundFrame(
            environmentID: primaryEnvID,
            socketID: "sock-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(helloPayload)
        )
        await client.waitForDrainIdle()
        return (client, bridge)
    }

    // MARK: - S1-P0-4: Server Controls Hydration + Blocked Browser Hosts + Emergency Stop

    @MainActor
    func testS1P04ServerControlsHydratesHostSettingsAndPreservesBlockedBrowserHosts() async throws {
        let envID = "env-b20c-s1p04-\(UUID().uuidString)"
        let hostSettingsJSON = """
        {
            "newWorktreesStartFromOrigin": false,
            "disabledBuiltInSkills": ["goat-docs"],
            "finalConfirm": true,
            "enableAgentBrowserAccess": false,
            "blockedBrowserHosts": ["bank.example", "corp.internal"],
            "browserCaptureRedaction": "off",
            "computerUseEnabled": true,
            "cuaStrictInputGuards": true,
            "agentToolListing": "full",
            "keepAwakeWhileAgentsWork": false,
            "automaticServerUpdates": false
        }
        """
        let record = PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: "ab23cd45ef67gh23ij45kl67mn",
            displayName: "Mac Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "studio.local",
            routeKindRaw: "penRelay"
        )
        let (client, bridge) = await Self.makeConnectedLiveClient(
            records: [record],
            primaryEnvID: envID,
            settingsBodyJSON: hostSettingsJSON
        )
        bridge.inner.rpcResponder = { method, paramsJSON in
            if method == "computer_use_permissions" {
                return (true, #"{"computerUsePermissions":{"enabled":true,"state":"ready","accessibility":"granted","screenRecording":"granted"}}"#, nil)
            }
            if method == "rescan_global_skills" {
                return (true, #"{"globalSkills":{"skills":[{"name":"goat-docs","scope":"built_in","enabled":true}]}}"#, nil)
            }
            if method == "resume_computer_use" {
                return (true, #"{"computerUseState":{"emergencyStopped":false}}"#, nil)
            }
            if method == "update_settings" {
                return (true, #"{"settings":\#(paramsJSON)}"#, nil)
            }
            return (true, "{}", nil)
        }
        bridge.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: #"{"type":"settings","settings":\#(hostSettingsJSON)}"#
        )
        // Real host pushes `HostFrame::ComputerUseState` on connect and transitions (`connection.rs:136-141`).
        bridge.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: #"{"type":"computer_use_state","emergencyStopped":true}"#
        )
        await client.waitForDrainIdle()

        let service = LiveSettingsServerControlsService(
            client: client,
            machines: { [SettingsMachineRecord(id: envID, label: "Mac Studio", status: .online)] },
            cache: ServerControlsConfirmedCache()
        )
        let model = SettingsServerControlsModel(
            page: .agentBehavior,
            environmentIDs: [envID],
            service: service
        )
        await model.load()

        XCTAssertEqual(model.blockedBrowserHosts, ["bank.example", "corp.internal"])
        XCTAssertEqual(model.captureRedactionValueLabel, GoatL10n.sourceText("Off"))
        XCTAssertEqual(model.uniformFinalConfirm, true)
        XCTAssertEqual(model.uniformEnableAgentBrowserAccess, false)
        XCTAssertEqual(model.strictInputGuardsDisplay, .on)
        XCTAssertEqual(model.uniformAgentToolListing, .full)
        XCTAssertEqual(model.uniformKeepAwakeWhileAgentsWork, false)
        XCTAssertEqual(model.uniformAutomaticServerUpdates, false)
        XCTAssertEqual(model.uniformNewWorktreesStartFromOrigin, false)
        XCTAssertEqual(model.builtInSkillEnabled(.goatDocs), false, "Authoritative HostSettings.disabledBuiltInSkills must not be clobbered by rescan_global_skills")
        XCTAssertEqual(model.anyComputerUseEmergencyStopped, true)

        await model.resumeComputerUse(environmentID: envID)
        XCTAssertEqual(model.anyComputerUseEmergencyStopped, false)
        XCTAssertFalse(client.frames.livePreview.computerUseEmergencyStopped(for: envID))

        let added = await model.addBlockedBrowserHost("social.example")
        XCTAssertTrue(added)
        let updateRPC = try XCTUnwrap(bridge.inner.recordedRPCs.last(where: { $0.method == "update_settings" }))
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(updateRPC.paramsJSON))
        XCTAssertEqual(
            params["blockedBrowserHosts"] as? [String],
            ["bank.example", "corp.internal", "social.example"],
            "Adding one blocked browser host must preserve existing host entries hydrated from subscribe_settings"
        )
    }

    // MARK: - S1-P0-5: Default Execution Machine Mapping, BotSettings Update, and Host Error

    @MainActor
    func testS1P05DefaultExecutionMachineMapsEnvToNodeUpdatesBotSettingsAndSurfacesHostError() async throws {
        let localRecord = PersistedPairedMachineRecord(
            environmentID: "env-phone-studio",
            nodeID: "mac-studio-node",
            displayName: "Mac Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "studio.local",
            routeKindRaw: "penRelay"
        )
        let peerRecord = PersistedPairedMachineRecord(
            environmentID: "env-phone-deskb",
            nodeID: "desk-b",
            displayName: "Desk B",
            remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "deskb.local",
            routeKindRaw: "penRelay"
        )
        let (client, bridge) = await Self.makeConnectedLiveClient(
            records: [localRecord, peerRecord],
            primaryEnvID: localRecord.environmentID
        )
        bridge.inner.emitInboundFrame(
            environmentID: localRecord.environmentID,
            socketID: "sock-1",
            rawJSON: #"{"type":"settings","settings":{"defaultExecutionMachine":"last"}}"#
        )
        await client.waitForDrainIdle()
        bridge.inner.rpcResponder = { method, paramsJSON in
            if method == "update_settings" {
                return (true, #"{"settings":\#(paramsJSON)}"#, nil)
            }
            return (true, "{}", nil)
        }

        // 1. Selecting local phone-local environmentID maps forward to host nodeID (`mac-studio-node`).
        let okLocal = try await client.saveDefaultExecutionMachine(
            environmentID: localRecord.environmentID,
            machineID: localRecord.environmentID
        )
        XCTAssertTrue(okLocal)
        let rpc1 = try XCTUnwrap(bridge.inner.recordedRPCs.last(where: { $0.method == "update_settings" }))
        let params1 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc1.paramsJSON))
        XCTAssertEqual(params1["defaultExecutionMachine"] as? String, "mac-studio-node")
        XCTAssertEqual(
            client.frames.botSettings.snapshot(for: localRecord.environmentID).defaultExecutionMachineSetting,
            "mac-studio-node"
        )

        // 2. Selecting peer nodeID (`desk-b`) must NOT map backwards to `env-phone-deskb`.
        let okPeer = try await client.saveDefaultExecutionMachine(
            environmentID: localRecord.environmentID,
            machineID: "desk-b"
        )
        XCTAssertTrue(okPeer)
        let rpc2 = try XCTUnwrap(bridge.inner.recordedRPCs.last(where: { $0.method == "update_settings" }))
        let params2 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc2.paramsJSON))
        XCTAssertEqual(params2["defaultExecutionMachine"] as? String, "desk-b")
        XCTAssertEqual(
            client.frames.botSettings.snapshot(for: localRecord.environmentID).defaultExecutionMachineSetting,
            "desk-b"
        )

        // 3. SettingsMachinesViewModel surfaces the actual host RPC error instead of swallowing it.
        let execService = FailingExecutionService(snapshot: SettingsHostExecutionSnapshot(
            localName: "Mac Studio",
            canWrite: true,
            supportsChoice: true,
            selectedID: "last",
            choices: [
                SettingsHostExecutionChoice(id: "last", label: "Last used"),
                SettingsHostExecutionChoice(id: "desk-b", label: "Desk B"),
            ]
        ))
        execService.saveError = GoatCoreError.rpcFailure(
            message: #"defaultExecutionMachine must be "last", "hub" or a machine id"#
        )
        let machinesVM = SettingsMachinesViewModel(
            client: StaticMachinesClient([SettingsMachineRecord(id: localRecord.environmentID, label: "Mac Studio", status: .online)]),
            hostExecution: execService,
            onOpen: { _ in }
        )
        await machinesVM.load()
        await machinesVM.selectExecution("desk-b")
        XCTAssertEqual(
            machinesVM.hostExecution?.failureMessage,
            #"defaultExecutionMachine must be "last", "hub" or a machine id"#
        )
    }

    // MARK: - S1-P1-7: Hub Nodes Cross-Hub Rollback & Snap-Back

    @MainActor
    func testS1P17HubNodesCrossHubRollbackAndSnapBackPrevented() async {
        let service = ControlledHubNodesService()
        service.snapshotsByHub["hub-a"] = SettingsHubNodesSnapshot(
            hubID: "hub-a",
            hubLabel: "Hub A",
            hubConnected: true,
            autoJoinCloudMachines: false,
            connectProxyEnabled: false,
            nodes: [SettingsHubNodeRow(id: "shared-node", label: "Worker 1", status: "online", isOnline: true)]
        )
        service.snapshotsByHub["hub-b"] = SettingsHubNodesSnapshot(
            hubID: "hub-b",
            hubLabel: "Hub B",
            hubConnected: true,
            autoJoinCloudMachines: false,
            connectProxyEnabled: false,
            nodes: [SettingsHubNodeRow(id: "shared-node", label: "Worker 1 on B", status: "online", isOnline: true)]
        )

        let vm = SettingsHubNodesViewModel(service: service)
        await vm.load()
        XCTAssertEqual(vm.snapshot?.hubID, "hub-a")

        // Start autoJoin & connectProxy toggles on Hub A, then switch to Hub B before Hub A fails.
        let autoJoinTask = Task { await vm.setAutoJoinCloudMachines(true) }
        let proxyTask = Task { await vm.setConnectProxy(true) }
        await Task.yield()
        await Task.yield()

        // While Hub A's optimistic toggle is in flight, a stale refresh on Hub A must not snap it back.
        await vm.refreshSelectedHub()
        XCTAssertEqual(vm.snapshot?.autoJoinCloudMachines, true, "Stale refresh must not snap back in-flight toggle")
        XCTAssertEqual(vm.snapshot?.connectProxyEnabled, true, "Stale refresh must not snap back in-flight proxy toggle")

        // Switch to Hub B while Hub A's RPCs are still pending.
        await vm.selectHub("hub-b")
        XCTAssertEqual(vm.snapshot?.hubID, "hub-b")
        XCTAssertEqual(vm.snapshot?.autoJoinCloudMachines, false)
        XCTAssertEqual(vm.snapshot?.connectProxyEnabled, false)

        // Fail Hub A's RPCs: Hub B's snapshot and actionError must stay untouched!
        for cont in service.autoJoinContinuations {
            cont.resume(throwing: GoatCoreError.rpcFailure(message: "Hub A offline"))
        }
        service.autoJoinContinuations.removeAll()
        for cont in service.connectProxyContinuations {
            cont.resume(throwing: GoatCoreError.rpcFailure(message: "Hub A proxy denied"))
        }
        service.connectProxyContinuations.removeAll()
        await autoJoinTask.value
        await proxyTask.value

        XCTAssertEqual(vm.snapshot?.hubID, "hub-b")
        XCTAssertEqual(vm.snapshot?.autoJoinCloudMachines, false, "Hub A failure must never flip Hub B toggle")
        XCTAssertEqual(vm.snapshot?.connectProxyEnabled, false, "Hub A failure must never flip Hub B proxy toggle")
        XCTAssertNil(vm.actionError, "Hub A failure must not pollute Hub B actionError")
    }

    // MARK: - S1-P1-8: Memory V2 memory_revert_run Wired

    @MainActor
    func testS1P18MemoryV2RevertRunWired() async throws {
        let envID = "env-b20c-mem-\(UUID().uuidString)"
        let record = PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: "ab23cd45ef67gh23ij45kl67mn",
            displayName: "Mac Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "studio.local",
            routeKindRaw: "penRelay"
        )
        let statusJSON = """
        {
            "enabled": true,
            "syncEnabled": true,
            "deviceId": "studio-1",
            "fileCount": 1,
            "conflictCount": 0,
            "tombstoneCount": 0,
            "updatedAt": "2026-12-21T10:00:00Z",
            "sync": {"peers": []},
            "budget": {
                "filesBytes": 100,
                "filesHardBytes": 1024,
                "historyBytes": 100,
                "indexBytes": 0,
                "syncJournalBytes": 0,
                "syncJournalHardBytes": 1024,
                "inboxBytes": 0
            }
        }
        """
        let (client, bridge) = await Self.makeConnectedLiveClient(
            records: [record],
            primaryEnvID: envID,
            memoryStatusBodyJSON: statusJSON
        )
        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "memory_list_files":
                return (true, #"{"memoryFiles":[]}"#, nil)
            case "memory_list_history_runs":
                return (true, #"{"memoryHistoryRuns":[{"runId":"run-42","kind":"dreaming","at":"2026-12-21T10:00:00Z","actor":"dreamer","deviceId":"studio-1","summary":"Dream run","revertible":true,"files":[]}]}"#, nil)
            case "memory_effective_prompt":
                return (true, #"{"memoryEffectivePrompt":{"excludeSharedMemory":false,"l1Hash":"hash","slots":[],"rendered":"text"}}"#, nil)
            case "memory_external_sources":
                return (true, #"{"memoryExternalSources":{"sources":[],"supported":true}}"#, nil)
            case "memory_revert_run":
                return (true, #"{"memoryRevert":{"revertRunId":"rev-1","targetRunId":"run-42","restoredFiles":["USER.md","PROJECTS.md"],"skippedTombstoned":1,"mergedWithLaterEdits":["USER.md"]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let machine = SettingsMachineRecord(id: envID, label: "Mac Studio", status: .online)
        let route = SettingsMemoryRouteViewModel(
            params: ["environmentId": envID],
            machines: [machine],
            client: client
        )
        await route.load()
        defer { route.stop() }

        XCTAssertEqual(route.state, .connected)
        XCTAssertNotNil(route.v2.actions.onRevertRun, "Memory V2 must wire onRevertRun for writable GOAT 2 connections")
        let run = SettingsMemoryV2HistoryRun(
            runID: "run-42",
            kind: .dreaming,
            at: "2026-12-21T10:00:00Z",
            deviceLabel: "Mac Studio",
            summary: "Dream run",
            revertible: true,
            revertedBy: nil,
            files: []
        )
        await route.v2.confirmRevert(run)
        XCTAssertTrue(route.v2.isRunReverted(run))
        XCTAssertEqual(
            route.v2.notice,
            "Reverted 2 file(s). 1 permanently forgotten item(s) stayed removed. Preserved later edits in: USER.md"
        )
        let revertRPC = try XCTUnwrap(bridge.inner.recordedRPCs.last(where: { $0.method == "memory_revert_run" }))
        let revertParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(revertRPC.paramsJSON))
        XCTAssertEqual(revertParams["runId"] as? String, "run-42")
    }

    // MARK: - S2-P1-14: Fleet KO Localization

    func testS2P114FleetRowCopyAndHubPromptRespectKoreanLocale() {
        let original = GoatL10n.activeLocale
        GoatL10n.setActiveLocale(Locale(identifier: "ko"))
        defer { GoatL10n.setActiveLocale(original) }

        XCTAssertEqual(FleetRowCopy.statusLabel(.online), "온라인")
        XCTAssertEqual(FleetRowCopy.statusLabel(.offline), "오프라인")
        XCTAssertEqual(FleetRowCopy.statusLabel(.switchedOff), "꺼짐")
        XCTAssertEqual(FleetRowCopy.sectionTitle(.pinned), "고정됨")
        XCTAssertEqual(FleetRowCopy.sectionTitle(.all), "전체 기기")
        XCTAssertEqual(FleetRowCopy.filterTitle(.needsYou), "확인 필요")
        XCTAssertEqual(
            FleetRowCopy.metaLabel(FleetMachineSummary(environmentId: "a", label: "Studio", status: .online, waitingCount: 2)),
            "확인 필요 · 2"
        )
        let hub = FleetMachineSummary(environmentId: "hub", label: "Mac Studio", status: .offline)
        let standby = FleetMachineSummary(environmentId: "mini", label: "Mac mini", status: .online)
        let prompt = FleetHubPrompt(hub: hub, standby: standby)
        XCTAssertEqual(prompt.bannerTitle, "허브(Mac Studio)가 오프라인이에요")
        XCTAssertEqual(prompt.buttonTitle, "Mac mini을(를) 허브로 설정")
        XCTAssertEqual(FleetRowCopy.onlineCountLabel(online: 2, total: 3, locale: Locale(identifier: "ko")), "3대 중 2대 온라인")
        XCTAssertEqual(FleetRowCopy.hubBadgeTitle(locale: Locale(identifier: "ko")), "허브")
        XCTAssertEqual(FleetRowCopy.pinAccessibilityLabel(machineLabel: "Mac mini", isPinned: true, locale: Locale(identifier: "ko")), "Mac mini 고정 해제")
        XCTAssertEqual(OfflineHubRecoveryCopy.standbyTitle(standbyLabel: "Mac mini", locale: Locale(identifier: "ko")), "대기 허브 Mac mini을(를) 통해 연결됨")
        XCTAssertEqual(OfflineHubRecoveryCopy.useStandbyAction(standbyLabel: "Mac mini", locale: Locale(identifier: "ko")), "Mac mini 사용")
        XCTAssertEqual(OfflineHubRecoveryCopy.manageMachinesAction(locale: Locale(identifier: "ko")), "기기 관리")
        XCTAssertEqual(OfflineHubRecoveryCopy.recoveryDetail(status: .checking, offlineHubLabel: "Mac Studio", locale: Locale(identifier: "ko")), "Mac Studio이(가) 돌아왔는지 확인하고 있어요. 이 앱이 그 기기로 자동으로 돌아가요.")
        XCTAssertEqual(OfflineHubRecoveryCopy.recoveryDetail(status: .back, offlineHubLabel: "Mac Studio", locale: Locale(identifier: "ko")), "Mac Studio이(가) 돌아왔어요. 곧 다시 전환해요.")
    }

    // MARK: - S1-P0-4 Negative: Unhydrated Blocked Browser Hosts Fails Closed

    @MainActor
    func testS1P04UnhydratedBlockedBrowserHostsFailsClosedWithoutWiping() async throws {
        let envID = "env-b20c-unhydrated-\(UUID().uuidString)"
        let record = PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: "ab23cd45ef67gh23ij45kl67mn",
            displayName: "Mac Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "studio.local",
            routeKindRaw: "penRelay"
        )
        let (client, bridge) = await Self.makeConnectedLiveClient(
            records: [record],
            primaryEnvID: envID,
            settingsBodyJSON: nil
        )
        bridge.inner.rpcResponder = { _, _ in (true, "{}", nil) }

        let service = LiveSettingsServerControlsService(
            client: client,
            machines: { [SettingsMachineRecord(id: envID, label: "Mac Studio", status: .online)] },
            cache: ServerControlsConfirmedCache(),
            liveReadTimeout: .milliseconds(50)
        )
        var patch = ServerControlsPatch()
        patch.blockedBrowserHosts = ["new-only.example"]
        do {
            _ = try await service.updateSettings(environmentID: envID, patch: patch)
            XCTFail("Expected unhydrated blockedBrowserHosts write to fail closed")
        } catch {
            XCTAssertFalse(
                bridge.inner.recordedRPCs.contains(where: { $0.method == "update_settings" }),
                "Must never send update_settings with blockedBrowserHosts before HostSettings hydration"
            )
        }
    }

    // MARK: - S1-P0-5 Negative: Pen 26-char Transport Node ID Never Sent

    @MainActor
    func testS1P05PenTransportNodeIDNeverSentAsDefaultExecutionMachine() async throws {
        let envID = "11111111-2222-3333-4444-555555555555"
        let realPenNodeID = "ab23cd45ef67gh23ij45kl67mn"
        let record = PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: realPenNodeID,
            displayName: "Mac Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "studio.local",
            routeKindRaw: "penRelay"
        )
        let (client, bridge) = await Self.makeConnectedLiveClient(records: [record], primaryEnvID: envID)
        bridge.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: #"{"type":"settings","settings":{"defaultExecutionMachine":"last"}}"#
        )
        await client.waitForDrainIdle()
        bridge.inner.rpcResponder = { _, paramsJSON in (true, #"{"settings":\#(paramsJSON)}"#, nil) }

        let ok = try await client.saveDefaultExecutionMachine(environmentID: envID, machineID: envID)
        XCTAssertTrue(ok)
        let rpc = try XCTUnwrap(bridge.inner.recordedRPCs.last(where: { $0.method == "update_settings" }))
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
        XCTAssertEqual(params["defaultExecutionMachine"] as? String, envID)
        XCTAssertNotEqual(params["defaultExecutionMachine"] as? String, realPenNodeID)

        do {
            _ = try await client.saveDefaultExecutionMachine(environmentID: envID, machineID: realPenNodeID)
            XCTFail("Direct 26-char Pen transport node ID must be rejected")
        } catch {
            // Expected fail-closed rejection.
        }
    }

    // MARK: - S1-P1-7 Extra: Cross-Hub removeNode Guard

    @MainActor
    func testS1P17HubNodesRemoveNodeOnOldHubDoesNotMutateNewHub() async {
        let service = ControlledHubNodesService()
        service.snapshotsByHub["hub-a"] = SettingsHubNodesSnapshot(
            hubID: "hub-a", hubLabel: "Hub A", hubConnected: true,
            nodes: [SettingsHubNodeRow(id: "shared-node", label: "Node A", status: "online", isOnline: true)]
        )
        service.snapshotsByHub["hub-b"] = SettingsHubNodesSnapshot(
            hubID: "hub-b", hubLabel: "Hub B", hubConnected: true,
            nodes: [SettingsHubNodeRow(id: "shared-node", label: "Node B", status: "online", isOnline: true)]
        )
        let vm = SettingsHubNodesViewModel(service: service)
        await vm.load()

        let removeTask = Task { await vm.removeNode("shared-node") }
        await Task.yield()
        await Task.yield()
        await vm.selectHub("hub-b")
        XCTAssertTrue(vm.busyNodeIDs.isEmpty, "Hub A busy node must not bleed into Hub B")

        for cont in service.removeNodeContinuations { cont.resume(returning: ()) }
        service.removeNodeContinuations.removeAll()
        await removeTask.value

        XCTAssertEqual(vm.snapshot?.hubID, "hub-b")
        XCTAssertEqual(vm.snapshot?.nodes.map(\.id), ["shared-node"], "Hub A removal must not delete Hub B's node")
    }

    // MARK: - S1-P1-8 Read-Only Scope Guard

    @MainActor
    func testS1P18MemoryV2RevertRunHiddenWhenReadOnly() async throws {
        let envID = "env-b20c-mem-ro-\(UUID().uuidString)"
        let record = PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: "ab23cd45ef67gh23ij45kl67mn",
            displayName: "Mac Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "studio.local",
            routeKindRaw: "penRelay"
        )
        let statusJSON = #"{"enabled":true,"syncEnabled":true,"deviceId":"studio-ro","fileCount":0,"conflictCount":0,"tombstoneCount":0,"updatedAt":"2026-12-21T10:00:00Z","sync":{"peers":[]},"budget":{"filesBytes":0,"filesHardBytes":1024,"historyBytes":0,"indexBytes":0,"syncJournalBytes":0,"syncJournalHardBytes":1024,"inboxBytes":0}}"#
        let (client, bridge) = await Self.makeConnectedLiveClient(
            records: [record],
            primaryEnvID: envID,
            scopes: ["orchestration:read", "memory:read"],
            memoryStatusBodyJSON: statusJSON
        )
        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "memory_list_files": return (true, #"{"memoryFiles":[]}"#, nil)
            case "memory_list_history_runs": return (true, #"{"memoryHistoryRuns":[]}"#, nil)
            case "memory_effective_prompt": return (true, #"{"memoryEffectivePrompt":{"excludeSharedMemory":false,"l1Hash":"hash","slots":[],"rendered":"text"}}"#, nil)
            case "memory_external_sources": return (true, #"{"memoryExternalSources":{"sources":[],"supported":true}}"#, nil)
            default: return (true, "{}", nil)
            }
        }
        let route = SettingsMemoryRouteViewModel(
            params: ["environmentId": envID],
            machines: [SettingsMachineRecord(id: envID, label: "Mac Studio", status: .online)],
            client: client
        )
        await route.load()
        defer { route.stop() }
        XCTAssertEqual(route.state, .connected)
        XCTAssertNil(route.v2.actions.onRevertRun, "Read-only memory connections must not expose onRevertRun")
    }

    // MARK: - S1-P2-1: LiveHostAppearanceService Reset Propagates Error

    @MainActor
    func testS1P21LiveHostAppearanceResetPropagatesErrorInsteadOfSwallowing() async {
        let envID = "env-b20c-appearance-\(UUID().uuidString)"
        let record = PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: "ab23cd45ef67gh23ij45kl67mn",
            displayName: "Mac Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "studio.local",
            routeKindRaw: "penRelay"
        )
        let (client, bridge) = await Self.makeConnectedLiveClient(records: [record], primaryEnvID: envID)
        bridge.inner.rpcResponder = { method, _ in
            if method == "update_appearance" {
                return (false, nil, "Theme reset denied by host.")
            }
            if method == "read_appearance" {
                return (true, #"{"appearance":{"themeId":"ocean","environmentTheme":{"id":"ocean"},"layout":null}}"#, nil)
            }
            return (true, "{}", nil)
        }

        let prefs = SettingsPreferences(storage: MemoryPreferenceStorage())
        let service = LiveHostAppearanceService(
            client: client,
            preferences: prefs,
            machines: { [SettingsMachineRecord(id: envID, label: "Mac Studio", status: .online)] }
        )
        let model = SettingsAppearancePageModel(
            preferences: prefs,
            hostAppearance: SettingsHostAppearance(themeID: "ocean", environmentThemeID: "ocean", hasLayout: false),
            hostAppearanceServing: service
        )

        XCTAssertTrue(model.showsAgentThemeReset)
        await model.resetAgentTheme()
        XCTAssertEqual(service.lastResetError, "Theme reset denied by host.")
        XCTAssertEqual(model.resetErrorMessage, "Theme reset denied by host.")
        XCTAssertTrue(model.showsAgentThemeReset, "Failed theme reset must preserve customized state")
    }

    // MARK: - S2-P1-9: Offline Hub Recovery Banner, Standby Failover & Auto-Failback

    @MainActor
    func testS2P19OfflineHubRecoveryStateStandbyFailoverAndAutoFailback() async {
        let hubOffline = OfflineHubBannerEnvironment(environmentId: "hub", label: "Mac Studio", isOnline: false, connectionState: "error")
        let laptopOnline = OfflineHubBannerEnvironment(environmentId: "mbp", label: "MacBook Pro", isOnline: true, connectionState: "connected")
        let miniOnline = OfflineHubBannerEnvironment(environmentId: "mini", label: "Mac mini", isOnline: true, connectionState: "connected")

        // 1. Prefers desktop/server standby over sleep-prone laptop.
        let standbyAvail = FleetModel.evaluateOfflineHubRecovery(
            catalogReady: true,
            environments: [hubOffline, laptopOnline, miniOnline],
            preferredHubId: "hub"
        )
        XCTAssertEqual(standbyAvail.kind, .hubOfflineStandbyAvailable)
        XCTAssertEqual(standbyAvail.recommendedStandby?.environmentId, "mini")

        // 2. Phone-wide offline (all "offline") suppresses banner.
        let allOffline = FleetModel.evaluateOfflineHubRecovery(
            catalogReady: true,
            environments: [
                OfflineHubBannerEnvironment(environmentId: "hub", label: "Mac Studio", isOnline: false, connectionState: "offline"),
                OfflineHubBannerEnvironment(environmentId: "mini", label: "Mac mini", isOnline: false, connectionState: "offline"),
            ],
            preferredHubId: "hub"
        )
        XCTAssertEqual(allOffline.kind, .none)

        // 3. No standby available yields hubOfflineNoStandby.
        let noStandby = FleetModel.evaluateOfflineHubRecovery(
            catalogReady: true,
            environments: [hubOffline],
            preferredHubId: "hub"
        )
        XCTAssertEqual(noStandby.kind, .hubOfflineNoStandby)

        // 4. Active standby failover + recovery status transitions.
        let failedOver = FleetModel.evaluateOfflineHubRecovery(
            catalogReady: true,
            environments: [hubOffline, miniOnline],
            preferredHubId: "hub",
            activeHubId: "mini",
            failedOver: true
        )
        XCTAssertEqual(failedOver.kind, .failedOverToStandby)
        XCTAssertEqual(failedOver.activeStandby?.environmentId, "mini")
        XCTAssertEqual(FleetModel.standbyHubRecovery(preferredConnectionState: "error", probing: false), .offline)
        XCTAssertEqual(FleetModel.standbyHubRecovery(preferredConnectionState: "reconnecting", probing: false), .checking)
        XCTAssertEqual(FleetModel.standbyHubRecovery(preferredConnectionState: "connected", probing: false), .back)

        // 5. SettingsMachinesViewModel standby switchover -> auto-failback on reconnect -> promoteToHub.
        let suiteName = "test.b20c.overrides.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let overrides = SettingsMachineDeviceOverridesStore(defaults: defaults, keyPrefix: "b20c.")

        let client = StaticMachinesClient([
            SettingsMachineRecord(id: "hub", label: "Mac Studio", status: .authExpired),
            SettingsMachineRecord(id: "mini", label: "Mac mini", status: .online),
        ])
        let vm = SettingsMachinesViewModel(
            client: client,
            overridesStore: overrides,
            onOpen: { _ in }
        )
        await vm.load()
        XCTAssertEqual(vm.offlineHubRecoveryState.kind, .hubOfflineStandbyAvailable)
        XCTAssertEqual(vm.offlineHubRecoveryState.recommendedStandby?.environmentId, "mini")

        vm.switchToStandbyMachine("mini")
        XCTAssertTrue(vm.hubFailedOver)
        XCTAssertEqual(vm.offlineHubRecoveryState.kind, .failedOverToStandby)

        // Preferred Hub reconnects -> auto-failback clears standby state!
        await vm.reconnect("hub")
        XCTAssertFalse(vm.hubFailedOver)
        XCTAssertNil(vm.activeStandbyHubID)
        XCTAssertEqual(vm.offlineHubRecoveryState.kind, .none)

        // Promote standby to Hub persists to overrides store and updates openPairing() replaceEnvironmentId.
        var openedRoute: SettingsRouteRequest?
        let vmWithRoute = SettingsMachinesViewModel(
            client: client,
            overridesStore: overrides,
            onOpen: { openedRoute = $0 }
        )
        await vmWithRoute.load()
        vmWithRoute.promoteToHub("mini")
        XCTAssertEqual(overrides.selectedHubID, "mini")
        XCTAssertEqual(vmWithRoute.hubLabel, "Mac mini")
        vmWithRoute.openPairing()
        XCTAssertEqual(openedRoute?.params["replaceEnvironmentId"], "mini")
    }

    // MARK: - C-Gate P0-1 & P1-2: Late Hydration Fail-Closed & Slow Load vs Completed Write

    @MainActor
    func testS1P04LateHydrationWithExistingBlockedHostsFailsClosedInsteadOfWiping() async throws {
        let envID = "env-b20c-late-hydrate-\(UUID().uuidString)"
        let record = PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: "ab23cd45ef67gh23ij45kl67mn",
            displayName: "Mac Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "studio.local",
            routeKindRaw: "penRelay"
        )
        let (client, bridge) = await Self.makeConnectedLiveClient(
            records: [record],
            primaryEnvID: envID,
            settingsBodyJSON: nil
        )
        bridge.inner.rpcResponder = { _, _ in (true, "{}", nil) }

        let cache = ServerControlsConfirmedCache()
        let service = LiveSettingsServerControlsService(
            client: client,
            machines: { [SettingsMachineRecord(id: envID, label: "Mac Studio", status: .online)] },
            cache: cache,
            liveReadTimeout: .milliseconds(50)
        )
        // Initial load times out on subscribe_settings -> unhydrated empty list.
        _ = try await service.loadEnvironments(environmentIDs: [envID])
        XCTAssertFalse(cache.isHydrated(envID))

        // Host now answers subscribe_settings with existing blocked hosts when updateSettings runs.
        bridge.setHostSettingsBodyJSON(#"{"blockedBrowserHosts":["bank.example","corp.internal"]}"#)
        var patch = ServerControlsPatch()
        patch.blockedBrowserHosts = ["new-only.example"]
        do {
            _ = try await service.updateSettings(environmentID: envID, patch: patch)
            XCTFail("Expected unhydrated blockedBrowserHosts write to fail closed when host already has entries")
        } catch {
            XCTAssertFalse(
                bridge.inner.recordedRPCs.contains(where: { $0.method == "update_settings" }),
                "Must never send stale pre-hydration replacement list that wipes existing host entries"
            )
            XCTAssertTrue(cache.isHydrated(envID))
            XCTAssertEqual(cache.get(envID)?.blockedBrowserHosts, ["bank.example", "corp.internal"])
        }
    }

    @MainActor
    func testS1P04SlowLoadDoesNotOverwriteCompletedWrite() async {
        let service = ControlledServerControlsService()
        let model = SettingsServerControlsModel(
            page: .agentBehavior,
            environmentIDs: ["studio"],
            service: service
        )

        // Initial load completes so targets are populated and writable.
        let initialLoad = Task { await model.load() }
        await Task.yield()
        await Task.yield()
        service.loadContinuations.removeFirst().resume(returning: [
            ServerControlsEnvironmentState(
                environmentID: "studio",
                label: "Mac Studio",
                canWrite: true,
                settings: ServerControlsSettings(finalConfirm: false)
            ),
        ])
        await initialLoad.value
        XCTAssertEqual(model.uniformFinalConfirm, false)

        // Start a slow refresh, complete a write while it's in flight, then let the stale refresh land.
        let slowLoad = Task { await model.load() }
        await Task.yield()
        await Task.yield()
        await model.setFinalConfirm(true)
        XCTAssertEqual(model.uniformFinalConfirm, true)

        service.loadContinuations.removeFirst().resume(returning: [
            ServerControlsEnvironmentState(
                environmentID: "studio",
                label: "Mac Studio",
                canWrite: true,
                settings: ServerControlsSettings(finalConfirm: false)
            ),
        ])
        await slowLoad.value
        XCTAssertEqual(model.uniformFinalConfirm, true, "Stale load finishing after a completed write must not clobber confirmed settings")
    }

    // MARK: - C-Gate P1-3 & P2-2: Catalog LocalNodeID Precedence, Dedup & Sibling BotSettings Preservation

    @MainActor
    func testS1P05CatalogLocalNodeConsistencyDeduplicationAndSiblingBotSettingsPreserved() async throws {
        let envID = "env-phone-studio"
        let penNodeID = "ab23cd45ef67gh23ij45kl67mn"
        let hostNodeID = "alpha-studio-node"
        let record = PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: penNodeID,
            displayName: "Mac Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "studio.local",
            routeKindRaw: "penRelay"
        )
        let (client, bridge) = await Self.makeConnectedLiveClient(records: [record], primaryEnvID: envID)
        client.frames.catalog.recordLocalNodeID(hostNodeID, forTransport: envID)
        bridge.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: #"{"type":"settings","settings":{"defaultExecutionMachine":"last","autoResumeLimitedThreads":true,"snoozeLimitedThreads":true,"sidebarAutoSettleOnMerge":false,"goatBotHome":{"environmentId":"home-1","claimedAt":1000,"claimId":"c1"}}}"#
        )
        bridge.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: #"{"type":"fleet","homeNodeId":"\#(hostNodeID)","machines":[{"status":{"machine":{"nodeId":"\#(hostNodeID)","name":"Mac Studio"},"state":"online","enabled":true},"penNodeId":"\#(penNodeID)"},{"status":{"machine":{"nodeId":"desk-b","name":"Desk B"},"state":"online","enabled":true},"penNodeId":"cd45ef67gh23ij45kl67mn23ab"}]}"#
        )
        await client.waitForDrainIdle()
        // Host returns a 2-key partial settings dict (missing threadServerSettings & goatBotHome).
        bridge.inner.rpcResponder = { _, _ in
            (true, #"{"settings":{"defaultExecutionMachine":"\#(hostNodeID)","finalConfirm":true}}"#, nil)
        }

        let before = try await client.loadHostExecutionSnapshot(environmentID: envID)
        XCTAssertEqual(before.choices.filter { $0.id == hostNodeID }.count, 1, "Local machine must not be duplicated by fleet peers")
        XCTAssertFalse(before.choices.contains(where: { $0.id == penNodeID }))

        let saved = try await client.saveDefaultExecutionMachine(environmentID: envID, machineID: envID)
        XCTAssertTrue(saved)

        let after = try await client.loadHostExecutionSnapshot(environmentID: envID)
        XCTAssertEqual(after.selectedID, hostNodeID)
        XCTAssertTrue(after.choices.contains(where: { $0.id == after.selectedID }))

        let botSnap = client.frames.botSettings.snapshot(for: envID)
        XCTAssertEqual(botSnap.threadServerSettings?.autoResumeLimitedThreads, true, "Sibling threadServerSettings must not be clobbered on partial update_settings response")
        XCTAssertEqual(botSnap.threadServerSettings?.autoSettleOnMerge, false)
        XCTAssertEqual(botSnap.goatBotHomeClaim?.environmentID, "home-1", "Sibling goatBotHomeClaim must not be clobbered on partial update_settings response")
    }

    // MARK: - C-Gate P1-4: Double-Toggle Failure Rolls Back to Confirmed Baseline

    @MainActor
    func testS1P17HubNodesDoubleToggleFailureRollsBackToConfirmedBaseline() async {
        let service = ControlledHubNodesService()
        service.snapshotsByHub["hub-a"] = SettingsHubNodesSnapshot(
            hubID: "hub-a",
            hubLabel: "Hub A",
            hubConnected: true,
            autoJoinCloudMachines: false,
            connectProxyEnabled: false,
            nodes: []
        )
        let vm = SettingsHubNodesViewModel(service: service)
        await vm.load()
        XCTAssertEqual(vm.snapshot?.autoJoinCloudMachines, false)

        let op1 = Task { await vm.setAutoJoinCloudMachines(true) }
        await Task.yield()
        await Task.yield()
        XCTAssertEqual(vm.snapshot?.autoJoinCloudMachines, true)

        let op2 = Task { await vm.setAutoJoinCloudMachines(false) }
        await Task.yield()
        await Task.yield()
        XCTAssertEqual(vm.snapshot?.autoJoinCloudMachines, false)

        // Both RPCs fail -> must roll back to confirmed baseline `false`, never unconfirmed optimistic `true`!
        let conts = service.autoJoinContinuations
        service.autoJoinContinuations.removeAll()
        XCTAssertEqual(conts.count, 2)
        conts[0].resume(throwing: GoatCoreError.rpcFailure(message: "Op 1 failed"))
        conts[1].resume(throwing: GoatCoreError.rpcFailure(message: "Op 2 failed"))
        await op1.value
        await op2.value

        XCTAssertEqual(vm.snapshot?.autoJoinCloudMachines, false, "Double-toggle failure must restore server-confirmed baseline (false), not unconfirmed optimistic true")
        XCTAssertEqual(vm.actionError, "Op 2 failed")
    }
}
