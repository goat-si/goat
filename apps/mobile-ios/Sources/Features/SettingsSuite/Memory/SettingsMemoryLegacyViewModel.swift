import Foundation
import Observation

/// Route-level view model for a legacy Memory host (`MemoryConnected` -> `MemoryBrowser` -> `ScopedMemoryBrowser`).
/// RN truth: origin/goat2 apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:506-1221.
@Observable @MainActor
public final class SettingsMemoryLegacyViewModel {
    public enum ScopeSelection: Equatable, Sendable {
        case user
        case thread
        case project(String)
    }

    public enum ImportScopeKind: String, CaseIterable, Identifiable, Sendable {
        case user, project, thread
        public var id: String { rawValue }

        public var label: String {
            switch self {
            case .user: return "Scope: user"
            case .project: return "Scope: project"
            case .thread: return "Scope: thread"
            }
        }
    }

    public let environmentID: String
    public let deviceLabel: String
    public let params: [String: String]
    public internal(set) var permissions: SettingsMemoryPermissions
    public internal(set) var machines: [SettingsMachineRecord]

    public internal(set) var status: GoatCoreLegacyMemorySyncStatus?
    public internal(set) var statusError: String?
    public internal(set) var savedSpaceID: String?
    public internal(set) var scopeSelection: ScopeSelection = .user
    public internal(set) var browseScope: GoatCoreLegacyMemoryScope? = .user
    public internal(set) var scopeError: String?
    public internal(set) var browsing: Bool = false

    public let paramProjectRef: GoatCoreLegacyMemoryProjectRef?
    public let paramThreadRef: GoatCoreLegacyMemoryThreadRef?
    public internal(set) var projectRef: GoatCoreLegacyMemoryProjectRef?
    public internal(set) var originFilter: GoatCoreLegacyMemoryThreadRef?
    public internal(set) var projectBinding: GoatCoreLegacyMemoryProjectBinding?
    public var importScopeKind: ImportScopeKind? = .user

    public var query: String = ""
    public internal(set) var activeSearch: String = ""
    public internal(set) var cursor: String?
    public var includeQuarantined: Bool = false
    public internal(set) var page: GoatCoreLegacyMemoryPage?
    public internal(set) var pageError: String?
    public internal(set) var notice: String?

    public internal(set) var selectedMemoryID: String?
    public internal(set) var detail: SettingsMemoryLegacyDetailViewModel?
    public internal(set) var creatingEditor: SettingsMemoryEditorViewModel?
    public internal(set) var projects: [SettingsMemoryMoveProjectOption] = []
    public internal(set) var threads: [SettingsMemoryMoveThreadOption] = []
    public internal(set) var exposure: SettingsMemoryExposure = .empty()

    public let generation: SettingsMemoryGenerationViewModel
    public let syncDiagnostics: SettingsMemorySyncDiagnosticsViewModel
    public let sharing: SettingsMemorySharingViewModel
    public internal(set) var projectSettings: SettingsMemoryProjectSettingsViewModel?
    public internal(set) var projectPicker: SettingsMemoryProjectPickerViewModel!
    public internal(set) var bindingProjectPicker: SettingsMemoryProjectPickerViewModel?
    public internal(set) var importSettings: SettingsMemoryImportViewModel?
    public internal(set) var suggestions: SettingsMemorySuggestionsViewModel?
    public internal(set) var batch: SettingsMemoryBatchViewModel?
    public internal(set) var batchMoveModel: SettingsMemoryMoveViewModel?

    let client: any GoatCoreClientProtocol
    var lastForgetGeneration: UUID?
    var scopeGeneration: Int = 0
    @ObservationIgnored var changesTask: Task<Void, Never>?

    deinit {
        changesTask?.cancel()
    }

    public init(
        environmentID: String,
        deviceLabel: String,
        params: [String: String],
        permissions: SettingsMemoryPermissions,
        machines: [SettingsMachineRecord],
        client: any GoatCoreClientProtocol
    ) {
        self.environmentID = environmentID
        self.deviceLabel = deviceLabel
        self.params = params
        self.permissions = permissions
        self.machines = machines
        self.client = client

        if let projectKey = params["projectKey"], let projectEnv = params["projectEnvironmentId"] {
            self.paramProjectRef = GoatCoreLegacyMemoryProjectRef(environmentId: projectEnv, projectId: projectKey)
        } else {
            self.paramProjectRef = nil
        }
        if let threadID = params["threadId"], let threadEnv = params["threadEnvironmentId"] {
            self.paramThreadRef = GoatCoreLegacyMemoryThreadRef(environmentId: threadEnv, threadId: threadID)
        } else {
            self.paramThreadRef = nil
        }
        self.projectRef = paramProjectRef
        self.originFilter = paramThreadRef
        self.selectedMemoryID = params["memoryId"]

        self.generation = SettingsMemoryGenerationViewModel(
            environmentID: environmentID,
            allowed: permissions.canAdminister,
            client: client
        )
        var refreshBox: (@MainActor () async -> Void)?
        self.syncDiagnostics = SettingsMemorySyncDiagnosticsViewModel(
            environmentID: environmentID,
            status: nil,
            capable: true,
            allowed: permissions.canRead,
            canWrite: permissions.canAdminister,
            client: client,
            onRefresh: { await refreshBox?() }
        )
        let sharingEnvs = machines.map {
            SettingsMemorySharingEnvironment(
                environmentID: $0.id,
                label: $0.label,
                isConnected: $0.isOnline,
                supportsMemory: true,
                canWriteHub: permissions.canAdminister
            )
        }
        self.sharing = SettingsMemorySharingViewModel(
            environmentID: environmentID,
            environments: sharingEnvs,
            canHub: permissions.canAdminister,
            canOwner: permissions.canAdminister,
            syncStatus: nil,
            client: client,
            onSharingRefresh: { Task { await refreshBox?() } }
        )
        refreshBox = { [weak self] in
            await self?.refreshSyncStatus()
        }
        self.projectPicker = SettingsMemoryProjectPickerViewModel(
            environmentID: environmentID,
            projects: [],
            onSelect: { [weak self] projectID in
                Task { await self?.selectProject(projectID: projectID) }
            }
        )
    }

    /// SettingsMemoryRouteScreen.tsx:584-586
    public var memorySpaceID: String? {
        params["memorySpaceId"] ?? SettingsMemoryLegacyPresentation.localSpace(from: status) ?? savedSpaceID
    }

    public var memoryEnabled: Bool {
        guard let status else { return false }
        return status.state != "disabled" && status.state != "bootstrapping"
    }

    public var showsBrowser: Bool {
        memorySpaceID != nil && permissions.canRead
    }

    /// SettingsMemoryRouteScreen.tsx:618-626
    public var unavailableMemoriesMessage: String {
        if !permissions.canRead { return "Memory read permission is required to view records." }
        if status?.state == "disabled" { return "Turn on memory to see and save memories." }
        return "Memory is getting ready."
    }

    public var sameProjectAsLink: Bool {
        projectRef?.projectId == paramProjectRef?.projectId
    }

    public var effectiveThreadRef: GoatCoreLegacyMemoryThreadRef? {
        sameProjectAsLink ? paramThreadRef : nil
    }

    public var canSelectThreadScope: Bool {
        guard paramThreadRef != nil else { return false }
        return paramProjectRef == nil || permissions.canWrite
    }

    public var canSelectProjectImportScope: Bool {
        projectBinding?.projectKey != nil
    }

    public var canSelectThreadImportScope: Bool {
        effectiveThreadRef != nil
    }

    public var importScope: GoatCoreLegacyMemoryScope? {
        guard let kind = importScopeKind else { return nil }
        return SettingsMemoryLegacyPresentation.scopeForSelection(
            kind: kind.rawValue,
            projectKey: projectBinding?.projectKey,
            thread: effectiveThreadRef
        )
    }

    public var scopeSelectionLabel: String {
        switch scopeSelection {
        case .user: return "User"
        case .thread: return "Thread"
        case .project(let id):
            return projects.first(where: { $0.id == id })?.title ?? id
        }
    }

    public var selectedProjectTitle: String? {
        guard let projectRef else { return nil }
        return projects.first(where: { $0.id == projectRef.projectId })?.title ?? "Selected project"
    }

    public var statusRows: [String] {
        status.map(SettingsMemoryLegacyPresentation.statusRows(for:)) ?? []
    }

    public func load() async {
        await loadWorkspaceOptions()
        await generation.start()
        await refreshSyncStatus()
        if permissions.canAdminister {
            await sharing.load()
        }
        if showsBrowser {
            await prepareBrowser()
        }
    }

    public func refreshSyncStatus() async {
        guard permissions.canRead else {
            status = nil
            statusError = nil
            syncDiagnostics.status = nil
            sharing.syncStatus = nil
            return
        }
        statusError = nil
        do {
            let loaded = try await client.loadLegacyMemorySyncStatus(
                environmentID: environmentID,
                input: .init(includeRetainedLocalSpaceId: true, includeGenerationHold: true)
            )
            status = loaded
            if let ready = SettingsMemoryLegacyPresentation.localSpace(from: loaded) {
                savedSpaceID = ready
            }
            syncDiagnostics.status = loaded
            sharing.syncStatus = loaded
            await syncDiagnostics.load()
            if !memoryEnabled { creatingEditor = nil }
            importSettings?.enabled = memoryEnabled
            detail?.updatePermissions(permissions, memoryEnabled: memoryEnabled)
        } catch {
            statusError = "Could not load memory status."
        }
    }

    public func updatePermissions(_ updated: SettingsMemoryPermissions) async {
        permissions = updated
        generation.allowed = updated.canAdminister
        syncDiagnostics.allowed = updated.canRead
        syncDiagnostics.canWrite = updated.canAdminister
        sharing.canHub = updated.canAdminister
        sharing.canOwner = updated.canAdminister
        projectSettings?.allowed = updated.canWrite
        importSettings?.allowed = updated.canImport
        importSettings?.canCompare = updated.canCompareImports
        suggestions?.canAccept = updated.canMutateSuggestions
        suggestions?.canDismiss = updated.canMutateSuggestions
        batch?.allowed = updated.canWrite
        detail?.updatePermissions(updated, memoryEnabled: memoryEnabled)
        if !updated.canWrite { creatingEditor = nil }
        if showsBrowser && page == nil {
            await prepareBrowser()
        }
    }

    public func stop() {
        changesTask?.cancel()
        changesTask = nil
        generation.stop()
    }
}
