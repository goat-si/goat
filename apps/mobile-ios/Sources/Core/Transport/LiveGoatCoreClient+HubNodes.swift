import Foundation

/// Live Hub Nodes service backed by `LiveGoatCoreClient`'s `subscribe_fleet` projection,
/// R-17D `SupervisorHandle` Hub failover state, and canonical `dismiss_dev_import_offer` RPC.
/// Hub-admin mutations that remain `LocalUiOnly` in `crates/goat2-host-ws/src/ws/phone_policy.rs`
/// fail closed with an explicit desktop/web refusal instead of faking local persistence or no-oping.
@MainActor
public final class LiveSettingsHubNodesService: SettingsHubNodesServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]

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
                hubID: hubID, hubLabel: hubLabel, hubConnected: hubConnected,
                accessNotice: hubConnected ? nil : .hubOff,
                autoJoinCloudMachines: false,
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
                ? GoatL10n.sourceText("Active standby hub")
                : (peer.isHub ? GoatL10n.sourceText("Hub computer") : GoatL10n.sourceText("Manage hub devices from GOAT on desktop or web."))
            return SettingsHubNodeRow(
                id: peer.nodeID, label: peer.name, transportSummary: peer.transportSummary,
                routesSummary: peer.routesSummary, status: peer.isOnline ? GoatL10n.sourceText("Online") : GoatL10n.sourceText("Offline"),
                isOnline: peer.isOnline, lastSeenText: peer.lastSeenText, classBadges: peer.classBadges,
                facts: peer.facts, missingCLIs: peer.missingCLIs, childOptIn: peer.childOptIn,
                removable: false, nonRemovableNote: note
            )
        }
        let hasHubScope = refreshed.scopes.map { $0.contains("hub:manage") || $0.contains("fleet:read") || $0.contains("orchestration:read") } ?? true
        return SettingsHubNodesSnapshot(
            hubID: hubID, hubLabel: hubLabel, hubConnected: hubConnected,
            accessNotice: !hubConnected ? nil : (hasHubScope ? nil : .noAccess),
            autoJoinCloudMachines: false,
            disposable: .unsupported, connectProxyEnabled: nil, supportsDeviceList: true,
            errorText: nil, relayWarning: nil, openCodexLinkError: nil, importNotices: [], nodes: rows
        )
    }

    /// Phone-socket `LocalUiOnly` operations (`crates/goat2-host-ws/src/ws/phone_policy.rs`) refuse honestly.
    private func localOnlyRefusal(_ message: GoatL10nSourceText) -> GoatCoreError {
        .rpcFailure(message: GoatL10n.sourceText(message))
    }

    public func setAutoJoinCloudMachines(hubID: String, enabled: Bool) async throws {
        _ = (hubID, enabled)
        throw localOnlyRefusal("Changing automatic cloud machine join is only available from GOAT on desktop or web.")
    }

    public func setAttachDisposableMachines(hubID: String, enabled: Bool) async throws {
        _ = (hubID, enabled)
        throw localOnlyRefusal("Attaching disposable machines is only available from GOAT on desktop or web.")
    }

    public func refreshDisposableMachines(hubID: String) async throws { throw localOnlyRefusal("Refreshing disposable machines is only available from GOAT on desktop or web.") }
    public func setConnectProxy(hubID: String, enabled: Bool) async throws {
        throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Hub proxy routing settings can only be changed from GOAT on desktop or web."))
    }
    public func checkAll(hubID: String) async throws { throw localOnlyRefusal("Checking hub devices is only available from GOAT on desktop or web.") }
    public func checkNode(hubID: String, nodeID: String) async throws { throw localOnlyRefusal("Checking hub devices is only available from GOAT on desktop or web.") }
    public func removeNode(hubID: String, nodeID: String) async throws { throw localOnlyRefusal("Removing hub devices is only available from GOAT on desktop or web.") }
    public func setChildOptIn(hubID: String, nodeID: String, enabled: Bool) async throws { throw localOnlyRefusal("Enabling or disabling hub devices is only available from GOAT on desktop or web.") }
    public func triggerChildSetup(hubID: String, nodeID: String) async throws { try await checkNode(hubID: hubID, nodeID: nodeID) }

    public func dismissNotice(hubID: String, noticeID: String) async throws {
        let live = try await mobileLiveClient(client)
        _ = try await live.performCanonicalRPC(environmentID: hubID, method: "dismiss_dev_import_offer", paramsJSON: "{}", clientRequestID: UUID().uuidString)
    }
}
