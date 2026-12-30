import Foundation
import Observation

/// View-ready Actions presentation for one selected checkout (RN `ProjectActionsSettings.tsx:122-288`).
public struct SettingsProjectOverviewActionsPresentation: Equatable, Sendable {
    public var member: SettingsProjectOverviewMember
    public var environment: SettingsProjectOverviewEnvironment
    public var effectiveScripts: [SettingsProjectActionScript]
    public var optedOut: Bool
    public var inherited: Bool
    public var sourceLabel: String
    public var canTurnOff: Bool
    public var refusal: String?
    public var notice: String?
    public var isSaving: Bool
    public var error: String?
}

/// State and mutations behind Settings > Project overview
/// (RN `SettingsProjectOverviewRouteScreen.tsx:57-509`, `ProjectActionsSettings.tsx:45-288`).
@Observable
@MainActor
public final class SettingsProjectOverviewModel {
    @ObservationIgnored private let client: any GoatCoreClientProtocol
    @ObservationIgnored public let scopeStore: SettingsScopeStore
    @ObservationIgnored public var onLeavePage: @MainActor () -> Void
    /// The records behind the edit controls.
    @ObservationIgnored public let editing: SettingsProjectEditingModel

    public private(set) var snapshot: SettingsProjectOverviewSnapshot?
    public private(set) var isLoading = false
    public private(set) var loadError: String?
    private var draftNamesByScope: [String: String] = [:]
    private var savingNameScopes: Set<String> = []
    public private(set) var isOrganizing = false
    public private(set) var isRemoving = false
    public private(set) var removalPending = false
    public private(set) var removalConfirmation: SettingsProjectOverviewRemovalConfirmation?
    public private(set) var alert: SettingsProjectOverviewAlert?
    public private(set) var isPageFocused = false
    public private(set) var actionsFilesByMemberID: [String: SettingsProjectFileResult] = [:]
    public private(set) var savingActionsMemberIDs: Set<String> = []
    public private(set) var expandedScriptIDsByMemberID: [String: Set<String>] = [:]
    public private(set) var actionsErrorByMemberID: [String: String] = [:]

    private static let maxQueuedAlerts = 16
    @ObservationIgnored private var queuedAlerts: [SettingsProjectOverviewAlert] = []
    @ObservationIgnored private var lastScopeIdentity: String = ""
    @ObservationIgnored private var requestGeneration: UInt64 = 0
    @ObservationIgnored private var activeRefreshGeneration: UInt64?

    public init(
        client: any GoatCoreClientProtocol,
        scopeStore: SettingsScopeStore = SettingsScopeStore(),
        editing: SettingsProjectEditingModel? = nil,
        onLeavePage: @escaping @MainActor () -> Void = {}
    ) {
        self.editing = editing ?? SettingsProjectEditingModel(
            service: LiveSettingsProjectEditing(client: client), folders: LiveProjectFolderBrowsingClient(client: client)
        )
        self.client = client
        self.scopeStore = scopeStore
        self.onLeavePage = onLeavePage
        self.editing.onSaved = { [weak self] in
            guard let self else { return }
            await self.reloadSnapshotIfCurrent(generation: self.nextRequestGeneration(), loadActions: true)
        }
    }

    /// The shown checkouts this phone may change. A hub's other machines have to be paired directly first.
    public var editableMembers: [SettingsProjectOverviewMember] {
        selectedMembers.filter { canOperate(environmentID: $0.environmentID) }
    }

    /// Actions and folders choose what the computer runs, so its host also asks for settings:write.
    func canEditActions(_ member: SettingsProjectOverviewMember) -> Bool {
        guard let environment = environment(for: member.environmentID) else { return false }
        return environment.isConnected && environment.canOperate && environment.canWriteSettings
    }

    // MARK: - Derived Scope & Selection (RN settings-environment-filter.tsx + RouteScreen.tsx:88-94)

    public var selectedProjectKey: String? {
        scopeStore.selection.selectedProjectKey
    }

    /// RN `availableTargets`: connected environments.
    public var connectedEnvironments: [SettingsProjectOverviewEnvironment] {
        (snapshot?.environments ?? []).filter(\.isConnected)
    }

    /// RN `selectedTargets`: connected environments included in the Settings scope filter.
    public var selectedEnvironments: [SettingsProjectOverviewEnvironment] {
        let selection = scopeStore.selection
        return connectedEnvironments.filter { selection.includes($0.id) }
    }

    /// RN `selectableProjectGroups` (settings-environment-filter.tsx:131-138).
    public var selectableProjectGroups: [SettingsProjectGroup] {
        let selectedIDs = Set(selectedEnvironments.map(\.id))
        return (snapshot?.groups ?? []).compactMap { group in
            let hasSelectedMember = group.members.contains { selectedIDs.contains($0.environmentID) }
            guard hasSelectedMember else { return nil }
            return SettingsProjectGroup(key: group.key, label: group.label, archived: group.archived)
        }
    }

    public var selectedGroup: SettingsProjectOverviewGroup? {
        guard let key = selectedProjectKey else { return nil }
        return snapshot?.groups.first { $0.key == key }
    }

    /// RN `members`: selected group's members present on currently selected connected environments.
    public var selectedMembers: [SettingsProjectOverviewMember] {
        guard let group = selectedGroup else { return [] }
        let selectedIDs = Set(selectedEnvironments.map(\.id))
        return group.members.filter { selectedIDs.contains($0.environmentID) }
    }

    public var hasOtherMembers: Bool {
        guard let group = selectedGroup else { return false }
        return selectedMembers.count < group.members.count
    }

    public var displayName: String {
        guard let group = selectedGroup, let representative = selectedMembers.first else { return "" }
        return deriveProjectGroupLabel(groupKey: group.key, representative: representative, members: selectedMembers)
    }

    public var scopeIdentity: String {
        "\(selectedProjectKey ?? ""):\(selectedMembers.map(\.projectID).joined(separator: ","))"
    }

    /// Nil until edited; the field displays `draftName ?? displayName` (RN line 160, 354).
    /// Scoped per `scopeIdentity` to mirror RN's keyed remount (`SettingsProjectOverviewRouteScreen.tsx:117`).
    public var draftName: String? {
        get { draftNamesByScope[scopeIdentity] }
        set {
            let current = scopeIdentity
            if let newValue {
                draftNamesByScope[current] = newValue
            } else {
                draftNamesByScope.removeValue(forKey: current)
            }
        }
    }

    public var isSavingName: Bool {
        savingNameScopes.contains(scopeIdentity)
    }

    public var canSaveName: Bool {
        let trimmed = (draftName ?? displayName).trimmingCharacters(in: .whitespacesAndNewlines)
        return !isSavingName && !trimmed.isEmpty && trimmed != displayName
    }

    /// RN `offline` (SettingsProjectOverviewRouteScreen.tsx:181-184): any member of the whole group is offline.
    public var isOrganizeOffline: Bool {
        guard let group = selectedGroup else { return false }
        let connectedIDs = Set(connectedEnvironments.map(\.id))
        return group.members.contains { !connectedIDs.contains($0.environmentID) }
    }

    /// RN `canOrganize` (SettingsProjectOverviewRouteScreen.tsx:187-196).
    public var canOrganize: Bool {
        guard let group = selectedGroup else { return false }
        let connectedByID = Dictionary(connectedEnvironments.map { ($0.id, $0) }, uniquingKeysWith: { _, latest in latest })
        let allOperate = group.members.allSatisfy { member in
            guard let target = connectedByID[member.environmentID] else { return true }
            return target.canOperate
        }
        let allSupportOrg = group.members.allSatisfy { member in
            guard let target = connectedByID[member.environmentID] else { return true }
            return target.supportsProjectOrganization
        }
        return allOperate && allSupportOrg
    }

    /// RN `canRemoveGroup` (SettingsProjectOverviewRouteScreen.tsx:168-170).
    public var canRemoveSelectedMembers: Bool {
        !selectedMembers.isEmpty && selectedMembers.allSatisfy { canOperate(environmentID: $0.environmentID) }
    }

    public func environment(for environmentID: String) -> SettingsProjectOverviewEnvironment? {
        selectedEnvironments.first { $0.id == environmentID }
            ?? snapshot?.environments.first { $0.id == environmentID }
    }

    public func canOperate(environmentID: String) -> Bool {
        snapshot?.environments.first { $0.id == environmentID }?.canOperate ?? false
    }

    // MARK: - Lifecycle & Refresh

    public func setPageFocused(_ focused: Bool) {
        isPageFocused = focused
    }

    private func nextRequestGeneration() -> UInt64 {
        requestGeneration &+= 1
        return requestGeneration
    }

    private func applySnapshot(_ next: SettingsProjectOverviewSnapshot) {
        snapshot = next
        let current = scopeIdentity
        if current != lastScopeIdentity {
            if !lastScopeIdentity.isEmpty {
                draftNamesByScope.removeValue(forKey: lastScopeIdentity)
            }
            lastScopeIdentity = current
        }
    }

    private func reloadSnapshotIfCurrent(generation: UInt64, loadActions: Bool = false) async {
        guard requestGeneration == generation else { return }
        guard let refreshed = try? await client.loadProjectOverviewSnapshot(),
              requestGeneration == generation else { return }
        applySnapshot(refreshed)
        if loadActions {
            await loadActionsFilesForSelectedMembers(expectedGeneration: generation)
        }
    }

    /// Mirrors RN's `key={`${selectedProjectKey}:${members.map(m => m.id).join(",")}`}` remount behavior.
    public func syncScopeIdentity() {
        let current = scopeIdentity
        if current != lastScopeIdentity {
            if !lastScopeIdentity.isEmpty {
                draftNamesByScope.removeValue(forKey: lastScopeIdentity)
            }
            lastScopeIdentity = current
            _ = nextRequestGeneration()
        }
    }

    public func refresh() async {
        let generation = nextRequestGeneration()
        activeRefreshGeneration = generation
        isLoading = true
        loadError = nil
        defer {
            if activeRefreshGeneration == generation {
                isLoading = false
                activeRefreshGeneration = nil
            }
        }
        do {
            let loaded = try await client.loadProjectOverviewSnapshot()
            guard requestGeneration == generation else { return }
            applySnapshot(loaded)
            await loadActionsFilesForSelectedMembers(expectedGeneration: generation)
        } catch {
            guard requestGeneration == generation else { return }
            loadError = Self.visibleError(error)
        }
    }

    public func loadActionsFilesForSelectedMembers() async {
        await loadActionsFilesForSelectedMembers(expectedGeneration: requestGeneration)
    }

    private func loadActionsFilesForSelectedMembers(expectedGeneration: UInt64) async {
        for member in selectedMembers {
            guard requestGeneration == expectedGeneration else { return }
            guard let env = environment(for: member.environmentID) else { continue }
            let config = resolveProjectScriptConfiguration(environment: env, member: member)
            guard config.source == .unconfigured else { continue }
            guard env.canReadFilesystem, !member.workspaceRoot.isEmpty else {
                actionsFilesByMemberID[member.id] = SettingsProjectFileResult(status: .unreadable)
                continue
            }
            actionsFilesByMemberID[member.id] = SettingsProjectFileResult(status: .loading)
            do {
                let result = try await client.loadProjectOverviewActionsFile(
                    environmentID: member.environmentID,
                    workspaceRoot: member.workspaceRoot
                )
                guard requestGeneration == expectedGeneration else { return }
                actionsFilesByMemberID[member.id] = result
            } catch {
                guard requestGeneration == expectedGeneration else { return }
                actionsFilesByMemberID[member.id] = SettingsProjectFileResult(status: .unreadable)
            }
        }
    }

    // MARK: - Rename & Organize Mutations

    /// RN `saveName` (SettingsProjectOverviewRouteScreen.tsx:310-325): updates ONLY selected members.
    public func saveName() async {
        let saveScope = scopeIdentity
        let submittedDraft = draftNamesByScope[saveScope]
        let trimmed = (submittedDraft ?? displayName).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !savingNameScopes.contains(saveScope), !trimmed.isEmpty, trimmed != displayName else { return }
        let targets = selectedMembers
        guard !targets.isEmpty else { return }
        let generation = nextRequestGeneration()
        savingNameScopes.insert(saveScope)
        let update = SettingsProjectOverviewMemberUpdate(title: trimmed)
        let client = self.client
        var firstError: String?
        await withTaskGroup(of: (String, String?).self) { group in
            for member in targets {
                group.addTask {
                    do {
                        try await client.updateProjectOverviewMember(
                            environmentID: member.environmentID,
                            projectID: member.projectID,
                            update: update
                        )
                        return (member.title, nil)
                    } catch {
                        return (member.title, Self.visibleError(error))
                    }
                }
            }
            for await (_, failure) in group {
                if firstError == nil, let failure {
                    firstError = failure
                }
            }
        }
        savingNameScopes.remove(saveScope)
        if let firstError {
            presentAlert(SettingsProjectOverviewAlert(title: ProjectCopy.failedToUpdate, message: firstError))
        } else if draftNamesByScope[saveScope] == submittedDraft {
            draftNamesByScope.removeValue(forKey: saveScope)
        }
        await reloadSnapshotIfCurrent(generation: generation)
    }

    public func setPinned(_ pinned: Bool) async {
        await organize(SettingsProjectOverviewMemberUpdate(pinned: pinned))
    }

    public func setArchived(_ archived: Bool) async {
        await organize(SettingsProjectOverviewMemberUpdate(archived: archived))
    }

    /// RN `organize` (SettingsProjectOverviewRouteScreen.tsx:197-224): all group members sequentially, stopping on first failure.
    private func organize(_ update: SettingsProjectOverviewMemberUpdate) async {
        guard !isOrganizing, let group = selectedGroup, canOrganize, !isOrganizeOffline else { return }
        let generation = nextRequestGeneration()
        isOrganizing = true
        defer { isOrganizing = false }
        for member in group.members {
            if !canOperate(environmentID: member.environmentID) {
                presentAlert(SettingsProjectOverviewAlert(
                    title: ProjectCopy.failedToUpdate,
                    message: ProjectCopy.cannotChangeIt
                ))
                break
            }
            do {
                try await client.updateProjectOverviewMember(
                    environmentID: member.environmentID,
                    projectID: member.projectID,
                    update: update
                )
            } catch {
                presentAlert(SettingsProjectOverviewAlert(
                    title: ProjectCopy.failedToUpdateTitle(member.title),
                    message: Self.visibleError(error)
                ))
                break
            }
        }
        await reloadSnapshotIfCurrent(generation: generation)
    }

    // MARK: - Removal Lifecycle (RN SettingsProjectOverviewRouteScreen.tsx:60-87,228-308)

    public func requestRemovalForSelectedMembers() {
        let members = selectedMembers
        guard !members.isEmpty else { return }
        let unloaded = readUnloadedListedThreadCount(
            members: members,
            threads: snapshot?.threads ?? [],
            olderSettledByEnvironment: snapshot?.olderSettledByEnvironment
        )
        requestRemoval(members: members, unloadedThreadCount: unloaded)
    }

    public func requestCheckoutRemoval(_ member: SettingsProjectOverviewMember) {
        guard selectedMembers.contains(member) else { return }
        let unloaded = readUnloadedListedThreadCount(
            members: [member],
            threads: snapshot?.threads ?? [],
            olderSettledByEnvironment: snapshot?.olderSettledByEnvironment
        )
        requestRemoval(members: [member], unloadedThreadCount: unloaded)
    }

    /// P15C-08: `unloadedThreadCount` is required with no default so callers always pass real counts or `.unknown`.
    public func requestRemoval(
        members: [SettingsProjectOverviewMember],
        unloadedThreadCount: ProjectUnloadedThreadCount
    ) {
        guard !members.isEmpty else { return }
        guard checkRemovalAccess(members), startRemoval() else { return }
        let plan = SettingsProjectOverviewRemovalPlanner.plan(
            members: members,
            environments: selectedEnvironments,
            groupMemberCount: selectedMembers.count,
            hasOtherMembers: hasOtherMembers,
            displayName: displayName,
            threads: snapshot?.threads ?? [],
            unloadedThreadCount: unloadedThreadCount
        )
        let title = projectRemovalConfirmTitle(plan.targetKind)
        removalConfirmation = SettingsProjectOverviewRemovalConfirmation(
            projectKey: selectedProjectKey,
            members: members,
            targetKind: plan.targetKind,
            title: title,
            message: plan.confirmationMessage,
            confirmText: title
        )
    }

    public func cancelRemoval() {
        guard removalPending else { return }
        finishRemoval()
    }

    /// Snapshot-only state helper showing the in-flight removing UI without holding an open task.
    func markRemovingForSnapshot() {
        removalPending = true
        isRemoving = true
        removalConfirmation = nil
    }

    public func confirmRemoval() async {
        guard removalPending, let confirmation = removalConfirmation else { return }
        removalConfirmation = nil
        isRemoving = true
        defer { finishRemoval() }

        guard checkRemovalAccess(confirmation.members) else { return }
        let generation = nextRequestGeneration()
        for member in confirmation.members {
            guard checkRemovalAccess([member]) else { return }
            do {
                try await client.deleteProjectOverviewMember(
                    environmentID: member.environmentID,
                    projectID: member.projectID,
                    force: true
                )
            } catch {
                presentAlert(SettingsProjectOverviewAlert(
                    title: ProjectCopy.failedToRemoveTitle(member.title),
                    message: Self.visibleError(error)
                ))
                return
            }
            // RN lines 287-301: best-effort composer draft cleanup; failure does not abort removal.
            try? await client.clearProjectOverviewComposerDrafts(
                environmentID: member.environmentID,
                projectID: member.projectID
            )
        }

        await reloadSnapshotIfCurrent(generation: generation)
        if confirmation.targetKind == .project {
            finishProjectRemoval(projectKey: confirmation.projectKey)
        }
    }

    /// RN `finishProjectRemoval` (SettingsProjectOverviewRouteScreen.tsx:80-87).
    private func finishProjectRemoval(projectKey: String?) {
        guard scopeStore.selection.selectedProjectKey == projectKey else { return }
        if isPageFocused {
            onLeavePage()
        }
        scopeStore.selection.selectProject(nil)
    }

    private func startRemoval() -> Bool {
        guard !removalPending else { return false }
        removalPending = true
        return true
    }

    private func finishRemoval() {
        removalPending = false
        isRemoving = false
        removalConfirmation = nil
    }

    private func checkRemovalAccess(_ members: [SettingsProjectOverviewMember]) -> Bool {
        guard let denied = members.first(where: { !canOperate(environmentID: $0.environmentID) }) else {
            return true
        }
        let envLabel = environment(for: denied.environmentID)?.label ?? ProjectCopy.thisEnvironment
        presentAlert(SettingsProjectOverviewAlert(
            title: ProjectCopy.failedToRemove,
            message: ProjectCopy.cannotChangeProjects(in: envLabel)
        ))
        return false
    }

    // MARK: - Actions Section (RN ProjectActionsSettings.tsx:122-288)

    public func actionsPresentation(for member: SettingsProjectOverviewMember) -> SettingsProjectOverviewActionsPresentation? {
        guard let env = selectedEnvironments.first(where: { $0.id == member.environmentID }) else { return nil }
        let configuration = resolveProjectScriptConfiguration(environment: env, member: member)
        let file = actionsFilesByMemberID[member.id] ?? SettingsProjectFileResult(status: .unread)
        let effective = resolveProjectSetupScriptConfiguration(configuration: configuration, file: file)
        let optedOut = configuration.source == .projectOverride && configuration.scripts.isEmpty
        let inherited = projectScriptsInheritDefaults(environment: env, member: member)
        let sourceLabel: String
        if effective.source == .projectFile {
            sourceLabel = GoatL10n.sourceText("Repository setup from \(file.relativePath)")
        } else if inherited {
            sourceLabel = GoatL10n.sourceText("Inherited from environment defaults")
        } else {
            sourceLabel = GoatL10n.sourceText("Project")
        }
        let canTurnOff = !optedOut && !effective.scripts.isEmpty && (effective.source == .projectFile || inherited)
        let refusal: String?
        if !env.supportsProjectSettingsOverrides {
            refusal = GoatL10n.sourceText("Update this environment's server to change project actions.")
        } else if !env.canWriteSettings {
            refusal = GoatL10n.sourceText("This connection cannot change environment settings.")
        } else {
            refusal = nil
        }
        let notice: String?
        if configuration.source != .unconfigured || !effective.scripts.isEmpty {
            notice = nil
        } else {
            switch file.status {
            case .unread:
                notice = nil
            case .unreadable:
                notice = GoatL10n.sourceText("This connection cannot read this checkout's repository actions.")
            case .loading:
                notice = GoatL10n.sourceText("Loading repository actions…")
            case .missing:
                notice = GoatL10n.sourceText("No actions. This checkout has no goat.json.")
            case .invalid:
                notice = GoatL10n.sourceText("\(file.relativePath) is invalid, so its actions are ignored. Check the JSON syntax and icon values.")
            case .valid:
                notice = GoatL10n.sourceText("No actions. \(file.relativePath) declares no worktree setup action.")
            }
        }
        return SettingsProjectOverviewActionsPresentation(
            member: member,
            environment: env,
            effectiveScripts: effective.scripts,
            optedOut: optedOut,
            inherited: inherited,
            sourceLabel: sourceLabel,
            canTurnOff: canTurnOff,
            refusal: refusal,
            notice: notice,
            isSaving: savingActionsMemberIDs.contains(member.id),
            error: actionsErrorByMemberID[member.id]
        )
    }

    public func isScriptExpanded(memberID: String, scriptID: String) -> Bool {
        expandedScriptIDsByMemberID[memberID]?.contains(scriptID) ?? false
    }

    public func toggleScriptExpanded(memberID: String, scriptID: String) {
        var set = expandedScriptIDsByMemberID[memberID] ?? []
        if set.contains(scriptID) { set.remove(scriptID) } else { set.insert(scriptID) }
        expandedScriptIDsByMemberID[memberID] = set
    }

    public func updateActions(for member: SettingsProjectOverviewMember, change: SettingsProjectOverviewActionChange) async {
        guard !savingActionsMemberIDs.contains(member.id),
              let env = selectedEnvironments.first(where: { $0.id == member.environmentID }),
              env.supportsProjectSettingsOverrides,
              env.canWriteSettings else { return }
        let generation = nextRequestGeneration()
        savingActionsMemberIDs.insert(member.id)
        actionsErrorByMemberID[member.id] = nil
        defer { savingActionsMemberIDs.remove(member.id) }
        do {
            try await client.updateProjectOverviewActions(
                environmentID: member.environmentID,
                projectID: member.projectID,
                change: change
            )
            await reloadSnapshotIfCurrent(generation: generation, loadActions: true)
        } catch {
            actionsErrorByMemberID[member.id] = Self.visibleError(error)
        }
    }

    // MARK: - Alerts

    public func dismissAlert() {
        alert = queuedAlerts.isEmpty ? nil : queuedAlerts.removeFirst()
    }

    private func presentAlert(_ next: SettingsProjectOverviewAlert) {
        if alert == nil {
            alert = next
        } else {
            queuedAlerts = (queuedAlerts + [next]).suffix(Self.maxQueuedAlerts)
        }
    }

    private nonisolated static func visibleError(_ error: any Error) -> String {
        if let localized = error as? any LocalizedError, let text = localized.errorDescription, !text.isEmpty {
            return text
        }
        let text = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty ? ProjectCopy.genericError : text
    }
}
