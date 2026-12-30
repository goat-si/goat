import Foundation
import Observation

/// Machines list (SettingsEnvironmentsRouteScreen.tsx:60-411). Navigation leaves through onOpen.
/// The fleet pill calls onOpenFleet; that sheet belongs to the pairing lane.
@Observable
@MainActor
public final class SettingsMachinesViewModel {
    public private(set) var catalogReady = false
    public private(set) var routingSaveAlert: SettingsNotice?
    public private(set) var actionError: String?
    public private(set) var preferredHubID: String?
    public private(set) var activeStandbyHubID: String?
    public private(set) var hubFailedOver = false

    @ObservationIgnored private let client: any SettingsMachinesClienting
    @ObservationIgnored private let hostExecutionService: (any SettingsHostExecutionMachineServing)?
    @ObservationIgnored private let routingService: (any SettingsPullRequestRoutingServing)?
    @ObservationIgnored private let overridesStore: SettingsMachineDeviceOverridesStore
    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void
    /// The pairing lane's fleet sheet (RN FleetSwitcherSheet). Nil until it is mounted: the pill is then a summary.
    @ObservationIgnored private let onOpenFleet: (@MainActor () -> Void)?
    /// Selects a standby machine as the active machine on the client when switching off an offline Hub.
    @ObservationIgnored private let onSelectMachine: (@MainActor (String) async -> Void)?
    /// Whether a route's screen exists. Pairing opens Add Environment (another lane's screen); while it is not
    /// registered the pairing controls are hidden, never replaced by another screen.
    @ObservationIgnored private let canOpen: @MainActor (SettingsRouteName) -> Bool

    private var records: [SettingsMachineRecord] = []
    private var routingMachines: [SettingsPullRequestRoutingMachine] = []
    private var routingExpanded: Set<String> = []
    private var routingSaving = false
    private var executionSnapshot: SettingsHostExecutionSnapshot?
    private var executionFailure: String?
    private var executionSaving = false

    public init(
        client: any SettingsMachinesClienting,
        hostExecution: (any SettingsHostExecutionMachineServing)? = nil,
        pullRequestRouting: (any SettingsPullRequestRoutingServing)? = nil,
        overridesStore: SettingsMachineDeviceOverridesStore = .shared,
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in true },
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void,
        onOpenFleet: (@MainActor () -> Void)? = nil,
        onSelectMachine: (@MainActor (String) async -> Void)? = nil
    ) {
        self.client = client
        self.hostExecutionService = hostExecution
        self.routingService = pullRequestRouting
        self.overridesStore = overridesStore
        self.preferredHubID = overridesStore.selectedHubID
        self.onOpen = onOpen
        self.onOpenFleet = onOpenFleet
        self.onSelectMachine = onSelectMachine
        self.canOpen = canOpen
    }

    public func load() async {
        preferredHubID = overridesStore.selectedHubID
        do {
            records = try await client.loadMachines()
            catalogReady = true
            reconcileStandbyFailback()
        } catch {
            records = []
            catalogReady = false
            actionError = SettingsHostErrorText.message(error)
        }
        if let hostExecutionService {
            executionSnapshot = try? await hostExecutionService.load()
        }
        if let routingService {
            routingMachines = (try? await routingService.load()) ?? []
        }
    }

    private struct HostTopologyEntry: Equatable {
        let id: String
        let label: String
        let status: MachineConnectionStatus
        let routeKind: ConnectionRouteKind?
        let hostAddress: String
        let enabled: Bool
    }

    private static func topologySignature(_ machines: [SettingsMachineRecord]) -> [HostTopologyEntry] {
        machines.map {
            HostTopologyEntry(
                id: $0.id, label: $0.label, status: $0.status,
                routeKind: $0.routeKind, hostAddress: $0.hostAddress, enabled: $0.enabled
            )
        }
    }

    /// Passive workspace refresh that checks local snapshot topology first (zero network RPCs)
    /// and skips remote probes and execution/routing RPCs when host topology is unchanged.
    public func refreshMachinesIfChanged() async {
        preferredHubID = overridesStore.selectedHubID
        guard let localNext = try? await client.loadMachines(includeRemoteProbes: false) else { return }
        let changed = !catalogReady || Self.topologySignature(localNext) != Self.topologySignature(records)
        guard changed else { return }
        let previouslyOnline = Set(records.filter(\.isOnline).map(\.id))
        let priorComputerUseByID = Dictionary(records.compactMap { rec in
            rec.computerUse.map { (rec.id, $0) }
        }, uniquingKeysWith: { first, _ in first })
        let mergedLocal = localNext.map { rec -> SettingsMachineRecord in
            var copy = rec
            if copy.isOnline, copy.computerUse == nil {
                copy.computerUse = priorComputerUseByID[copy.id]
            }
            return copy
        }
        let anyBecameOnline = mergedLocal.contains { $0.isOnline && !previouslyOnline.contains($0.id) }
        records = mergedLocal
        catalogReady = true
        reconcileStandbyFailback()
        if anyBecameOnline, let probed = try? await client.loadMachines(includeRemoteProbes: true) {
            records = probed
            reconcileStandbyFailback()
        }
        if let hostExecutionService {
            executionSnapshot = try? await hostExecutionService.load()
        }
        if let routingService {
            routingMachines = (try? await routingService.load()) ?? []
        }
    }

    public func syncPreferredHubFromOverrides() {
        preferredHubID = overridesStore.selectedHubID
        if preferredHubID == activeStandbyHubID {
            hubFailedOver = false
            activeStandbyHubID = nil
        }
        reconcileStandbyFailback()
    }

    public var offlineHubRecoveryEnvironments: [OfflineHubBannerEnvironment] {
        records.map(OfflineHubBannerEnvironment.from)
    }

    public var resolvedPreferredHubID: String? {
        FleetModel.selectHubEnvironmentId(
            environments: offlineHubRecoveryEnvironments,
            storedHubId: preferredHubID
        )
    }

    public var offlineHubRecoveryState: OfflineHubRecoveryState {
        FleetModel.evaluateOfflineHubRecovery(
            catalogReady: catalogReady,
            environments: offlineHubRecoveryEnvironments,
            preferredHubId: resolvedPreferredHubID,
            activeHubId: activeStandbyHubID,
            failedOver: hubFailedOver
        )
    }

    public func switchToStandbyMachine(_ environmentID: String) {
        guard records.contains(where: { $0.id == environmentID && $0.enabled && $0.isOnline }) else { return }
        activeStandbyHubID = environmentID
        hubFailedOver = true
        if let onSelectMachine {
            Task { await onSelectMachine(environmentID) }
        }
    }

    public func promoteToHub(_ environmentID: String) {
        guard records.contains(where: { $0.id == environmentID }) else { return }
        overridesStore.setSelectedHubID(environmentID)
        preferredHubID = environmentID
        hubFailedOver = false
        activeStandbyHubID = nil
    }

    private func reconcileStandbyFailback() {
        if FleetModel.shouldFailbackToPreferredHub(
            preferredHubId: preferredHubID,
            environments: offlineHubRecoveryEnvironments,
            failedOver: hubFailedOver
        ) {
            hubFailedOver = false
            activeStandbyHubID = nil
        }
    }

    public var pairingEnabled: Bool { catalogReady }
    public var pairingLabel: String { records.isEmpty ? SettingsMachineCopy.pair : SettingsMachineCopy.change }

    public func localizedPairingLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        if records.isEmpty {
            return GoatL10n.sourceText("Pair a computer", locale: locale)
        }
        return MobileFeatureL10n.string(.machinesChangeMachine, locale: locale)
    }

    public func localizedRetryTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        MobileFeatureL10n.string(.actionTryAgain, locale: locale)
    }
    private var effectiveHubRecord: SettingsMachineRecord? {
        if let preferredHubID, let match = records.first(where: { $0.id == preferredHubID }) {
            return match
        }
        return records.first
    }

    public var pairingHubLabel: String? { effectiveHubRecord?.label }
    public var showsEmptyHeader: Bool { catalogReady && records.isEmpty }
    public var emptyTitle: String { SettingsMachineCopy.emptyTitle }
    public var emptyDetail: String { SettingsMachineCopy.emptyDetail }
    public var showsHubCard: Bool { records.count > 1 }
    public var hubLabel: String { effectiveHubRecord?.label ?? SettingsMachineCopy.noHub }
    public var hubCopy: String { SettingsMachineCopy.hubCopy }
    public var showsFleet: Bool { records.count > 1 }
    public var onlineSummary: String { GoatL10n.sourceText("\(onlineCount)/\(records.count) online") }
    public var fleetAccessibilityLabel: String { GoatL10n.sourceText("\(hubLabel), \(onlineCount) of \(records.count) online") }
    /// "Pair a computer" / "Change machine" and the header + (SettingsEnvironmentsRouteScreen.tsx).
    public var showsPairing: Bool { canOpen(.settingsEnvironmentNew) }
    /// Advanced holds only "Pair another computer", which also opens Add Environment.
    public var showsAdvanced: Bool { !records.isEmpty && canOpen(.settingsEnvironmentNew) }
    public var advancedTitle: String { SettingsMachineCopy.advanced }
    public var pairAnotherTitle: String { SettingsMachineCopy.pairAnother }
    public var retryTitle: String { SettingsMachineCopy.tryAgain }
    public var retryMachineID: String? { records.first { $0.status == .authExpired }?.id }

    public var rows: [SettingsMachineRowModel] {
        let hubID = effectiveHubRecord?.id
        let several = records.count >= 2
        return records.map { record in
            SettingsMachineRowModel(
                id: record.id,
                label: record.label,
                address: record.hostAddress,
                statusText: record.statusText,
                showsHubBadge: several && record.id == hubID,
                accessibilityLabel: GoatL10n.sourceText("Manage \(record.label)"),
                isConnected: record.isOnline
            )
        }
    }

    public var showsHostExecution: Bool { executionSnapshot != nil }
    public var hostExecution: SettingsHostExecutionPresentation? {
        guard let snapshot = executionSnapshot else { return nil }
        let selected = snapshot.selectedID
        return SettingsHostExecutionPresentation(
            title: SettingsMachineCopy.defaultComputer,
            updateMessage: snapshot.supportsChoice ? nil : GoatL10n.sourceText("Update \(snapshot.localName) to choose a default computer."),
            selectedID: selected,
            choices: snapshot.choices,
            showsReset: snapshot.supportsChoice && selected != SettingsMachineCopy.lastUsedID,
            resetTitle: SettingsMachineCopy.resetLastUsed,
            failureMessage: executionFailure,
            disabled: executionSaving || !snapshot.canWrite
        )
    }

    public var showsPullRequestRouting: Bool { !routingMachines.isEmpty }
    public var pullRequestRouting: SettingsPullRequestRoutingPresentation? {
        guard !routingMachines.isEmpty else { return nil }
        let rows = routingMachines.map { machine in
            SettingsPullRequestRoutingRow(
                id: machine.id,
                label: machine.label,
                subtitle: machine.subtitle,
                valueLabel: machine.permission.label,
                expanded: routingExpanded.contains(machine.id),
                accessibilityLabel: GoatL10n.sourceText("\(machine.label) pull request routing"),
                options: SettingsPullRequestRoutingPermission.allCases.map { permission in
                    SettingsPullRequestRoutingOption(
                        id: permission,
                        label: permission.label,
                        detail: permission.detail,
                        selected: permission == machine.permission,
                        enabled: machine.canSave && !routingSaving
                    )
                }
            )
        }
        return SettingsPullRequestRoutingPresentation(
            title: SettingsMachineCopy.routingTitle, rows: rows, footer: SettingsMachineCopy.routingFooter
        )
    }

    public func openPairing() {
        guard pairingEnabled else { return }
        if let hubID = effectiveHubRecord?.id {
            onOpen(SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "change-hub", "replaceEnvironmentId": hubID]))
        } else {
            onOpen(SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "hub"]))
        }
    }

    public func openAddAnother() {
        onOpen(SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "add-server"]))
    }

    public func openDetail(_ id: String) {
        onOpen(SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": id]))
    }

    /// Whether the pill opens the fleet sheet (SettingsEnvironmentsRouteScreen.tsx:242-247, 392-406).
    public var fleetOpens: Bool { onOpenFleet != nil }

    public func openFleet() { onOpenFleet?() }

    public func reconnect(_ id: String) async {
        do {
            let updated = try await client.reconnectMachine(id: id)
            if let index = records.firstIndex(where: { $0.id == id }) {
                records[index] = updated
            }
            reconcileStandbyFailback()
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }

    public func reconnectRetry() async {
        guard let id = retryMachineID else { return }
        await reconnect(id)
    }

    public func dismissRoutingAlert() { routingSaveAlert = nil }

    public func toggleRoutingExpanded(_ id: String) {
        if routingExpanded.contains(id) { routingExpanded.remove(id) } else { routingExpanded.insert(id) }
    }

    public func selectRouting(environmentID: String, permission: SettingsPullRequestRoutingPermission) async {
        guard let routingService, !routingSaving,
              let machine = routingMachines.first(where: { $0.id == environmentID }), machine.canSave else { return }
        routingSaving = true
        defer { routingSaving = false }
        do {
            try await routingService.save(environmentID: environmentID, permission: permission)
            routingSaveAlert = nil
            if let index = routingMachines.firstIndex(where: { $0.id == environmentID }) {
                routingMachines[index].permission = permission
            }
        } catch {
            routingSaveAlert = SettingsNotice(
                title: SettingsMachineCopy.routingSaveTitle, message: SettingsMachineCopy.routingSaveMessage
            )
        }
    }

    public func selectExecution(_ id: String) async { await saveExecution(id) }
    public func resetExecutionToLastUsed() async { await saveExecution(SettingsMachineCopy.lastUsedID) }

    private var onlineCount: Int { records.filter(\.isOnline).count }

    private func saveExecution(_ id: String) async {
        guard let hostExecutionService, var snapshot = executionSnapshot, snapshot.supportsChoice, snapshot.canWrite, !executionSaving else { return }
        executionSaving = true
        defer { executionSaving = false }
        do {
            let saved = try await hostExecutionService.save(machineID: id)
            if saved {
                snapshot.selectedID = id
                executionSnapshot = snapshot
                executionFailure = nil
            } else {
                executionFailure = SettingsMachineCopy.executionFailed
            }
        } catch {
            let hostMessage = SettingsHostErrorText.message(error)
            executionFailure = hostMessage == SettingsHostErrorText.genericFallback
                ? SettingsMachineCopy.executionFailed
                : hostMessage
        }
    }
}

enum SettingsHostErrorText {
    static var genericFallback: String { GoatL10n.sourceText("The action could not be completed. Try again.") }

    static func message(_ error: any Error) -> String {
        if case let .rpcFailure(message) = error as? GoatCoreError {
            let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return GoatCoreErrorText.shown(trimmed) }
        }
        let described = (error as? any LocalizedError)?.errorDescription?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let described, !described.isEmpty { return described }
        return genericFallback
    }
}
