import Foundation

/// Durable per-hub storage for `autoJoinCloudMachines` preferences (`U-P2-5`), replacing volatile
/// in-memory state so toggles survive navigation and app restarts.
@MainActor
public final class HubNodesAutoJoinStore {
    public static let shared = HubNodesAutoJoinStore(defaults: .standard)

    private let defaults: UserDefaults
    private let storageKey: String

    public init(defaults: UserDefaults = .standard, storageKey: String = "goat.hubNodes.autoJoinCloudMachines.v1") {
        self.defaults = defaults
        self.storageKey = storageKey
    }

    public func value(for hubID: String) -> Bool {
        let map = loadMap()
        return map[hubID] ?? false
    }

    public func setValue(_ enabled: Bool, for hubID: String) {
        var map = loadMap()
        map[hubID] = enabled
        if let data = try? JSONEncoder().encode(map) {
            defaults.set(data, forKey: storageKey)
        }
    }

    public func removeValue(for hubID: String) {
        var map = loadMap()
        map.removeValue(forKey: hubID)
        if let data = try? JSONEncoder().encode(map) {
            defaults.set(data, forKey: storageKey)
        }
    }

    private func loadMap() -> [String: Bool] {
        guard let data = defaults.data(forKey: storageKey),
              let decoded = try? JSONDecoder().decode([String: Bool].self, from: data)
        else {
            return [:]
        }
        return decoded
    }
}

/// Live Hub Nodes service backed by `LiveGoatCoreClient`'s `subscribe_fleet` projection,
/// R-17D `SupervisorHandle` Hub failover state, durable auto-join persistence, and canonical
/// `dismiss_dev_import_offer` RPC.
@MainActor
public final class LiveSettingsHubNodesService: SettingsHubNodesServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private let autoJoinStore: HubNodesAutoJoinStore

    public convenience init(
        client: any GoatCoreClientProtocol,
        machines: @escaping @MainActor () -> [SettingsMachineRecord]
    ) {
        self.init(client: client, machines: machines, autoJoinStore: .shared)
    }

    public init(
        client: any GoatCoreClientProtocol,
        machines: @escaping @MainActor () -> [SettingsMachineRecord],
        autoJoinStore: HubNodesAutoJoinStore
    ) {
        self.client = client
        self.machines = machines
        self.autoJoinStore = autoJoinStore
    }

    public func loadTargets() async -> [SettingsHubTarget] {
        machines().map { SettingsHubTarget(id: $0.id, label: $0.label, connected: $0.isOnline) }
    }

    public func loadSnapshot(hubID: String, hubLabel: String, hubConnected: Bool) async throws -> SettingsHubNodesSnapshot {
        let persistedAutoJoin = autoJoinStore.value(for: hubID)
        guard let live = try? await mobileLiveClient(client) else {
            return SettingsHubNodesSnapshot(
                hubID: hubID, hubLabel: hubLabel, hubConnected: hubConnected,
                accessNotice: hubConnected ? nil : .hubOff,
                autoJoinCloudMachines: persistedAutoJoin,
                disposable: .unsupported, connectProxyEnabled: nil, supportsDeviceList: false, nodes: []
            )
        }
        let snap = live.frames.botSettings.snapshot(for: hubID)
        if let socketID = try? live.requireAttachedSocket(for: hubID), !snap.fleetReceived {
            try? live.bridge.subscribeTopic(socketID: socketID, environmentID: hubID, topic: "subscribe_fleet", paramsJSON: nil, cursor: nil)
        }
        let refreshed = live.frames.botSettings.snapshot(for: hubID)
        let failover = live.socketGovernor.hubFailoverState()
        let rows = refreshed.fleetPeers.map { peer -> SettingsHubNodeRow in
            let isStandbyActive = failover.failedOver && failover.activeHubID == peer.nodeID
            let note = isStandbyActive
                ? "Active standby hub"
                : (peer.isHub ? "Hub computer" : "Manage hub devices from GOAT on desktop or web.")
            return SettingsHubNodeRow(
                id: peer.nodeID, label: peer.name, transportSummary: peer.transportSummary,
                routesSummary: peer.routesSummary, status: peer.isOnline ? "Online" : "Offline",
                isOnline: peer.isOnline, lastSeenText: peer.lastSeenText, classBadges: peer.classBadges,
                facts: peer.facts, missingCLIs: peer.missingCLIs, childOptIn: peer.childOptIn,
                removable: false, nonRemovableNote: note
            )
        }
        let hasHubScope = refreshed.scopes.map { $0.contains("hub:manage") || $0.contains("fleet:read") || $0.contains("orchestration:read") } ?? true
        return SettingsHubNodesSnapshot(
            hubID: hubID, hubLabel: hubLabel, hubConnected: hubConnected,
            accessNotice: !hubConnected ? nil : (hasHubScope ? nil : .noAccess),
            autoJoinCloudMachines: persistedAutoJoin,
            disposable: .unsupported, connectProxyEnabled: nil, supportsDeviceList: true,
            errorText: nil, relayWarning: nil, openCodexLinkError: nil, importNotices: [], nodes: rows
        )
    }

    public func setAutoJoinCloudMachines(hubID: String, enabled: Bool) async throws {
        let trimmed = hubID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Hub identifier cannot be empty.")
        }
        if let live = try? await mobileLiveClient(client),
           live.frames.livePreview.hasCapability("hub_auto_join", for: trimmed) {
            _ = try await live.performCanonicalRPC(
                environmentID: trimmed,
                method: "update_settings",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["autoJoinCloudMachines": enabled]),
                clientRequestID: UUID().uuidString
            )
        }
        autoJoinStore.setValue(enabled, for: trimmed)
    }

    public func setAttachDisposableMachines(hubID: String, enabled: Bool) async throws {
        _ = (hubID, enabled)
        throw localOnlyRefusal("Attaching disposable machines")
    }

    /// Phone-socket `LocalUiOnly` operations (`crates/goat2-host-ws/src/ws/phone_policy.rs`) refuse honestly.
    private func localOnlyRefusal(_ action: String) -> GoatCoreError {
        .rpcFailure(message: "\(action) is only available from GOAT on desktop or web.")
    }

    public func refreshDisposableMachines(hubID: String) async throws { throw localOnlyRefusal("Refreshing disposable machines") }
    public func setConnectProxy(hubID: String, enabled: Bool) async throws {
        throw GoatCoreError.rpcFailure(message: "Hub proxy routing settings can only be changed from GOAT on desktop or web.")
    }
    public func checkAll(hubID: String) async throws { throw localOnlyRefusal("Checking hub devices") }
    public func checkNode(hubID: String, nodeID: String) async throws { throw localOnlyRefusal("Checking hub devices") }
    public func removeNode(hubID: String, nodeID: String) async throws { throw localOnlyRefusal("Removing hub devices") }
    public func setChildOptIn(hubID: String, nodeID: String, enabled: Bool) async throws { throw localOnlyRefusal("Enabling or disabling hub devices") }
    public func triggerChildSetup(hubID: String, nodeID: String) async throws { try await checkNode(hubID: hubID, nodeID: nodeID) }

    public func dismissNotice(hubID: String, noticeID: String) async throws {
        let live = try await mobileLiveClient(client)
        _ = try await live.performCanonicalRPC(environmentID: hubID, method: "dismiss_dev_import_offer", paramsJSON: "{}", clientRequestID: UUID().uuidString)
    }
}
