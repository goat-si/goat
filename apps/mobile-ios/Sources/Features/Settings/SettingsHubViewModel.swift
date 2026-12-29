import Combine
import Foundation
import Observation
#if canImport(UserNotifications)
import UserNotifications
#endif

/// Reads this device's notification permission (RN useNotificationPermissionStatus).
public protocol SettingsNotificationPermissionReading: Sendable {
    func currentPermission() async -> SettingsNotificationPermission
}

#if canImport(UserNotifications)
/// Production reader over UNUserNotificationCenter.
public struct SystemNotificationPermissionReader: SettingsNotificationPermissionReading {
    public init() {}

    public func currentPermission() async -> SettingsNotificationPermission {
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        switch settings.authorizationStatus {
        case .notDetermined: return .undetermined
        case .denied: return .disabled
        case .authorized, .provisional, .ephemeral: return .enabled
        @unknown default: return .unsupported
        }
    }
}
#endif

/// State behind the Settings list. Navigation leaves through `onOpen` with RN route names; this view model
/// presents nothing itself.
@Observable
@MainActor
public final class SettingsHubViewModel {
    public private(set) var machines: [SettingsHubMachine] = []
    public private(set) var notificationPermission: SettingsNotificationPermission = .checking
    /// The shared Settings scope (pages read the same store).
    public var scope: SettingsScopeSelection { scopeStore.selection }
    @ObservationIgnored private let scopeStore: SettingsScopeStore
    public let capabilities: SettingsHostCapabilities
    public let preferences: SettingsPreferences
    /// RN `reviewOpen` (MobileSetupChecklistSection.tsx:92): Show on a finished checklist opens it for this visit.
    private var checklistReviewOpen = false

    @ObservationIgnored private let loadMachines: @MainActor () async throws -> [SettingsHubMachine]
    @ObservationIgnored private let permissionReader: any SettingsNotificationPermissionReading
    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void
    /// Whether a route's screen exists. A row whose page cannot open is not drawn, so no visible row is inert.
    @ObservationIgnored private let canOpen: @MainActor (SettingsRouteName) -> Bool
    /// Asks the host whether the GOAT Bot home is supported (RN useMobileGoatBotHomeSettings().supported).
    @ObservationIgnored private let probeBotHome: (@MainActor () async throws -> Bool)?
    /// Loads project groups for the Settings scope menu when the client supports Project overview.
    @ObservationIgnored private let loadProjectGroups: (@MainActor () async throws -> [SettingsProjectGroup])?
    /// The probe's answer; nil while unknown or when the call fails, so the bot rows stay hidden.
    private var botHomeSupported: Bool?
    private var loadedProjectGroups: [SettingsProjectGroup]?
    /// Asks which computers' memory is reachable (RN memoryReachability.logic.ts:15-31).
    @ObservationIgnored private let probeMemoryReachability: (@MainActor () async throws -> [String: Bool])?
    /// Reachable computer ids; nil while unknown or when the call fails, so no Memory row is drawn.
    private var memoryReachable: Set<String>?
    @ObservationIgnored private var hostObservers: Set<AnyCancellable> = []
    @ObservationIgnored private var hostGeneration = 0
    @ObservationIgnored private var hostRefresh: Task<Void, Never>?
    /// Optional reconnect handler for an errored machine shown in the setup checklist banner.
    @ObservationIgnored private let onReconnectMachine: (@MainActor (String) async -> Void)?

    public init(
        loadMachines: @escaping @MainActor () async throws -> [SettingsHubMachine],
        preferences: SettingsPreferences,
        capabilities: SettingsHostCapabilities = .notExposed,
        permissionReader: any SettingsNotificationPermissionReading,
        probeBotHome: (@MainActor () async throws -> Bool)? = nil,
        loadProjectGroups: (@MainActor () async throws -> [SettingsProjectGroup])? = nil,
        probeMemoryReachability: (@MainActor () async throws -> [String: Bool])? = nil,
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in true },
        scopeStore: SettingsScopeStore = SettingsScopeStore(),
        onReconnectMachine: (@MainActor (String) async -> Void)? = nil,
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void
    ) {
        self.scopeStore = scopeStore
        self.canOpen = canOpen
        self.probeBotHome = probeBotHome
        self.loadProjectGroups = loadProjectGroups
        self.probeMemoryReachability = probeMemoryReachability
        self.loadMachines = loadMachines
        self.preferences = preferences
        self.capabilities = capabilities
        self.permissionReader = permissionReader
        self.onReconnectMachine = onReconnectMachine
        self.onOpen = onOpen
    }

    /// Machines from the client's workspace snapshot.
    public static func machinesLoader(client: any GoatCoreClientProtocol) -> @MainActor () async throws -> [SettingsHubMachine] {
        { try await client.loadWorkspaceSnapshot().machines.map(SettingsHubMachine.init(summary:)) }
    }

    public func load() async {
        // A slow permission prompt must not block host/Memory/Bot Home refreshes, and refreshHosts owns
        // probeBotHome + loadProjectGroups so they are never invoked twice in parallel.
        let hosts = refreshHosts()
        notificationPermission = await permissionReader.currentPermission()
        await hosts.value
    }

    func observeHostChanges(center: NotificationCenter = .default) {
        guard hostObservers.isEmpty else { return }
        // LiveMemoryStore posts on the main queue, including for a new hello on the same socket.
        center.publisher(for: .goatLiveMemoryAccessDidChange)
            .sink { [weak self] event in
                guard let id = event.object as? String else { return }
                self?.refreshHosts(invalidating: id)
            }
            .store(in: &hostObservers)
        // The workspace also reports host additions and connection changes without a Memory session.
        center.publisher(for: .goatLiveWorkspaceDidChange)
            .debounce(for: .milliseconds(120), scheduler: DispatchQueue.main)
            .sink { [weak self] _ in self?.refreshHosts() }
            .store(in: &hostObservers)
    }

    func stopObservingHostChanges() {
        hostObservers.removeAll()
        hostGeneration += 1
        hostRefresh?.cancel()
        hostRefresh = nil
        if probeMemoryReachability != nil { memoryReachable = [] }
    }

    public func refreshNotificationPermission() async {
        notificationPermission = await permissionReader.currentPermission()
    }

    @discardableResult
    private func refreshHosts(invalidating id: String? = nil) -> Task<Void, Never> {
        hostGeneration += 1
        let generation = hostGeneration
        hostRefresh?.cancel()
        if let id { memoryReachable?.remove(id) }
        let task = Task { [weak self, loadMachines, probeMemoryReachability, loadProjectGroups, probeBotHome] in
            guard !Task.isCancelled else { return }
            async let snapshot = try? loadMachines()
            async let groups = try? loadProjectGroups?()
            async let botHome = try? probeBotHome?()
            let reachable = try? await probeMemoryReachability?()
            let loaded = await snapshot
            let refreshedGroups = await groups
            let refreshedBotHome = await botHome
            guard let self, !Task.isCancelled, hostGeneration == generation else { return }
            // Keep the last paired list on error, but never use it to authorize a Memory row.
            if let loaded {
                machines = loaded
                if loaded.isEmpty { botHomeSupported = false }
            }
            if let refreshedBotHome { botHomeSupported = refreshedBotHome }
            if let refreshedGroups { loadedProjectGroups = refreshedGroups }
            if probeMemoryReachability != nil {
                memoryReachable = loaded == nil ? [] : Set((reachable ?? [:]).filter(\.value).keys)
            }
        }
        hostRefresh = task
        return task
    }

    public var sections: [SettingsHubSection] {
        sections(locale: nil)
    }

    public func sections(locale: Locale? = nil) -> [SettingsHubSection] {
        SettingsHubModel.sections(
            SettingsHubInput(
                machines: machines, capabilities: resolvedCapabilities, scope: scope, preferences: preferences.document
            ),
            locale: locale
        ).compactMap { section in
            let rows = section.rows.filter { canOpen($0.request.name) }
            return rows.isEmpty ? nil : SettingsHubSection(id: section.id, title: section.title, rows: rows)
        }
    }

    /// Whether a checklist step's destination exists (an unregistered one draws as plain text).
    public func canOpen(_ request: SettingsRouteRequest) -> Bool {
        canOpen(request.name)
    }

    /// Host capabilities with the probed bot-home answer folded in.
    private var resolvedCapabilities: SettingsHostCapabilities {
        var resolved = capabilities
        if let botHomeSupported { resolved.goatBotHomeSupported = botHomeSupported }
        if resolved.projectGroups == nil, let loadedProjectGroups { resolved.projectGroups = loadedProjectGroups }
        if probeMemoryReachability != nil { resolved.memoryReachableMachineIDs = memoryReachable }
        return resolved
    }

    public var checklist: SettingsChecklist {
        SettingsChecklistModel.derive(SettingsChecklistInput(
            pairedCount: machines.filter(\.isDirectPaired).count,
            onlineCount: machines.filter(\.isOnline).count,
            hasErroredMachine: machines.contains(where: \.hasConnectionError),
            notificationPermission: notificationPermission,
            goatBotLocalAlerts: preferences.document.goatBotLocalAlerts,
            dismissed: preferences.document.resolvedOnboardingChecklistDismissed,
            // RN probes Computer Use only while the checklist is open or under review (MobileSetupChecklistSection.tsx:110-114).
            computerUse: preferences.document.resolvedOnboardingChecklistDismissed && !checklistReviewOpen
                ? nil : capabilities.computerUseStatus,
            liveMachineID: machines.first(where: \.isOnline)?.id
        ))
    }

    public var isChecklistCollapsed: Bool {
        checklist.collapsed && !checklistReviewOpen
    }

    public var checklistRecoveryMessage: String? {
        SettingsChecklistRecoveryAction.derive(checkpointJSON: preferences.document.onboardingCheckpointJson).message
    }

    public func resetChecklistRecovery() {
        preferences.update { $0.onboardingCheckpointJson = nil }
    }

    public var erroredMachine: SettingsHubMachine? {
        machines.first { $0.hasConnectionError && $0.connectionError != nil }
    }

    public var canReconnectErroredMachine: Bool {
        onReconnectMachine != nil && erroredMachine != nil
    }

    public func reconnectErroredMachine() async {
        guard let machine = erroredMachine, let onReconnectMachine else { return }
        await onReconnectMachine(machine.id)
        await load()
    }

    /// MobileSetupChecklistSection.tsx:218-222.
    public func toggleChecklist() {
        let collapseNext = !isChecklistCollapsed
        checklistReviewOpen = !collapseNext
        preferences.update { $0.onboardingChecklistDismissed = collapseNext }
    }

    // MARK: Scope menu

    public var projectGroups: [SettingsProjectGroup] { resolvedCapabilities.projectGroups ?? [] }

    /// Connected machines are the ones the scope menu lists (RN connectedSettingsTargets).
    public var connectedMachines: [SettingsHubMachine] { machines.filter(\.isOnline) }

    public func toggleEnvironment(_ id: String) {
        scopeStore.selection.toggleEnvironment(id, connected: connectedMachines.map(\.id), known: machines.map(\.id))
    }

    public func selectAllEnvironments() {
        scopeStore.selection.selectAllEnvironments()
    }

    public func selectProject(_ key: String?) {
        scopeStore.selection.selectProject(key)
    }

    /// The shell calls this when the Settings tab closes.
    public func settingsClosed() {
        scopeStore.selection.reset()
        checklistReviewOpen = false
    }

    public func open(_ request: SettingsRouteRequest) {
        if request.name == .settingsMemory {
            guard sections.contains(where: { section in section.rows.contains { $0.request == request } }) else { return }
        }
        onOpen(request)
    }
}
