import Foundation

/// Machine status labels matching RN `fleetMachineStatusText` (`NewTaskContextPickerScreens.tsx:71-84`).
public enum NewTaskEnvironmentStatus: String, CaseIterable, Sendable, Equatable, Hashable {
    case online
    case connecting
    case offline
    case switchedOff
    case updateNeeded

    public var label: String {
        switch self {
        case .online: return GoatL10n.sourceText("Online")
        case .connecting: return GoatL10n.sourceText("Connecting")
        case .offline: return GoatL10n.sourceText("Offline")
        case .switchedOff: return GoatL10n.sourceText("Switched off")
        case .updateNeeded: return GoatL10n.sourceText("Needs a GOAT 2 update")
        }
    }

    public init(environment: NewTaskEnvironmentOption) {
        switch environment.phase {
        case .connected:
            self = environment.canOperate ? .online : .switchedOff
        case .connecting, .reconnecting:
            self = .connecting
        case .offline:
            self = .offline
        case .refused:
            self = .updateNeeded
        }
    }
}

public struct NewTaskEnvironmentPickerRow: Identifiable, Sendable, Equatable {
    public let id: String
    public let label: String
    public let kind: NewTaskEnvironmentOption.Kind
    public let symbolName: String
    public let status: NewTaskEnvironmentStatus
    public let statusLabel: String
    public let isSelected: Bool
    public let isSwitching: Bool
    public let isDisabled: Bool
    public let isFleet: Bool
    public let viaLabel: String?
    public let canReconnect: Bool

    public init(
        id: String,
        label: String,
        kind: NewTaskEnvironmentOption.Kind,
        symbolName: String,
        status: NewTaskEnvironmentStatus,
        isSelected: Bool,
        isSwitching: Bool,
        isDisabled: Bool,
        isFleet: Bool = false,
        viaLabel: String? = nil,
        canReconnect: Bool = false
    ) {
        self.id = id
        self.label = label
        self.kind = kind
        self.symbolName = symbolName
        self.status = status
        let baseStatusLabel = (!isFleet && status == .online) ? GoatL10n.sourceText("Connected") : status.label
        if let viaLabel, !viaLabel.isEmpty {
            self.statusLabel = GoatL10n.sourceText("\(baseStatusLabel) · via \(viaLabel)")
        } else {
            self.statusLabel = baseStatusLabel
        }
        self.isSelected = isSelected
        self.isSwitching = isSwitching
        self.isDisabled = isDisabled
        self.isFleet = isFleet
        self.viaLabel = viaLabel
        self.canReconnect = canReconnect
    }
}

/// RN `matchCarriedFleetProject` (`new-task-project-selection.ts:98-125`): the one project on a fleet machine that
/// carries the draft's project there, or nil for a person's choice. The same repository when exactly one project there
/// has it (several: the one in a folder of the same name), else a unique folder-name match among projects that name no
/// other repository. Never by title, and never the first of several.
public func matchCarriedNewTaskFleetProject(
    projectsOnTarget: [NewTaskProjectOption],
    selectedProject: NewTaskProjectOption?
) -> NewTaskProjectOption? {
    guard let selectedProject else { return nil }
    let carriedKey = normalizedNewTaskRepositoryIdentity(selectedProject.repositoryIdentity)
    let folder = newTaskWorkspaceFolderName(selectedProject.workspaceRoot)
    func sameFolder(_ project: NewTaskProjectOption) -> Bool {
        folder != nil && newTaskWorkspaceFolderName(project.workspaceRoot) == folder
    }
    if let carriedKey {
        let byKey = projectsOnTarget.filter { normalizedNewTaskRepositoryIdentity($0.repositoryIdentity) == carriedKey }
        if byKey.count == 1 { return byKey[0] }
        if byKey.count > 1 {
            let byFolder = byKey.filter(sameFolder)
            return byFolder.count == 1 ? byFolder[0] : nil
        }
    }
    let byFolder = projectsOnTarget.filter {
        sameFolder($0) && (carriedKey == nil || normalizedNewTaskRepositoryIdentity($0.repositoryIdentity) == nil)
    }
    return byFolder.count == 1 ? byFolder[0] : nil
}

/// RN `resolveEnvironmentProjectMatch` (`new-task-project-selection.ts:49-90`):
/// finds the matching checkout on a target machine by repositoryIdentity, then folder basename, then title,
/// never matching two projects that have different known repository identities.
public func resolveNewTaskEnvironmentProjectMatch(
    projectsOnTarget: [NewTaskProjectOption],
    selectedProject: NewTaskProjectOption?
) -> NewTaskProjectOption? {
    let candidates = projectsOnTarget.filter {
        !$0.isArchived && !$0.isScratch && managedWorktreeSourceFolder($0.workspaceRoot) == nil
    }
    guard !candidates.isEmpty else { return nil }

    let selectedRepoKey = normalizedNewTaskRepositoryIdentity(selectedProject?.repositoryIdentity)
    let selectedBasename = selectedProject.flatMap { newTaskWorkspaceFolderName($0.workspaceRoot) }
    let selectedTitle = selectedProject?.title

    func isKnownMismatch(_ candidate: NewTaskProjectOption) -> Bool {
        guard let selectedRepoKey,
              let candidateRepoKey = normalizedNewTaskRepositoryIdentity(candidate.repositoryIdentity) else {
            return false
        }
        return candidateRepoKey != selectedRepoKey
    }

    if let selectedRepoKey,
       let byRepo = candidates.first(where: {
           normalizedNewTaskRepositoryIdentity($0.repositoryIdentity) == selectedRepoKey
       }) {
        return byRepo
    }

    if let selectedBasename,
       let byFolder = candidates.first(where: {
           !isKnownMismatch($0) && newTaskWorkspaceFolderName($0.workspaceRoot) == selectedBasename
       }) {
        return byFolder
    }

    if let selectedTitle {
        if let byExactTitle = candidates.first(where: { !isKnownMismatch($0) && $0.title == selectedTitle }) {
            return byExactTitle
        }
        if let byCaseInsensitiveTitle = candidates.first(where: {
            !isKnownMismatch($0) && $0.title.caseInsensitiveCompare(selectedTitle) == .orderedSame
        }) {
            return byCaseInsensitiveTitle
        }
    }

    return candidates.first
}

/// Pure paired-machine filtering and row presentation for `NewTaskEnvironmentScreen`
/// (RN `new-task-environment-options.ts`).
public enum NewTaskEnvironmentPickerModel {
    public static func symbolName(for kind: NewTaskEnvironmentOption.Kind) -> String {
        switch kind {
        case .laptop: return "laptopcomputer"
        case .desktop: return "desktopcomputer"
        case .server: return "server.rack"
        case .cloud: return "cloud"
        }
    }

    public static func isScratchOrStartLocationDraft(
        record: NewTaskDraftRecord?,
        selectedProject: NewTaskProjectOption?
    ) -> Bool {
        guard let record else { return false }
        if record.projectId == newTaskNoProjectStartLocationID { return true }
        if record.projectId?.hasPrefix(newTaskFolderStartLocationPrefix) == true { return true }
        return selectedProject?.isScratch == true
    }

    /// RN `newTaskEnvironmentOptions` (`new-task-environment-options.ts:14-74`) for paired machines.
    public static func options(
        context: NewTaskContextSnapshot,
        activeRecord: NewTaskDraftRecord?,
        fleetEnvironmentIds: Set<String> = []
    ) -> [NewTaskEnvironmentOption] {
        let selectedProject = activeRecord.flatMap {
            context.project(environmentId: $0.environmentId, projectId: $0.projectId)
        }
        // RN lists every machine of the paired hosts' fleets, whatever projects it has (they load when it is picked),
        // after the paired machines (`new-task-environment-options.ts:24-34, 78-90`).
        let fleet = context.environments.filter { fleetEnvironmentIds.contains($0.id) }
        if isScratchOrStartLocationDraft(record: activeRecord, selectedProject: selectedProject) {
            return context.environments.filter { $0.isConnected && !fleetEnvironmentIds.contains($0.id) } + fleet
        }
        // While a fleet machine runs the draft, every paired machine is offered: the repository may be on none of them.
        let draftOnFleet = activeRecord?.environmentId.map(fleetEnvironmentIds.contains) ?? false

        let selectedRepoKey = normalizedNewTaskRepositoryIdentity(selectedProject?.repositoryIdentity)
        let selectedBasename = selectedProject.flatMap { newTaskWorkspaceFolderName($0.workspaceRoot) }
        let selectedTitle = selectedProject?.title
        let environmentsById = Dictionary(context.environments.map { ($0.id, $0) }, uniquingKeysWith: { _, latest in latest })

        func hostsSelectedRepository(_ project: NewTaskProjectOption) -> Bool {
            guard !project.isArchived, !project.isScratch,
                  managedWorktreeSourceFolder(project.workspaceRoot) == nil else {
                return false
            }
            if draftOnFleet || (selectedRepoKey == nil && selectedBasename == nil) {
                return true
            }
            let projectRepoKey = normalizedNewTaskRepositoryIdentity(project.repositoryIdentity)
            if let selectedRepoKey, let projectRepoKey {
                return projectRepoKey == selectedRepoKey
            }
            let matchesFolder = selectedBasename != nil
                && newTaskWorkspaceFolderName(project.workspaceRoot) == selectedBasename
            let matchesTitle = selectedTitle != nil && project.title == selectedTitle
            return matchesFolder || matchesTitle
        }

        var seen = Set<String>()
        var result: [NewTaskEnvironmentOption] = []
        for project in context.projects {
            guard hostsSelectedRepository(project),
                  !fleetEnvironmentIds.contains(project.environmentId),
                  !seen.contains(project.environmentId),
                  let environment = environmentsById[project.environmentId] else {
                continue
            }
            seen.insert(project.environmentId)
            result.append(environment)
        }
        return result + fleet
    }

    public static func buildRows(
        context: NewTaskContextSnapshot?,
        activeRecord: NewTaskDraftRecord?,
        switchingToEnvironmentId: String?,
        fleetClient: (any GoatCoreNewTaskFleetClient)? = nil
    ) -> [NewTaskEnvironmentPickerRow] {
        guard let context else { return [] }
        let selectedEnvironmentId = activeRecord?.environmentId
        let isSwitchingAny = switchingToEnvironmentId != nil
        let fleetIds = Set(context.environments.map(\.id).filter { fleetClient?.fleetTarget(environmentId: $0) != nil })
        return options(context: context, activeRecord: activeRecord, fleetEnvironmentIds: fleetIds).map { env in
            let status = NewTaskEnvironmentStatus(environment: env)
            let fleetTarget = fleetClient?.fleetTarget(environmentId: env.id)
            let isFleet = fleetTarget != nil
            let viaLabel = fleetTarget.flatMap { context.environment($0.transportEnvironmentId)?.label }
            let isSelectable = !isFleet || status == .online
            let canReconnect = !isFleet && status != .online
            return NewTaskEnvironmentPickerRow(
                id: env.id,
                label: env.label,
                kind: env.kind,
                symbolName: symbolName(for: env.kind),
                status: status,
                isSelected: env.id == selectedEnvironmentId,
                isSwitching: env.id == switchingToEnvironmentId,
                isDisabled: isSwitchingAny || !isSelectable,
                isFleet: isFleet,
                viaLabel: viaLabel,
                canReconnect: canReconnect
            )
        }
    }
}
