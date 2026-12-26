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
    /// The Remove question on screen, naming its device.
    public private(set) var removeConfirm: SettingsConfirm?

    @ObservationIgnored private let service: any SettingsHubNodesServing
    @ObservationIgnored private let canOpen: @MainActor (SettingsRouteName) -> Bool
    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void
    @ObservationIgnored private var refreshGeneration: Int = 0
    @ObservationIgnored private var autoJoinMutationGenByHub: [String: Int] = [:]
    @ObservationIgnored private var pendingAutoJoinByHub: [String: (generation: Int, value: Bool, baseline: Bool)] = [:]
    @ObservationIgnored private var connectProxyMutationGenByHub: [String: Int] = [:]
    @ObservationIgnored private var pendingConnectProxyByHub: [String: (generation: Int, value: Bool, baseline: Bool)] = [:]
    @ObservationIgnored private var checkingAllHubs: Set<String> = []
    @ObservationIgnored private var busyNodeIDsByHub: [String: Set<String>] = [:]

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

    public var emptyOrDisconnectedMessage: String? { emptyOrDisconnectedMessage(locale: nil) }

    func emptyOrDisconnectedMessage(locale: Locale?) -> String? {
        guard let target = selectedTarget else {
            return targets.isEmpty
                ? GoatL10n.sourceText("Select a connected hub in Settings to see its devices.", locale: locale)
                : GoatL10n.sourceText("Choose a hub to see its devices.", locale: locale)
        }
        if !target.connected {
            return GoatL10n.sourceText("\(target.label) is disconnected. Connect it to see its devices.", locale: locale)
        }
        return nil
    }

    public func load() async {
        refreshGeneration &+= 1
        let generation = refreshGeneration
        loading = true
        actionError = nil
        defer {
            if refreshGeneration == generation {
                loading = false
            }
        }
        targets = await service.loadTargets()
        guard refreshGeneration == generation else { return }
        if selectedHubID == nil {
            selectedHubID = (targets.first(where: \.connected) ?? targets.first)?.id
        }
        await refreshSelectedHub()
    }

    public func selectHub(_ id: String) async {
        selectedHubID = id
        actionError = nil
        if snapshot?.hubID != id {
            snapshot = nil
        }
        syncHubBusyState()
        await refreshSelectedHub()
    }

    public func refreshSelectedHub() async {
        refreshGeneration &+= 1
        let generation = refreshGeneration
        syncHubBusyState()
        guard let target = selectedTarget, target.connected else {
            snapshot = nil
            loading = false
            return
        }
        loading = true
        actionError = nil
        defer {
            if refreshGeneration == generation {
                loading = false
            }
        }
        do {
            var loaded = try await service.loadSnapshot(hubID: target.id, hubLabel: target.label, hubConnected: target.connected)
            guard refreshGeneration == generation, selectedTarget?.id == target.id else { return }
            if let pending = pendingAutoJoinByHub[target.id] {
                loaded.autoJoinCloudMachines = pending.value
            }
            if let pending = pendingConnectProxyByHub[target.id] {
                loaded.connectProxyEnabled = pending.value
            }
            snapshot = loaded
        } catch is CancellationError {
            guard refreshGeneration == generation, selectedTarget?.id == target.id else { return }
            if snapshot == nil {
                actionError = GoatL10n.string(.errorRequestTimedOut)
            }
        } catch {
            guard refreshGeneration == generation, selectedTarget?.id == target.id else { return }
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func scanNewQR() {
        guard let target = selectedTarget, canScanNewQR else { return }
        onOpen(SettingsRouteRequest(.settingsEnvironmentNew, params: ["routeFor": target.id, "preferRoute": "true"]))
    }

    public func setAutoJoinCloudMachines(_ enabled: Bool) async {
        guard let hubID = snapshot?.hubID else { return }
        let baseline = pendingAutoJoinByHub[hubID]?.baseline ?? (snapshot?.autoJoinCloudMachines ?? !enabled)
        let gen = (autoJoinMutationGenByHub[hubID] ?? 0) &+ 1
        autoJoinMutationGenByHub[hubID] = gen
        pendingAutoJoinByHub[hubID] = (gen, enabled, baseline)
        actionError = nil
        snapshot?.autoJoinCloudMachines = enabled
        do {
            try await service.setAutoJoinCloudMachines(hubID: hubID, enabled: enabled)
            if pendingAutoJoinByHub[hubID]?.generation == gen {
                pendingAutoJoinByHub.removeValue(forKey: hubID)
            } else if var current = pendingAutoJoinByHub[hubID] {
                current.baseline = enabled
                pendingAutoJoinByHub[hubID] = current
            }
        } catch {
            guard let pending = pendingAutoJoinByHub[hubID], pending.generation == gen else { return }
            pendingAutoJoinByHub.removeValue(forKey: hubID)
            if snapshot?.hubID == hubID {
                snapshot?.autoJoinCloudMachines = pending.baseline
            }
            if selectedTarget?.id == hubID {
                actionError = SettingsHostErrorText.message(error)
            }
        }
    }

    public func setAttachDisposableMachines(_ enabled: Bool) async {
        guard let hubID = snapshot?.hubID else { return }
        actionError = nil
        do {
            try await service.setAttachDisposableMachines(hubID: hubID, enabled: enabled)
            if selectedTarget?.id == hubID {
                await refreshSelectedHub()
            }
        } catch {
            if selectedTarget?.id == hubID {
                actionError = SettingsHostErrorText.message(error)
            }
        }
    }

    public func refreshDisposableMachines() async {
        guard let hubID = snapshot?.hubID else { return }
        actionError = nil
        do {
            try await service.refreshDisposableMachines(hubID: hubID)
            if selectedTarget?.id == hubID {
                await refreshSelectedHub()
            }
        } catch {
            if selectedTarget?.id == hubID {
                actionError = SettingsHostErrorText.message(error)
            }
        }
    }

    public func setConnectProxy(_ enabled: Bool) async {
        guard let hubID = snapshot?.hubID else { return }
        let baseline = pendingConnectProxyByHub[hubID]?.baseline ?? (snapshot?.connectProxyEnabled ?? !enabled)
        let gen = (connectProxyMutationGenByHub[hubID] ?? 0) &+ 1
        connectProxyMutationGenByHub[hubID] = gen
        pendingConnectProxyByHub[hubID] = (gen, enabled, baseline)
        actionError = nil
        snapshot?.connectProxyEnabled = enabled
        do {
            try await service.setConnectProxy(hubID: hubID, enabled: enabled)
            if pendingConnectProxyByHub[hubID]?.generation == gen {
                pendingConnectProxyByHub.removeValue(forKey: hubID)
            } else if var current = pendingConnectProxyByHub[hubID] {
                current.baseline = enabled
                pendingConnectProxyByHub[hubID] = current
            }
        } catch {
            guard let pending = pendingConnectProxyByHub[hubID], pending.generation == gen else { return }
            pendingConnectProxyByHub.removeValue(forKey: hubID)
            if snapshot?.hubID == hubID {
                snapshot?.connectProxyEnabled = pending.baseline
            }
            if selectedTarget?.id == hubID {
                actionError = SettingsHostErrorText.message(error)
            }
        }
    }

    public func checkAll() async {
        guard let hubID = snapshot?.hubID, !checkingAllHubs.contains(hubID) else { return }
        checkingAllHubs.insert(hubID)
        syncHubBusyState()
        actionError = nil
        defer {
            checkingAllHubs.remove(hubID)
            syncHubBusyState()
        }
        do {
            try await service.checkAll(hubID: hubID)
            if selectedTarget?.id == hubID {
                await refreshSelectedHub()
            }
        } catch {
            if selectedTarget?.id == hubID {
                actionError = SettingsHostErrorText.message(error)
            }
        }
    }

    public func checkNode(_ nodeID: String) async {
        guard let hubID = snapshot?.hubID, !(busyNodeIDsByHub[hubID]?.contains(nodeID) ?? false) else { return }
        markNodeBusy(nodeID, hubID: hubID, busy: true)
        actionError = nil
        defer { markNodeBusy(nodeID, hubID: hubID, busy: false) }
        do {
            try await service.checkNode(hubID: hubID, nodeID: nodeID)
            if selectedTarget?.id == hubID {
                await refreshSelectedHub()
            }
        } catch {
            if selectedTarget?.id == hubID {
                actionError = SettingsHostErrorText.message(error)
            }
        }
    }

    /// Remove asks first; the device leaves the hub only after Remove in the question.
    public func requestRemoveNode(_ nodeID: String, locale: Locale? = nil) {
        guard let node = snapshot?.nodes.first(where: { $0.id == nodeID }), node.removable else { return }
        removeConfirm = SettingsConfirm(
            title: GoatL10n.sourceText("Remove \(node.label)?", locale: locale),
            message: GoatL10n.sourceText("It is removed from this hub. You can add it again later.", locale: locale),
            confirmTitle: GoatL10n.sourceText("Remove", locale: locale),
            cancelTitle: GoatL10n.sourceText("Cancel", locale: locale),
            isDestructive: true,
            targetID: nodeID
        )
    }

    public func cancelRemoveNode() { removeConfirm = nil }

    /// Takes the question the alert showed: closing the alert clears the shown one first.
    public func confirmRemoveNode(_ prompt: SettingsConfirm) async {
        removeConfirm = nil
        guard let nodeID = prompt.targetID else { return }
        await removeNode(nodeID)
    }

    public func removeNode(_ nodeID: String) async {
        guard let hubID = snapshot?.hubID, !(busyNodeIDsByHub[hubID]?.contains(nodeID) ?? false) else { return }
        markNodeBusy(nodeID, hubID: hubID, busy: true)
        actionError = nil
        defer { markNodeBusy(nodeID, hubID: hubID, busy: false) }
        do {
            try await service.removeNode(hubID: hubID, nodeID: nodeID)
            if snapshot?.hubID == hubID {
                snapshot?.nodes.removeAll { $0.id == nodeID }
            }
        } catch {
            if selectedTarget?.id == hubID {
                actionError = SettingsHostErrorText.message(error)
            }
        }
    }

    public func dismissNotice(_ noticeID: String) async {
        guard let hubID = snapshot?.hubID else { return }
        let removedIndex = snapshot?.importNotices.firstIndex(where: { $0.id == noticeID })
        let removedNotice = removedIndex.flatMap { snapshot?.importNotices[$0] }
        snapshot?.importNotices.removeAll { $0.id == noticeID }
        do {
            try await service.dismissNotice(hubID: hubID, noticeID: noticeID)
        } catch {
            if let removedNotice, snapshot?.hubID == hubID,
               snapshot?.importNotices.contains(where: { $0.id == removedNotice.id }) == false {
                let insertAt = min(removedIndex ?? 0, snapshot?.importNotices.count ?? 0)
                snapshot?.importNotices.insert(removedNotice, at: insertAt)
            }
            if selectedTarget?.id == hubID {
                actionError = SettingsHostErrorText.message(error)
            }
        }
    }

    public func setChildOptIn(nodeID: String, enabled: Bool) async {
        guard let hubID = snapshot?.hubID else { return }
        actionError = nil
        do {
            try await service.setChildOptIn(hubID: hubID, nodeID: nodeID, enabled: enabled)
            if selectedTarget?.id == hubID {
                await refreshSelectedHub()
            }
        } catch {
            if selectedTarget?.id == hubID {
                actionError = SettingsHostErrorText.message(error)
            }
        }
    }

    public func triggerChildSetup(nodeID: String) async {
        guard let hubID = snapshot?.hubID, !(busyNodeIDsByHub[hubID]?.contains(nodeID) ?? false) else { return }
        markNodeBusy(nodeID, hubID: hubID, busy: true)
        actionError = nil
        defer { markNodeBusy(nodeID, hubID: hubID, busy: false) }
        do {
            try await service.triggerChildSetup(hubID: hubID, nodeID: nodeID)
            if selectedTarget?.id == hubID {
                await refreshSelectedHub()
            }
        } catch {
            if selectedTarget?.id == hubID {
                actionError = SettingsHostErrorText.message(error)
            }
        }
    }

    private func markNodeBusy(_ nodeID: String, hubID: String, busy: Bool) {
        if busy {
            busyNodeIDsByHub[hubID, default: []].insert(nodeID)
        } else {
            busyNodeIDsByHub[hubID]?.remove(nodeID)
            if busyNodeIDsByHub[hubID]?.isEmpty == true {
                busyNodeIDsByHub.removeValue(forKey: hubID)
            }
        }
        syncHubBusyState()
    }

    private func syncHubBusyState() {
        let activeHubID = selectedTarget?.id
        checkingAll = activeHubID.map { checkingAllHubs.contains($0) } ?? false
        busyNodeIDs = activeHubID.flatMap { busyNodeIDsByHub[$0] } ?? []
    }
}
