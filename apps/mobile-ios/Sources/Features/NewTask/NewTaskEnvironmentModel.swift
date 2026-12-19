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
        case .online: return "Online"
        case .connecting: return "Connecting"
        case .offline: return "Offline"
        case .switchedOff: return "Switched off"
        case .updateNeeded: return "Needs a GOAT 2 update"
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

    public init(
        id: String,
        label: String,
        kind: NewTaskEnvironmentOption.Kind,
        symbolName: String,
        status: NewTaskEnvironmentStatus,
        isSelected: Bool,
        isSwitching: Bool,
        isDisabled: Bool
    ) {
        self.id = id
        self.label = label
        self.kind = kind
        self.symbolName = symbolName
        self.status = status
        self.statusLabel = status.label
        self.isSelected = isSelected
        self.isSwitching = isSwitching
        self.isDisabled = isDisabled
    }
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
        activeRecord: NewTaskDraftRecord?
    ) -> [NewTaskEnvironmentOption] {
        let selectedProject = activeRecord.flatMap {
            context.project(environmentId: $0.environmentId, projectId: $0.projectId)
        }
        if isScratchOrStartLocationDraft(record: activeRecord, selectedProject: selectedProject) {
            return context.environments.filter(\.isConnected)
        }

        let selectedRepoKey = normalizedNewTaskRepositoryIdentity(selectedProject?.repositoryIdentity)
        let selectedBasename = selectedProject.flatMap { newTaskWorkspaceFolderName($0.workspaceRoot) }
        let selectedTitle = selectedProject?.title
        let environmentsById = Dictionary(uniqueKeysWithValues: context.environments.map { ($0.id, $0) })

        func hostsSelectedRepository(_ project: NewTaskProjectOption) -> Bool {
            guard !project.isArchived, !project.isScratch,
                  managedWorktreeSourceFolder(project.workspaceRoot) == nil else {
                return false
            }
            if selectedRepoKey == nil && selectedBasename == nil {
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
                  !seen.contains(project.environmentId),
                  let environment = environmentsById[project.environmentId] else {
                continue
            }
            seen.insert(project.environmentId)
            result.append(environment)
        }
        return result
    }

    public static func buildRows(
        context: NewTaskContextSnapshot?,
        activeRecord: NewTaskDraftRecord?,
        switchingToEnvironmentId: String?
    ) -> [NewTaskEnvironmentPickerRow] {
        guard let context else { return [] }
        let selectedEnvironmentId = activeRecord?.environmentId
        let isSwitchingAny = switchingToEnvironmentId != nil
        return options(context: context, activeRecord: activeRecord).map { env in
            NewTaskEnvironmentPickerRow(
                id: env.id,
                label: env.label,
                kind: env.kind,
                symbolName: symbolName(for: env.kind),
                status: NewTaskEnvironmentStatus(environment: env),
                isSelected: env.id == selectedEnvironmentId,
                isSwitching: env.id == switchingToEnvironmentId,
                isDisabled: isSwitchingAny
            )
        }
    }
}
