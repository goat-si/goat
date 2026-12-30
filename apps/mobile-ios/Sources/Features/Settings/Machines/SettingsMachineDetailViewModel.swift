import Foundation
import Observation

/// Environment detail (SettingsEnvironmentDetailRouteScreen.tsx:68-400).
/// Direct connection, Computer Use, Memory, and Hub role sections render when their host data/handlers are present.
@Observable
@MainActor
public final class SettingsMachineDetailViewModel {
    public let environmentID: String
    public private(set) var connectionExpanded = false
    public private(set) var removePrompt: SettingsMachineRemovePrompt?
    public private(set) var setAsHubPrompt: SettingsNotice?
    public private(set) var actionError: String?
    public private(set) var notice: String?
    public private(set) var tryingDirect = false
    public var directAddressInput = ""
    public private(set) var directAddressError: String?
    public private(set) var userAddedDirectAddresses: [SettingsDirectAddressEntry] = []
    public private(set) var isEnabledOverride: Bool?
    public private(set) var customHubID: String?
    public private(set) var isCheckingForUpdates = false
    /// The last update check's result or failure.
    public private(set) var updateCheckText: String?
    public private(set) var isRefreshingProviders = false
    public private(set) var providersRefreshError: String?

    @ObservationIgnored private let client: any SettingsMachinesClienting
    @ObservationIgnored private let canOpen: @MainActor (SettingsRouteName) -> Bool
    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void
    @ObservationIgnored private let providerClient: (any GoatCoreClientProtocol)?
    @ObservationIgnored private let scope: SettingsScopeStore?
    @ObservationIgnored private let scopeMachines: @MainActor () -> [SettingsMachineRecord]
    @ObservationIgnored private var loadGeneration = 0
    private var providerEnvironment: SettingsProviderEnvironment?
    @ObservationIgnored private let onRemoved: @MainActor (String) -> Void
    @ObservationIgnored private let onSetAsHub: (@MainActor (String) async throws -> Void)?
    @ObservationIgnored private let memoryReachable: Bool
    @ObservationIgnored private let overridesStore: SettingsMachineDeviceOverridesStore?
    @ObservationIgnored private let versionService: (any SettingsMachineVersionReading)?
    @ObservationIgnored private let dependentLabelsProvider: ((String) -> [String])?
    public let skillsModel: SettingsSkillsModel?
    private var loaded = false
    private var records: [SettingsMachineRecord] = []

    public init(
        environmentID: String,
        client: any SettingsMachinesClienting,
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in false },
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void = { _ in },
        onRemoved: @escaping @MainActor (String) -> Void = { DevicePullRequestRoutingStore.forget(environmentID: $0) },
        onSetAsHub: (@MainActor (String) async throws -> Void)? = nil,
        memoryReachable: Bool = false,
        providerClient: (any GoatCoreClientProtocol)? = nil,
        scope: SettingsScopeStore? = nil,
        scopeMachines: @escaping @MainActor () -> [SettingsMachineRecord] = { [] },
        overridesStore: SettingsMachineDeviceOverridesStore? = nil,
        skillsService: (any SettingsSkillsServing)? = nil,
        versionService: (any SettingsMachineVersionReading)? = nil,
        dependentLabelsProvider: ((String) -> [String])? = nil
    ) {
        self.environmentID = environmentID
        self.client = client
        self.canOpen = canOpen
        self.onOpen = onOpen
        self.onRemoved = onRemoved
        self.onSetAsHub = onSetAsHub
        self.memoryReachable = memoryReachable
        self.providerClient = providerClient
        self.versionService = versionService ?? providerClient.map(LiveSettingsMachineVersion.init)
        self.dependentLabelsProvider = dependentLabelsProvider
        self.scope = scope
        self.scopeMachines = scopeMachines
        self.overridesStore = overridesStore
        let machineLabel = scopeMachines().first(where: { $0.id == environmentID })?.label ?? environmentID
        self.skillsModel = skillsService.map {
            SettingsSkillsModel(environmentID: environmentID, environmentLabel: machineLabel, service: $0)
        }
        if let overridesStore {
            self.isEnabledOverride = overridesStore.isEnabled(environmentID: environmentID)
            self.userAddedDirectAddresses = overridesStore.directAddresses(for: environmentID)
            self.customHubID = overridesStore.selectedHubID
        }
    }

    var providerConnected: Bool {
        providerClient?.canLoadProviderAccounts == true && canOpen(.settingsProviderAccounts)
            && scopeMachines().contains { $0.id == environmentID && $0.isOnline }
    }

    public func syncOverridesFromStore() {
        guard let overridesStore else { return }
        isEnabledOverride = overridesStore.isEnabled(environmentID: environmentID)
        userAddedDirectAddresses = overridesStore.directAddresses(for: environmentID)
        customHubID = overridesStore.selectedHubID
    }

    private struct DetailHostSignature: Equatable {
        let id: String
        let label: String
        let status: MachineConnectionStatus
        let routeKind: ConnectionRouteKind?
        let hostAddress: String
        let enabled: Bool
        let activePathLabel: String?
        let canTryDirect: Bool?
        let zeroDirectExplanation: String?
        let directAddresses: [String]
    }

    private static func detailSignature(_ machines: [SettingsMachineRecord]) -> [DetailHostSignature] {
        machines.map {
            DetailHostSignature(
                id: $0.id, label: $0.label, status: $0.status,
                routeKind: $0.routeKind, hostAddress: $0.hostAddress, enabled: $0.enabled,
                activePathLabel: $0.directConnection?.activePathLabel,
                canTryDirect: $0.directConnection?.canTryDirect,
                zeroDirectExplanation: $0.directConnection?.zeroDirectExplanation,
                directAddresses: $0.directConnection?.directAddresses.map(\.address) ?? []
            )
        }
    }

    /// Passive workspace refresh that checks local snapshot state first (zero network RPCs),
    /// preserves `loadGeneration`, `providerEnvironment`, and cached `computerUse` (no provider
    /// flicker and never kills `observeProviders()`), and only runs remote probes on offline -> online.
    public func refreshHostStateIfChanged() async {
        syncOverridesFromStore()
        guard let localNext = try? await client.loadMachines(includeRemoteProbes: false) else { return }
        guard !loaded || Self.detailSignature(localNext) != Self.detailSignature(records) else { return }
        let wasOnline = machine?.isOnline == true
        let generation = loadGeneration
        let priorComputerUseByID = Dictionary(records.compactMap { rec in
            rec.computerUse.map { (rec.id, $0) }
        }, uniquingKeysWith: { first, _ in first })
        records = localNext.map { rec -> SettingsMachineRecord in
            var copy = rec
            if copy.isOnline, copy.computerUse == nil {
                copy.computerUse = priorComputerUseByID[copy.id]
            }
            return copy
        }
        loaded = true
        if let label = records.first(where: { $0.id == environmentID })?.label {
            skillsModel?.updateEnvironmentLabel(label)
        }
        let nowOnline = machine?.isOnline == true
        if !wasOnline && nowOnline {
            async let probed: Void = refreshRemoteProbes(generation)
            async let version: Void = loadGoatVersion(generation)
            async let cloud: Void = loadCloudAgents()
            await loadProviders(generation)
            await probed
            await version
            await cloud
        }
    }

    private func refreshRemoteProbes(_ generation: Int) async {
        guard let probedRecords = try? await client.loadMachines(includeRemoteProbes: true) else { return }
        guard generation == loadGeneration, !Task.isCancelled else { return }
        records = probedRecords
    }

    public func load() async {
        loadGeneration += 1
        let generation = loadGeneration
        syncOverridesFromStore()
        providerEnvironment = nil
        actionError = nil
        do {
            let machines = try await client.loadMachines()
            guard generation == loadGeneration, !Task.isCancelled else { return }
            records = machines
            loaded = true
            if let label = machines.first(where: { $0.id == environmentID })?.label {
                skillsModel?.updateEnvironmentLabel(label)
            }
        } catch {
            guard generation == loadGeneration, !Task.isCancelled else { return }
            records = []
            loaded = false
            actionError = SettingsHostErrorText.message(error)
            return
        }
        async let version: Void = loadGoatVersion(generation)
        async let cloud: Void = loadCloudAgents()
        await loadProviders(generation)
        await version
        await cloud
    }

    /// Again whenever the machine's status says something else.
    func loadCloudAgents() async {
        let generation = loadGeneration
        let runs = await cloudAgentsClient?.runsCloudAgents(environmentID: environmentID) ?? false
        guard generation == loadGeneration, !Task.isCancelled else { return }
        runsCloudAgents = runs
    }

    /// Without an answer the row stays out.
    private func loadGoatVersion(_ generation: Int) async {
        guard isMachineOnline, showsDirectConnection, let versionService else { return }
        let version = try? await versionService.goatVersion(environmentID: environmentID)
        guard generation == loadGeneration, !Task.isCancelled else { return }
        loadedVersion = version
    }

    private func loadProviders(_ generation: Int) async {
        guard machine?.isOnline == true, providerConnected, let providerClient else { return }
        do {
            let environment = try await providerClient.loadProviderAccounts(environmentID: environmentID)
            guard generation == loadGeneration, !Task.isCancelled, providerConnected else { return }
            if environment.id == environmentID { providerEnvironment = environment }
        } catch {
            guard generation == loadGeneration, !Task.isCancelled else { return }
            actionError = SettingsHostErrorText.message(error)
        }
    }

    func observeProviders() async {
        guard machine?.isOnline == true, providerConnected, let providerClient else { return }
        let generation = loadGeneration
        do {
            let updates = try await providerClient.subscribeProviderAccounts(environmentID: environmentID)
            for try await environment in updates {
                guard generation == loadGeneration, !Task.isCancelled, providerConnected else { return }
                providerEnvironment = environment.id == environmentID ? environment : nil
                actionError = nil
            }
        } catch {
            guard generation == loadGeneration, !Task.isCancelled else { return }
            providerEnvironment = nil
            actionError = SettingsHostErrorText.message(error)
        }
    }

    private var machine: SettingsMachineRecord? { records.first { $0.id == environmentID } }

    public var isMissing: Bool { loaded && machine == nil }
    public var missingCopy: String { SettingsMachineCopy.missing }
    public var title: String { machine?.label ?? SettingsRouteName.settingsEnvironmentDetail.title }
    private var loadedVersion: String?
    /// Only a paired computer answers this phone about itself.
    public var goatVersion: String? { isMachineOnline && showsDirectConnection ? loadedVersion : nil }
    public var showsGoatVersion: Bool { goatVersion != nil }

    private var worktreeClient: (any GoatWorktreeInventoryClientProtocol)? { providerClient as? any GoatWorktreeInventoryClientProtocol }
    public var showsWorktrees: Bool { isMachineOnline && showsDirectConnection && worktreeClient != nil }

    private var runsCloudAgents = false
    private var cloudAgentsClient: (any GoatCloudAgentsClientProtocol)? { providerClient as? any GoatCloudAgentsClientProtocol }
    /// Only a machine this phone reaches itself answers, and only with a provider that works.
    var showsCloudAgents: Bool { isMachineOnline && showsDirectConnection && runsCloudAgents }

    func makeCloudAgents() -> CloudAgentsModel? {
        guard showsCloudAgents, let cloudAgentsClient else { return nil }
        return CloudAgentsModel(environmentID: environmentID, client: cloudAgentsClient)
    }

    /// Every worktree of this computer (DevTools/Worktrees).
    public func makeWorktreeInventory() -> WorktreeInventoryViewModel? {
        guard showsWorktrees, let worktreeClient else { return nil }
        return WorktreeInventoryViewModel(
            client: worktreeClient, environmentID: environmentID, removalClient: providerClient as? any GoatWorktreeRemovalClientProtocol
        )
    }
    public var showsProviders: Bool { !providerSignInActions.isEmpty }
    public var showsProviderSection: Bool { showsProviders || !providerStatusRows.isEmpty }
    /// The host refuses this through a relay, and only a paired machine has direct-connection details.
    public var canRefreshProviders: Bool { isMachineOnline && showsDirectConnection && providerConnected }

    /// The new state arrives on the provider subscription (observeProviders).
    public func refreshProviders() async {
        guard canRefreshProviders, !isRefreshingProviders, let providerClient else { return }
        isRefreshingProviders = true
        providersRefreshError = nil
        defer { isRefreshingProviders = false }
        do {
            let target: any SettingsProvidersRefreshing
            if let direct = providerClient as? any SettingsProvidersRefreshing { target = direct } else { target = try await mobileLiveClient(providerClient) }
            try await target.refreshAllProviders(environmentID: environmentID)
        } catch {
            providersRefreshError = SettingsHostErrorText.message(error)
        }
    }

    /// The machine's providers and how each one is signed in.
    public var providerStatusRows: [SettingsMachineProviderStatusRow] {
        guard let environment = providerEnvironment, environment.isOutdated != true,
              machine?.isOnline == true, providerConnected else { return [] }
        return SettingsMachineProviderStatusRow.rows(environment.providers)
    }

    public var providerSignInActions: [SettingsMachineProviderSignInAction] {
        guard let environment = providerEnvironment, environment.isOutdated == false,
              machine?.isOnline == true, scope != nil, providerConnected else { return [] }
        return environment.providers.compactMap { provider in
            guard provider.enabled, let sourceID = provider.authSourceInstanceID,
                  let status = provider.status, status != "ready" else { return nil }
            let source = environment.providers.first { $0.instanceID == sourceID }
            let name = source?.displayName ?? source.flatMap {
                SettingsProviderAccountsSelection.label(driver: $0.driver, instanceID: nil)
            } ?? sourceID
            return SettingsMachineProviderSignInAction(id: provider.instanceID, title: GoatL10n.sourceText("Open \(name) account sign-in"))
        }
    }

    public func openProviderSignIn(_ action: SettingsMachineProviderSignInAction) {
        guard providerSignInActions.contains(action), let scope else { return }
        if !scope.selection.includes(environmentID) {
            let machines = scopeMachines()
            scope.selection.toggleEnvironment(environmentID, connected: machines.filter(\.isOnline).map(\.id),
                                              known: machines.map(\.id))
        }
        guard scope.selection.includes(environmentID) else { return }
        onOpen(SettingsRouteRequest(.settingsProviderAccounts))
    }

    public var showsComputerUse: Bool { machine?.computerUse != nil }

    // MARK: - Updates (RN SettingsEnvironmentDetailRouteScreen.tsx:443-463)

    private var updateClient: (any GoatSecondarySettingsClientProtocol)? { providerClient as? any GoatSecondarySettingsClientProtocol }

    /// A phone may only ask the machine it is connected to (phone_policy.rs FleetUpdateCheck), and only a paired machine
    /// has saved direct-connection details.
    public var canCheckForUpdates: Bool { isMachineOnline && showsDirectConnection && updateClient != nil }

    public func checkForUpdates() async {
        guard canCheckForUpdates, !isCheckingForUpdates, let updateClient else { return }
        isCheckingForUpdates = true
        updateCheckText = nil
        defer { isCheckingForUpdates = false }
        do {
            let result = try await updateClient.fleetUpdateCheck(
                environmentID: environmentID, includeRuntimes: true, force: true, hosts: ["local"]
            )
            updateCheckText = Self.updateText(result)
        } catch {
            updateCheckText = SettingsHostErrorText.message(error)
        }
    }

    private static func updateText(_ result: FleetUpdateCheckSnapshot) -> String {
        var parts: [String] = []
        if result.serverUpdateCount + result.runtimeUpdateCount > 0 {
            parts.append(GoatL10n.sourceText("Server updates: \(result.serverUpdateCount) · Runtime updates: \(result.runtimeUpdateCount)"))
        }
        if result.hostErrorCount > 0 || !result.timedOutHosts.isEmpty {
            parts.append(GoatL10n.sourceText("Could not check every update source. Try again."))
        } else if result.checkingMore {
            parts.append(GoatL10n.sourceText("Still checking. Try again in a moment."))
        }
        return parts.isEmpty ? GoatL10n.sourceText("Up to date") : parts.joined(separator: "\n")
    }

    public var computerUse: SettingsComputerUseReadinessInfo? { machine?.computerUse }
    public var isMachineOnline: Bool { machine?.isOnline == true }
    public var serverControlEntries: [(route: SettingsRouteName, symbol: String)] {
        guard isMachineOnline else { return [] }
        let candidates: [(SettingsRouteName, String)] = [
            (.settingsEnvironmentNewThreads, "text.bubble"),
            (.settingsEnvironmentSourceControl, "arrow.triangle.branch"),
            (.settingsEnvironmentAgentBehavior, "text.alignleft"),
            (.settingsEnvironmentMaintenance, "arrow.clockwise"),
        ]
        return candidates.filter { canOpen($0.0) }
    }
    public var showsServerControlEntries: Bool { !serverControlEntries.isEmpty }
    public func openServerControl(_ route: SettingsRouteName) {
        guard canOpen(route) else { return }
        onOpen(SettingsRouteRequest(route, params: ["environmentId": environmentID]))
    }
    public var showsRoutes: Bool { machine != nil }
    public var showsDirectConnection: Bool { machine?.directConnection != nil }
    public var directConnection: SettingsDirectConnectionInfo? { machine?.directConnection }
    public var showsMemoryEntry: Bool { machine != nil && memoryReachable && canOpen(.settingsMemory) }
    public var permissionScopes: [SettingsMachinePermissionScope] { machine?.permissionScopes ?? [] }

    public var isConnectionEnabled: Bool {
        isEnabledOverride ?? machine?.enabled ?? true
    }

    public func setConnectionEnabled(_ enabled: Bool) {
        isEnabledOverride = enabled
        overridesStore?.setEnabled(enabled, for: environmentID)
        if enabled {
            Task { await reconnect() }
        }
    }

    public var allDirectAddresses: [SettingsDirectAddressEntry] {
        (directConnection?.directAddresses ?? []) + userAddedDirectAddresses
    }

    public func tryDirectConnection() async {
        guard !tryingDirect else { return }
        tryingDirect = true
        defer { tryingDirect = false }
        await reconnect()
    }

    public func addDirectAddress() {
        let trimmed = directAddressInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            directAddressError = GoatL10n.sourceText("Enter an IP address or hostname.")
            return
        }
        guard !trimmed.contains(" "), !trimmed.contains("://") else {
            directAddressError = GoatL10n.sourceText("Enter only a host or IP address with an optional port.")
            return
        }
        if allDirectAddresses.contains(where: { $0.address.caseInsensitiveCompare(trimmed) == .orderedSame }) {
            directAddressError = GoatL10n.sourceText("That direct address is already saved.")
            return
        }
        let hostPart = trimmed.split(separator: ":", maxSplits: 1).first.map { String($0).lowercased() } ?? trimmed.lowercased()
        let kind: String
        if hostPart.hasSuffix(".ts.net") {
            kind = "MagicDNS"
        } else if hostPart.hasPrefix("100.") {
            kind = "Tailnet"
        } else {
            kind = "LAN"
        }
        userAddedDirectAddresses.append(
            SettingsDirectAddressEntry(address: trimmed, subtitle: kind + SettingsDirectAddressEntry.addedOnPhone, isUserAdded: true)
        )
        overridesStore?.saveDirectAddresses(userAddedDirectAddresses, for: environmentID)
        directAddressInput = ""
        directAddressError = nil
    }

    public func removeDirectAddress(_ id: String) {
        userAddedDirectAddresses.removeAll { $0.id == id }
        overridesStore?.saveDirectAddresses(userAddedDirectAddresses, for: environmentID)
    }

    /// Saved routes (EnvironmentRoutesSection.tsx RouteRow).
    public var routes: [SettingsMachineRouteRow] {
        guard let machine, let kind = machine.routeKind else { return [] }
        return [SettingsMachineRouteRow(kind: kind, hostAddress: machine.hostAddress, inUse: machine.isOnline)]
    }

    /// Add route opens Add Environment for this machine (SettingsEnvironmentDetailRouteScreen.tsx:364-369).
    public var showsAddRoute: Bool { machine != nil && canOpen(.settingsEnvironmentNew) }
    public var addRouteTitle: String { GoatL10n.sourceText("Add route") }

    public func addRoute() {
        guard showsAddRoute else { return }
        onOpen(SettingsRouteRequest(.settingsEnvironmentNew, params: ["routeFor": environmentID]))
    }

    /// Only a machine that says it can has this row.
    public var showsSecretProviders: Bool {
        isMachineOnline && canOpen(.settingsSecretProviders)
            && (providerClient as? any SecretProvidersClient)?.canLoadSecretProviders(at: .machine(environmentID)) == true
    }

    public func openSecretProviders() {
        guard showsSecretProviders else { return }
        onOpen(SettingsRouteRequest(.settingsSecretProviders, params: ["environmentId": environmentID]))
    }

    public func openMemory() {
        guard showsMemoryEntry else { return }
        onOpen(SettingsRouteRequest(.settingsMemory, params: ["environmentId": environmentID]))
    }

    public var connection: SettingsMachineRowModel? {
        guard let machine else { return nil }
        let hubID = customHubID ?? records.first?.id
        return SettingsMachineRowModel(
            id: machine.id,
            label: machine.label,
            address: machine.hostAddress,
            statusText: isConnectionEnabled ? machine.statusText : GoatL10n.sourceText("Disabled"),
            showsHubBadge: records.count >= 2 && machine.id == hubID,
            accessibilityLabel: connectionExpanded
                ? GoatL10n.sourceText("Collapse details for \(machine.label)") : GoatL10n.sourceText("Expand details for \(machine.label)"),
            machineSymbol: machine.machineSymbol,
            enabled: isConnectionEnabled,
            isConnected: isConnectionEnabled && machine.isOnline
        )
    }

    public var hubRole: SettingsHubRolePresentation? {
        guard let machine, !machine.isRelayManaged else { return nil }
        var effectiveRecords = records
        if let customHubID, let idx = effectiveRecords.firstIndex(where: { $0.id == customHubID }), idx > 0 {
            let hub = effectiveRecords.remove(at: idx)
            effectiveRecords.insert(hub, at: 0)
        }
        var presentation = SettingsHubRoleDerivation.presentation(machine: machine, machines: effectiveRecords)
        if onSetAsHub != nil && !presentation.showsBadge {
            presentation.showsSetAsHubButton = true
        }
        return presentation
    }

    public func requestSetAsHub() {
        guard let machine, let role = hubRole, role.canSetAsHub else { return }
        var paragraphs = [GoatL10n.sourceText("Your fleet, mobile sync, and bots will coordinate through \(machine.label).")]
        let currentHubID = customHubID ?? records.first?.id
        if let currentHub = records.first(where: { $0.id == currentHubID && $0.id != machine.id }), !currentHub.isOnline {
            paragraphs.append(GoatL10n.sourceText("\(currentHub.label) is offline right now. Handoff finishes when it comes back online."))
        }
        if machine.machineSymbol == "laptopcomputer" {
            paragraphs.append(GoatL10n.sourceText("\(machine.label) looks like a laptop that may sleep when the lid closes. An always-on computer works best as your Hub."))
        }
        setAsHubPrompt = SettingsNotice(
            title: GoatL10n.sourceText("Set \(machine.label) as Hub?"),
            message: paragraphs.joined(separator: "\n\n")
        )
    }

    public func cancelSetAsHub() { setAsHubPrompt = nil }

    public func confirmSetAsHub() async {
        guard let machine, let onSetAsHub else {
            setAsHubPrompt = nil
            return
        }
        setAsHubPrompt = nil
        do {
            try await onSetAsHub(machine.id)
            customHubID = machine.id
            overridesStore?.setSelectedHubID(machine.id)
            notice = GoatL10n.sourceText("\(machine.label) is now your Hub.")
            actionError = nil
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }

    /// Shown when the machine is not connected (SettingsEnvironmentDetailRouteScreen.tsx:380-382).
    public var manageNote: String? {
        guard let machine, !machine.isOnline else { return nil }
        return SettingsMachineCopy.manageWhenDisconnected
    }

    public var showsReconnect: Bool { connectionExpanded && machine != nil }
    public var showsRemove: Bool { connectionExpanded && machine != nil }
    public var reconnectTitle: String { GoatL10n.sourceText("Reconnect environment") }
    public var removeAccessibility: String { GoatL10n.sourceText("Remove environment") }

    public func toggleConnection() { connectionExpanded.toggle() }

    public func requestRemove() {
        guard let machine else { return }
        let dependents = dependentLabelsProvider?(machine.id) ?? []
        removePrompt = SettingsMachineRemoval.prompt(for: machine, dependentLabels: dependents)
    }

    public func cancelRemove() { removePrompt = nil }

    /// Takes the prompt the alert showed: the alert clears `removePrompt` before its button's task runs.
    /// True once the machine is gone, so its page closes. A refusal keeps the page and says why.
    @discardableResult
    public func confirmRemove(_ prompt: SettingsMachineRemovePrompt) async -> Bool {
        let id = prompt.machineID
        removePrompt = nil
        do {
            try await client.removeMachine(id: id)
            records.removeAll { $0.id == id }
            overridesStore?.forget(environmentID: id)
            onRemoved(id)
            return true
        } catch {
            actionError = SettingsHostErrorText.message(error)
            return false
        }
    }

    public func reconnect() async {
        do {
            let updated = try await client.reconnectMachine(id: environmentID)
            if let index = records.firstIndex(where: { $0.id == environmentID }) {
                records[index] = updated
            } else {
                records.append(updated)
            }
            actionError = nil
        } catch {
            actionError = SettingsHostErrorText.message(error)
        }
    }
}

/// One saved route (packages/goat2-client/runtime/connection/routes.ts connectionRouteLabel / connectionRouteKind,
/// EnvironmentRoutesSection.tsx ROUTE_ICONS).
public struct SettingsMachineRouteRow: Identifiable, Equatable, Sendable {
    public let label: String
    public let symbol: String
    public let address: String?
    public let inUse: Bool
    public var id: String { label + (address ?? "") }

    public init(kind: ConnectionRouteKind, hostAddress: String, inUse: Bool) {
        switch kind {
        case .directLAN:
            label = "LAN"
            symbol = "wifi"
            address = hostAddress.isEmpty ? nil : hostAddress
        case .tailscaleDirect:
            label = "Tailscale"
            symbol = "point.3.connected.trianglepath.dotted"
            address = hostAddress.isEmpty ? nil : hostAddress
        case .penRelay:
            // RN EnvironmentRoutesSection.tsx:46 uses "cloud" for relay routes.
            label = "Pen"
            symbol = "cloud"
            address = nil
        }
        self.inUse = inUse
    }

    public var accessibilityLabel: String {
        ([label, address, inUse ? GoatL10n.sourceText("In use") : nil, GoatL10n.sourceText("Route 1 of 1")] as [String?]).compactMap { $0 }.joined(separator: ", ")
    }
}

public struct SettingsMachineProviderSignInAction: Identifiable, Equatable, Sendable {
    public let id: String
    public let title: String
}

/// One provider on the machine and its sign-in state (host auth status and probe status, probe.rs:10-28).
/// The account email is never part of it.
public struct SettingsMachineProviderStatusRow: Identifiable, Equatable, Sendable {
    public enum State: Equatable, Sendable { case signedIn, expired, signedOut, error, notInstalled, unknown }

    public let id: String
    public let name: String
    public let state: State

    static func rows(_ providers: [SettingsProviderAccount]) -> [SettingsMachineProviderStatusRow] {
        providers.filter(\.enabled).map { provider in
            SettingsMachineProviderStatusRow(
                id: provider.instanceID,
                name: SettingsProviderAccountsSelection.displayName(
                    driver: provider.driver, instanceID: provider.instanceID, displayName: provider.displayName,
                    accountName: provider.accountName, modelRoute: provider.modelRoute
                ),
                state: state(provider)
            )
        }
    }

    private static func state(_ provider: SettingsProviderAccount) -> State {
        guard provider.installed else { return .notInstalled }
        // The host sends status error with unauthenticated, so the sign-in state is read first (web providerStatus.ts:70).
        switch provider.authStatus.lowercased() {
        case "expired": return .expired
        case "unauthenticated":
            // The host still knows the account, so its sign-in stopped working.
            let email = provider.email?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return email.isEmpty ? .signedOut : .expired
        case _ where provider.status == "error": return .error
        case "authenticated": return .signedIn
        default: return .unknown
        }
    }

    public func statusText(locale: Locale) -> String {
        switch state {
        case .signedIn: SettingsL10n.pair(en: "Signed in", ko: "로그인됨", locale: locale)
        case .expired: SettingsL10n.pair(en: "Sign-in expired", ko: "로그인 만료됨", locale: locale)
        case .signedOut: SettingsL10n.pair(en: "Not signed in", ko: "로그인 안 됨", locale: locale)
        case .error: SettingsL10n.pair(en: "Error", ko: "오류", locale: locale)
        case .notInstalled: SettingsL10n.pair(en: "Not installed", ko: "설치되지 않음", locale: locale)
        case .unknown: SettingsL10n.pair(en: "Ready on host", ko: "호스트에 설치됨", locale: locale)
        }
    }
}
