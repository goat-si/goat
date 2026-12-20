import Foundation
import Observation

/// ViewModel for Settings > Hub devices (RN SettingsHubNodesRouteScreen.tsx:1-570).
@Observable
@MainActor
public final class SettingsHubNodesViewModel {
    public private(set) var targets: [SettingsHubTarget] = []
    public private(set) var selectedHubID: String?
    public private(set) var snapshot: SettingsHubNodesSnapshot?
    public private(set) var loading = false
    public private(set) var checkingAll = false
    public private(set) var busyNodeIDs: Set<String> = []
    public private(set) var actionError: String?

    @ObservationIgnored private let service: any SettingsHubNodesServing
    @ObservationIgnored private let canOpen: @MainActor (SettingsRouteName) -> Bool
    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void

    public init(
        service: any SettingsHubNodesServing,
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in false },
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.service = service
        self.canOpen = canOpen
        self.onOpen = onOpen
    }

    public var selectedTarget: SettingsHubTarget? {
        if let selectedHubID, let match = targets.first(where: { $0.id == selectedHubID }) {
            return match
        }
        return targets.first(where: \.connected) ?? targets.first
    }

    public var showsHubChooser: Bool { targets.count > 1 }
    public var canScanNewQR: Bool { canOpen(.settingsEnvironmentNew) }

    public var emptyOrDisconnectedMessage: String? {
        guard let target = selectedTarget else {
            return targets.isEmpty
                ? "Select a connected hub in Settings to see its devices."
                : "Choose a hub to see its devices."
        }
        if !target.connected {
            return "\(target.label) is disconnected. Connect it to see its devices."
        }
        return nil
    }

    public func load() async {
        loading = true
        actionError = nil
        targets = await service.loadTargets()
        if selectedHubID == nil {
            selectedHubID = (targets.first(where: \.connected) ?? targets.first)?.id
        }
        await refreshSelectedHub()
        loading = false
    }

    public func selectHub(_ id: String) async {
        selectedHubID = id
        await refreshSelectedHub()
    }

    public func refreshSelectedHub() async {
        guard let target = selectedTarget else {
            snapshot = nil
            return
        }
        guard target.connected else {
            snapshot = nil
            return
        }
        loading = true
        actionError = nil
        do {
            let loaded = try await service.loadSnapshot(hubID: target.id, hubLabel: target.label, hubConnected: target.connected)
            guard selectedTarget?.id == target.id else { return }
            snapshot = loaded
        } catch {
            guard selectedTarget?.id == target.id else { return }
            actionError = SettingsHostErrorText.message(error)
        }
        loading = false
    }

    public func scanNewQR() {
        guard let target = selectedTarget, canScanNewQR else { return }
        onOpen(SettingsRouteRequest(.settingsEnvironmentNew, params: ["routeFor": target.id, "preferRoute": "true"]))
    }

    public func setAutoJoinCloudMachines(_ enabled: Bool) async {
        guard let hubID = snapshot?.hubID else { return }
        snapshot?.autoJoinCloudMachines = enabled
        do {
            try await service.setAutoJoinCloudMachines(hubID: hubID, enabled: enabled)
        } catch {
            snapshot?.autoJoinCloudMachines = !enabled
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func setAttachDisposableMachines(_ enabled: Bool) async {
        guard let hubID = snapshot?.hubID else { return }
        do {
            try await service.setAttachDisposableMachines(hubID: hubID, enabled: enabled)
            await refreshSelectedHub()
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func refreshDisposableMachines() async {
        guard let hubID = snapshot?.hubID else { return }
        do {
            try await service.refreshDisposableMachines(hubID: hubID)
            await refreshSelectedHub()
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func setConnectProxy(_ enabled: Bool) async {
        guard let hubID = snapshot?.hubID else { return }
        snapshot?.connectProxyEnabled = enabled
        do {
            try await service.setConnectProxy(hubID: hubID, enabled: enabled)
        } catch {
            snapshot?.connectProxyEnabled = !enabled
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func checkAll() async {
        guard let hubID = snapshot?.hubID, !checkingAll else { return }
        checkingAll = true
        defer { checkingAll = false }
        do {
            try await service.checkAll(hubID: hubID)
            await refreshSelectedHub()
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func checkNode(_ nodeID: String) async {
        guard let hubID = snapshot?.hubID, !busyNodeIDs.contains(nodeID) else { return }
        busyNodeIDs.insert(nodeID)
        defer { busyNodeIDs.remove(nodeID) }
        do {
            try await service.checkNode(hubID: hubID, nodeID: nodeID)
            await refreshSelectedHub()
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func removeNode(_ nodeID: String) async {
        guard let hubID = snapshot?.hubID, !busyNodeIDs.contains(nodeID) else { return }
        busyNodeIDs.insert(nodeID)
        defer { busyNodeIDs.remove(nodeID) }
        do {
            try await service.removeNode(hubID: hubID, nodeID: nodeID)
            snapshot?.nodes.removeAll { $0.id == nodeID }
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func dismissNotice(_ noticeID: String) async {
        guard let hubID = snapshot?.hubID else { return }
        snapshot?.importNotices.removeAll { $0.id == noticeID }
        try? await service.dismissNotice(hubID: hubID, noticeID: noticeID)
    }

    public func setChildOptIn(nodeID: String, enabled: Bool) async {
        guard let hubID = snapshot?.hubID else { return }
        do {
            try await service.setChildOptIn(hubID: hubID, nodeID: nodeID, enabled: enabled)
            await refreshSelectedHub()
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func triggerChildSetup(nodeID: String) async {
        guard let hubID = snapshot?.hubID else { return }
        busyNodeIDs.insert(nodeID)
        defer { busyNodeIDs.remove(nodeID) }
        do {
            try await service.triggerChildSetup(hubID: hubID, nodeID: nodeID)
            await refreshSelectedHub()
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }
}
