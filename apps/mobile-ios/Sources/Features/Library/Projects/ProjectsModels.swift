import Foundation

// Wave 12C split for the 600-line charter cap. Behavior and names are unchanged.
// RN source of truth: origin/goat2 e9ddb6dbec.

// MARK: - Projects

public struct ManagedProjectMember: Sendable, Equatable, Codable, Identifiable {
    public var projectId: String
    public var environmentId: String
    public var environmentLabel: String?
    public var title: String
    public var workspaceRoot: String
    public var isOnline: Bool
    /// RN repositoryIdentity.canonicalKey. Nil skips the clone shortcut when a clone key is supplied.
    public var repositoryCanonicalKey: String?
    public var id: String { environmentId + ":" + projectId }

    public init(
        projectId: String,
        environmentId: String,
        environmentLabel: String? = nil,
        title: String,
        workspaceRoot: String,
        isOnline: Bool,
        repositoryCanonicalKey: String? = nil
    ) {
        self.projectId = projectId
        self.environmentId = environmentId
        self.environmentLabel = environmentLabel
        self.title = title
        self.workspaceRoot = workspaceRoot
        self.isOnline = isOnline
        self.repositoryCanonicalKey = repositoryCanonicalKey
    }
}

public enum ProjectThreadEnvMode: String, Sendable, Equatable, Codable, Hashable {
    case inherit
    case local
    case worktree
}

public enum ProjectWorktreeSubmoduleMode: String, Sendable, Equatable, Codable, Hashable {
    case inherit
    case recursive
    case topLevelOnly
    case skip
}

public struct ManagedProjectGroup: Identifiable, Sendable, Equatable, Codable {
    public var id: String
    public var displayName: String
    public var members: [ManagedProjectMember]
    public var groupMemberCount: Int
    public var hasOtherMembers: Bool
    public var isPinned: Bool
    public var isArchived: Bool
    public var canOrganize: Bool
    public var canOperate: Bool
    public var threadCount: Int?
    public var isScratch: Bool
    public var threadEnvMode: ProjectThreadEnvMode
    public var submoduleMode: ProjectWorktreeSubmoduleMode

    public init(
        id: String,
        displayName: String,
        members: [ManagedProjectMember],
        groupMemberCount: Int,
        hasOtherMembers: Bool,
        isPinned: Bool,
        isArchived: Bool,
        canOrganize: Bool,
        canOperate: Bool,
        threadCount: Int? = nil,
        isScratch: Bool = false,
        threadEnvMode: ProjectThreadEnvMode = .inherit,
        submoduleMode: ProjectWorktreeSubmoduleMode = .inherit
    ) {
        self.id = id
        self.displayName = displayName
        self.members = members
        self.groupMemberCount = groupMemberCount
        self.hasOtherMembers = hasOtherMembers
        self.isPinned = isPinned
        self.isArchived = isArchived
        self.canOrganize = canOrganize
        self.canOperate = canOperate
        self.threadCount = threadCount
        self.isScratch = isScratch
        self.threadEnvMode = threadEnvMode
        self.submoduleMode = submoduleMode
    }

    public var isOrganizeOffline: Bool { members.contains { !$0.isOnline } }
}

public enum ProjectRemovalTargetKind: String, Sendable, Equatable, Codable {
    case checkout
    case project
}

public struct ProjectRemovalThread: Sendable, Equatable {
    public var environmentID: String
    public var projectID: String
    public var isSubagent: Bool
    public var isSideChat: Bool

    public init(environmentID: String, projectID: String, isSubagent: Bool = false, isSideChat: Bool = false) {
        self.environmentID = environmentID
        self.projectID = projectID
        self.isSubagent = isSubagent
        self.isSideChat = isSideChat
    }
}

public enum ProjectUnloadedThreadCount: Sendable, Equatable {
    case known(Int)
    case unknown
}

public struct ProjectRemovalPlan: Sendable, Equatable {
    public var targetKind: ProjectRemovalTargetKind
    public var isWholeGroup: Bool
    public var threadCount: Int?
    public var confirmationMessage: String

    public init(targetKind: ProjectRemovalTargetKind, isWholeGroup: Bool, threadCount: Int?, confirmationMessage: String) {
        self.targetKind = targetKind
        self.isWholeGroup = isWholeGroup
        self.threadCount = threadCount
        self.confirmationMessage = confirmationMessage
    }
}

public struct ProjectRemovalConfirmation: Sendable, Equatable {
    public var groupID: String
    public var title: String
    public var message: String
    public var confirmButton: String

    public init(groupID: String, title: String, message: String, confirmButton: String) {
        self.groupID = groupID
        self.title = title
        self.message = message
        self.confirmButton = confirmButton
    }
}

public struct ProjectThreadEnvChoice: Identifiable, Sendable, Equatable {
    public var mode: ProjectThreadEnvMode
    public var label: String
    public var detail: String
    public var id: ProjectThreadEnvMode { mode }

    public init(mode: ProjectThreadEnvMode, label: String, detail: String) {
        self.mode = mode
        self.label = label
        self.detail = detail
    }
}

public struct ProjectSubmoduleChoice: Identifiable, Sendable, Equatable {
    public var mode: ProjectWorktreeSubmoduleMode
    public var label: String
    public var detail: String
    public var id: ProjectWorktreeSubmoduleMode { mode }

    public init(mode: ProjectWorktreeSubmoduleMode, label: String, detail: String) {
        self.mode = mode
        self.label = label
        self.detail = detail
    }
}

public protocol ProjectsManagerClient: Sendable {
    func loadProjects() async throws -> [ManagedProjectGroup]
    func loadEnvironments() async throws -> [AddProjectEnvironment]
    func setPinned(groupID: String, pinned: Bool) async throws
    func setArchived(groupID: String, archived: Bool) async throws
    func rename(groupID: String, title: String) async throws
    func remove(groupID: String) async throws
    func removeMembers(groupID: String, members: [ManagedProjectMember]) async throws
    func setThreadEnvMode(groupID: String, mode: ProjectThreadEnvMode) async throws
    func setSubmoduleMode(groupID: String, mode: ProjectWorktreeSubmoduleMode) async throws
    func addLocalProject(environmentID: String, path: String) async throws -> ManagedProjectGroup
    /// RN projectEnvironment.createNew: the host creates the folder and repository and reports a commit failure
    /// without failing the create (AddProjectScreen.tsx:768-781).
    func createNewProject(environmentID: String, name: String) async throws -> NewProjectCreation
    /// The accounts a computer can publish a new project with.
    func newProjectPublishTargets(environmentID: String) async throws -> [NewProjectPublishTarget]
    /// RN sourceControlEnvironment.publishRepository with visibility "private" (AddProjectScreen.tsx:782-799).
    func publishRepository(environmentID: String, cwd: String, providerID: String, repository: String) async throws
    /// RN waitForProject: the project once its create event reached this device, or nil after the timeout
    /// (AddProjectScreen.tsx:800-805).
    func waitForProject(environmentID: String, projectID: String, timeoutMs: Int) async -> ManagedProjectGroup?
    /// RN startProjectClone (projectClone.ts:49-58): starts a tracked clone; returns the host's project id.
    func startProjectClone(environmentID: String, projectID: String, title: String, remoteURL: String, destinationPath: String) async throws -> String
    func lookupRepository(environmentID: String, providerID: String, query: String) async throws -> AddProjectRepositoryRef
    func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String) async throws -> ManagedProjectGroup
}

public extension ProjectsManagerClient {
    /// Clients whose computers already carry them (`AddProjectEnvironment.newProjectPublishTargets`).
    func newProjectPublishTargets(environmentID: String) async throws -> [NewProjectPublishTarget] { [] }
}

public enum ProjectCopy {
    public static let failedToRemove = "Failed to remove project"
    public static let failedToUpdate = "Failed to update project"
    public static let cannotChangeIt = "This connection can no longer change it."
    public static let projectAlreadyExists = "Project already exists"
    public static let projectNotAdded = "Project not added"
    // RN: use-create-project.ts:241-244
    public static let projectAdded = "Project added"
    public static let enterPath = "Enter a project path."
    public static let windowsPath = "Windows-style paths are only supported on Windows environments."
    public static let relativePath = "Relative paths require an active project in this environment."
    public static let environmentUnavailable = "Environment unavailable"
    public static let environmentUnavailableBody = "Start or reconnect an environment before adding a project."
    public static let cannotClone = "This connection cannot clone projects."
    public static let cannotAdd = "This connection cannot add projects."
    public static let localFolder = "Local folder"
    public static let browseFolder = "Browse a folder on disk"
    public static let newProject = "New project"
    public static let newProjectSubtitle = "Start a new Git repository from a name"
    public static let gitURL = "Git URL"
    public static let gitURLSubtitle = "Clone from a remote URL"
    public static func cannotChangeProjects(in env: String) -> String {
        "This connection cannot change projects in \(env)."
    }
    public static func stillArchived(_ title: String) -> String {
        "\(title) is still archived. Try again later."
    }
    public static func notAddedBody(workspaceRoot: String) -> String {
        "This connection cannot add projects right now. Any existing files remain at \(workspaceRoot)."
    }
    public static func failedToUpdateTitle(_ title: String) -> String {
        "Failed to update \"\(title)\""
    }
    public static func failedToRemoveTitle(_ title: String) -> String {
        "Failed to remove \"\(title)\""
    }
    public static let genericError = "An error occurred."
    public static let thisEnvironment = "this environment"
}

// RN: packages/client-runtime/src/state/projectRemoval.ts:33-84
public func planProjectRemoval(
    members: [ManagedProjectMember],
    groupMemberCount: Int,
    hasOtherMembers: Bool,
    displayName: String,
    threads: [ProjectRemovalThread],
    unloadedThreadCount: ProjectUnloadedThreadCount = .known(0)
) -> ProjectRemovalPlan {
    let memberKeys = Set(members.map { "\($0.environmentId):\($0.projectId)" })
    let loadedThreadCount = threads.filter { thread in
        memberKeys.contains("\(thread.environmentID):\(thread.projectID)") && !thread.isSubagent && !thread.isSideChat
    }.count
    let threadCount: Int? = switch unloadedThreadCount {
    case .unknown: nil
    case .known(let extra): loadedThreadCount + extra
    }
    let isWholeGroup = members.count == groupMemberCount
    let targetKind: ProjectRemovalTargetKind = (hasOtherMembers || !isWholeGroup) ? .checkout : .project
    let single = members.count == 1 ? members.first : nil
    let targetLabel = single?.title ?? displayName
    let kindWord = targetKind.rawValue
    let question: String
    if threadCount == nil {
        question = "Remove \(kindWord) \"\(targetLabel)\" and delete its threads?"
    } else if let threadCount, threadCount > 0 {
        question = "Remove \(kindWord) \"\(targetLabel)\" and delete its \(threadCount) thread\(threadCount == 1 ? "" : "s")?"
    } else {
        question = "Remove \(kindWord) \"\(targetLabel)\"?"
    }
    var lines = [question]
    if let single {
        lines.append("Path: \(single.workspaceRoot)")
        if let label = single.environmentLabel, !label.isEmpty {
            lines.append("Environment: \(label)")
        }
    } else {
        lines.append("This removes \(members.count) grouped project entries.")
    }
    if threadCount == nil || threadCount ?? 0 > 0 {
        lines.append("Those threads and any archived threads are deleted from GOAT. Provider sessions are kept.")
    } else {
        lines.append("Any archived threads are deleted from GOAT. Provider sessions are kept.")
    }
    if isWholeGroup && !hasOtherMembers {
        lines.append("This removes only the project entries, not the files on disk.")
    } else {
        lines.append("Other entries in this grouped project are unaffected.")
    }
    lines.append("This action cannot be undone.")
    return ProjectRemovalPlan(
        targetKind: targetKind,
        isWholeGroup: isWholeGroup,
        threadCount: threadCount,
        confirmationMessage: lines.joined(separator: "\n")
    )
}

// RN: apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:259-261
public func projectRemovalConfirmTitle(_ kind: ProjectRemovalTargetKind) -> String {
    kind == .checkout ? "Remove checkout" : "Remove project"
}

// RN: apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:457-463
public func projectDangerRowLabel(hasOtherMembers: Bool, checkoutCount: Int) -> String {
    if hasOtherMembers { return "Remove checkout" }
    if checkoutCount > 1 { return "Remove this project everywhere" }
    return "Remove project"
}

// RN: apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:464-474
public func projectDangerRowDescription(hasOtherMembers: Bool, checkoutCount: Int) -> String {
    if hasOtherMembers {
        return "Deletes the selected machine's checkout entries and their threads. Other machines and files on disk are not touched."
    }
    if checkoutCount > 1 {
        return "Deletes all \(checkoutCount) checkout entries and their threads on every machine. Files on disk are not touched."
    }
    return "Deletes the project entry and its threads. Files on disk are not touched."
}

// RN: apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:377-392
public func projectPinSubtitle(offline: Bool) -> String {
    offline
        ? "Connect every machine with this project to change this."
        : "Pinned projects come first in project pickers."
}

public func projectArchiveLabel(isArchived: Bool) -> String {
    isArchived ? "Unarchive project" : "Archive project"
}

public func projectArchiveDescription(isArchived: Bool) -> String {
    isArchived
        ? "Hidden from project pickers. Threads and files are kept."
        : "Hides the project from project pickers. Threads and files are kept."
}

// RN: apps/mobile/src/features/settings/SettingsServerControlsRouteScreen.tsx:140-144 and :381-383
public func availableProjectThreadEnvModes(projectSelected: Bool) -> [ProjectThreadEnvChoice] {
    let all = [
        ProjectThreadEnvChoice(mode: .inherit, label: "Inherit", detail: "Use the repository's goat.json, or Local."),
        ProjectThreadEnvChoice(mode: .local, label: "Local", detail: "Start new threads in the existing workspace."),
        ProjectThreadEnvChoice(mode: .worktree, label: "New worktree", detail: "Give each new thread a separate checkout."),
    ]
    return projectSelected ? all.filter { $0.mode != .inherit } : all
}

public func effectiveProjectThreadEnvMode(_ mode: ProjectThreadEnvMode, isScratch: Bool) -> ProjectThreadEnvMode {
    isScratch ? .local : mode
}

// RN: apps/mobile/src/features/settings/SettingsServerControlsRouteScreen.tsx:134-138 and :406-407
public func availableProjectWorktreeSubmoduleModes(projectSelected: Bool) -> [ProjectSubmoduleChoice] {
    let all = [
        ProjectSubmoduleChoice(mode: .inherit, label: "Inherit", detail: "Use the repository's goat.json, or initialize recursively."),
        ProjectSubmoduleChoice(mode: .recursive, label: "Recursive", detail: "Initialize nested submodules too."),
        ProjectSubmoduleChoice(mode: .topLevelOnly, label: "Top level only", detail: "Skip submodules declared inside other submodules."),
        ProjectSubmoduleChoice(mode: .skip, label: "Skip", detail: "Leave submodules empty for a setup script."),
    ]
    return projectSelected ? all.filter { $0.mode != .inherit } : all
}
