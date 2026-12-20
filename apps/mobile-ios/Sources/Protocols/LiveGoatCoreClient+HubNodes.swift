import Foundation

/// Live Hub Nodes service backed by `LiveGoatCoreClient`'s `subscribe_fleet` projection and
/// canonical fleet RPCs (`fleet_routing`, `retry_machine`, `forget_machine`, `set_machine_enabled`,
/// `opencodex_sync`, `dismiss_dev_import_offer`), replacing the hardcoded `DefaultSettingsHubNodesService` stub.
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
        // `forget_machine` is `LocalUiOnly` on paired phone sockets (`crates/goat2-host-ws/src/ws/phone_policy.rs:758`),
        // so phone snapshots surface non-removable note honestly.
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
                removable: false,
                nonRemovableNote: peer.isHub ? "Hub computer" : "Manage hub devices from GOAT on desktop or web."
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
        _ = hubID
        // `opencodex_sync` is `LocalUiOnly` on paired phone sockets (`phone_policy.rs:831`).
        throw GoatCoreError.rpcFailure(message: "Refreshing disposable machines is only available from GOAT on desktop or web.")
    }

    public func setConnectProxy(hubID: String, enabled: Bool) async throws {
        _ = (hubID, enabled)
        // `fleet_routing` is `LocalUiOnly` on paired phone sockets (`phone_policy.rs:94`).
        throw GoatCoreError.rpcFailure(message: "Hub proxy routing settings can only be changed from GOAT on desktop or web.")
    }

    public func checkAll(hubID: String) async throws {
        _ = hubID
        // `retry_machine` is `LocalUiOnly` on paired phone sockets (`phone_policy.rs:704`).
        throw GoatCoreError.rpcFailure(message: "Checking hub devices is only available from GOAT on desktop or web.")
    }

    public func checkNode(hubID: String, nodeID: String) async throws {
        _ = (hubID, nodeID)
        // `retry_machine` is `LocalUiOnly` on paired phone sockets (`phone_policy.rs:704`).
        throw GoatCoreError.rpcFailure(message: "Checking hub devices is only available from GOAT on desktop or web.")
    }

    public func removeNode(hubID: String, nodeID: String) async throws {
        _ = (hubID, nodeID)
        // `forget_machine` is `LocalUiOnly` on paired phone sockets (`phone_policy.rs:758`).
        throw GoatCoreError.rpcFailure(message: "Removing hub devices is only available from GOAT on desktop or web.")
    }

    public func dismissNotice(hubID: String, noticeID: String) async throws {
        _ = noticeID
        let live = try await mobileLiveClient(client)
        // `ClientFrame::DismissDevImportOffer` takes NO parameters beyond `reqId`/`clientRequestId` (`deny_unknown_fields`).
        _ = try await live.performCanonicalRPC(
            environmentID: hubID,
            method: "dismiss_dev_import_offer",
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString
        )
    }

    public func setChildOptIn(hubID: String, nodeID: String, enabled: Bool) async throws {
        _ = (hubID, nodeID, enabled)
        // `set_machine_enabled` is `LocalUiOnly` on paired phone sockets (`phone_policy.rs:703`).
        throw GoatCoreError.rpcFailure(message: "Enabling or disabling hub devices is only available from GOAT on desktop or web.")
    }

    public func triggerChildSetup(hubID: String, nodeID: String) async throws {
        try await checkNode(hubID: hubID, nodeID: nodeID)
    }
}
