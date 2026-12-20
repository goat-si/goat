import Foundation

/// Live Hub Nodes service backed by `LiveGoatCoreClient`'s `subscribe_fleet` projection and
/// canonical fleet RPCs (`retry_machine`, `forget_machine`, `set_machine_enabled`, `opencodex_sync`,
/// `dismiss_dev_import_offer`), replacing the hardcoded `DefaultSettingsHubNodesService` stub.
@MainActor
public final class LiveSettingsHubNodesService: SettingsHubNodesServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private var autoJoinByHub: [String: Bool] = [:]

    public init(
        client: any GoatCoreClientProtocol,
        machines: @escaping @MainActor () -> [SettingsMachineRecord]
    ) {
        self.client = client
        self.machines = machines
    }

    public func loadTargets() async -> [SettingsHubTarget] {
        machines().map { SettingsHubTarget(id: $0.id, label: $0.label, connected: $0.isOnline) }
    }

    public func loadSnapshot(hubID: String, hubLabel: String, hubConnected: Bool) async throws -> SettingsHubNodesSnapshot {
        guard let live = try? await mobileLiveClient(client) else {
            return SettingsHubNodesSnapshot(
                hubID: hubID,
                hubLabel: hubLabel,
                hubConnected: hubConnected,
                accessNotice: hubConnected ? nil : .hubOff,
                autoJoinCloudMachines: autoJoinByHub[hubID] ?? false,
                disposable: .unsupported,
                connectProxyEnabled: nil,
                supportsDeviceList: false,
                nodes: []
            )
        }
        let snap = live.frames.botSettings.snapshot(for: hubID)
        if let socketID = try? live.requireAttachedSocket(for: hubID), !snap.fleetReceived {
            try? live.bridge.subscribeTopic(
                socketID: socketID,
                environmentID: hubID,
                topic: "subscribe_fleet",
                paramsJSON: nil,
                cursor: nil
            )
        }
        let refreshed = live.frames.botSettings.snapshot(for: hubID)
        let rows: [SettingsHubNodeRow] = refreshed.fleetPeers.map { peer in
            SettingsHubNodeRow(
                id: peer.nodeID,
                label: peer.name,
                transportSummary: peer.transportSummary,
                routesSummary: peer.routesSummary,
                status: peer.isOnline ? "Online" : "Offline",
                isOnline: peer.isOnline,
                lastSeenText: peer.lastSeenText,
                classBadges: peer.classBadges,
                facts: peer.facts,
                missingCLIs: peer.missingCLIs,
                childOptIn: peer.childOptIn,
                removable: peer.removable
            )
        }
        let hasHubScope = refreshed.scopes.map { $0.contains("hub:manage") || $0.contains("fleet:read") || $0.contains("orchestration:read") } ?? true
        let notice: SettingsHubAccessNoticeKind? = !hubConnected ? nil : (hasHubScope ? nil : .noAccess)
        return SettingsHubNodesSnapshot(
            hubID: hubID,
            hubLabel: hubLabel,
            hubConnected: hubConnected,
            accessNotice: notice,
            autoJoinCloudMachines: autoJoinByHub[hubID] ?? false,
            disposable: .unsupported,
            connectProxyEnabled: nil,
            supportsDeviceList: true,
            errorText: nil,
            relayWarning: nil,
            openCodexLinkError: nil,
            importNotices: [],
            nodes: rows
        )
    }

    public func setAutoJoinCloudMachines(hubID: String, enabled: Bool) async throws {
        autoJoinByHub[hubID] = enabled
    }

    public func setAttachDisposableMachines(hubID: String, enabled: Bool) async throws {
        _ = (hubID, enabled)
    }

    public func refreshDisposableMachines(hubID: String) async throws {
        let live = try await mobileLiveClient(client)
        _ = try await live.performCanonicalRPC(
            environmentID: hubID,
            method: "opencodex_sync",
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString
        )
    }

    public func setConnectProxy(hubID: String, enabled: Bool) async throws {
        let live = try await mobileLiveClient(client)
        _ = try await live.performCanonicalRPC(
            environmentID: hubID,
            method: "update_settings",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["cliProxyEnabled": enabled]),
            clientRequestID: UUID().uuidString
        )
    }

    public func checkAll(hubID: String) async throws {
        let live = try await mobileLiveClient(client)
        let peers = live.frames.botSettings.snapshot(for: hubID).fleetPeers
        for peer in peers where !peer.isHub {
            _ = try? await live.performCanonicalRPC(
                environmentID: hubID,
                method: "retry_machine",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["machine": ["nodeId": peer.nodeID]]),
                clientRequestID: UUID().uuidString
            )
        }
    }

    public func checkNode(hubID: String, nodeID: String) async throws {
        let live = try await mobileLiveClient(client)
        _ = try await live.performCanonicalRPC(
            environmentID: hubID,
            method: "retry_machine",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["machine": ["nodeId": nodeID]]),
            clientRequestID: UUID().uuidString
        )
    }

    public func removeNode(hubID: String, nodeID: String) async throws {
        let live = try await mobileLiveClient(client)
        _ = try await live.performCanonicalRPC(
            environmentID: hubID,
            method: "forget_machine",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["machine": ["nodeId": nodeID]]),
            clientRequestID: UUID().uuidString
        )
    }

    public func dismissNotice(hubID: String, noticeID: String) async throws {
        let live = try await mobileLiveClient(client)
        _ = try await live.performCanonicalRPC(
            environmentID: hubID,
            method: "dismiss_dev_import_offer",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["offerId": noticeID]),
            clientRequestID: UUID().uuidString
        )
    }

    public func setChildOptIn(hubID: String, nodeID: String, enabled: Bool) async throws {
        let live = try await mobileLiveClient(client)
        _ = try await live.performCanonicalRPC(
            environmentID: hubID,
            method: "set_machine_enabled",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["machine": ["nodeId": nodeID], "enabled": enabled]),
            clientRequestID: UUID().uuidString
        )
    }

    public func triggerChildSetup(hubID: String, nodeID: String) async throws {
        try await checkNode(hubID: hubID, nodeID: nodeID)
    }
}
