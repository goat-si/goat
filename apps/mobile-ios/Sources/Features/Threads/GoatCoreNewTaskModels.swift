import Foundation

/// RN `NO_PROJECT_START_LOCATION_ID` (`lib/initialThreadProject.ts:3`): the no-project draft starts in the home folder.
public let newTaskNoProjectStartLocationID = "goat2-folder:~"

/// A machine a new thread can start on (RN saved connections + `workspaceConnections`, `NewTaskContextPickerScreens.tsx:275-355`).
public struct NewTaskEnvironmentOption: Identifiable, Sendable, Equatable, Hashable, Codable {
    public enum Kind: String, Sendable, Equatable, Hashable, Codable {
        case laptop
        case desktop
        case server
        case cloud
    }

    public let id: String
    public var label: String
    public var kind: Kind
    public var phase: ComposerConnectionPhase
    /// RN operate scope (`NewTaskDraftScreen.tsx:777-797`): a connected machine without it cannot start threads.
    public var canOperate: Bool
    /// RN `AuthSourceControlWriteScope` (`NewTaskContextPickerScreens.tsx:368-371`): needed to check out a branch.
    public var canWriteSourceControl: Bool
    public var isDefault: Bool

    public init(
        id: String,
        label: String,
        kind: Kind = .desktop,
        phase: ComposerConnectionPhase = .connected,
        canOperate: Bool = true,
        canWriteSourceControl: Bool = true,
        isDefault: Bool = false
    ) {
        self.id = id
        self.label = label
        self.kind = kind
        self.phase = phase
        self.canOperate = canOperate
        self.canWriteSourceControl = canWriteSourceControl
        self.isDefault = isDefault
    }

    public var isConnected: Bool { phase == .connected }
}

/// A project checkout on one machine (RN `EnvironmentProject`).
public struct NewTaskProjectOption: Identifiable, Sendable, Equatable, Hashable, Codable {
    public enum CloneState: String, Sendable, Equatable, Hashable, Codable {
        case none
        case cloning
        case failed
    }

    public let id: String
    public let environmentId: String
    public var title: String
    public var workspaceRoot: String
    public var isGitRepository: Bool
    /// Repository identity (`owner/name`, lowercased) used to match prompt links and other machines' checkouts.
    public var repositoryIdentity: String?
    public var isPinned: Bool
    public var isScratch: Bool
    public var isArchived: Bool
    public var cloneState: CloneState
    /// The model the project prefers for new threads (RN project default, `new-task-flow-provider.tsx:376-391`).
    public var defaultModelID: String?
    /// The project's own Local or New worktree default; nil when it has none, which starts in Local (web
    /// newThreadDraft.ts:204-215).
    public var defaultWorkspaceMode: NewTaskWorkspaceMode?

    public init(
        id: String,
        environmentId: String,
        title: String,
        workspaceRoot: String,
        isGitRepository: Bool = true,
        repositoryIdentity: String? = nil,
        isPinned: Bool = false,
        isScratch: Bool = false,
        isArchived: Bool = false,
        cloneState: CloneState = .none,
        defaultModelID: String? = nil,
        defaultWorkspaceMode: NewTaskWorkspaceMode? = nil
    ) {
        self.id = id
        self.environmentId = environmentId
        self.title = title
        self.workspaceRoot = workspaceRoot
        self.isGitRepository = isGitRepository
        self.repositoryIdentity = repositoryIdentity
        self.isPinned = isPinned
        self.isScratch = isScratch
        self.isArchived = isArchived
        self.cloneState = cloneState
        self.defaultModelID = defaultModelID
        self.defaultWorkspaceMode = defaultWorkspaceMode
    }
}

/// The models a machine offers for a new thread, with the picker traits for each.
public struct NewTaskEnvironmentModels: Sendable, Equatable {
    public var models: [ComposerModelOption]
    public var traits: [String: ComposerModelTraits]

    public init(models: [ComposerModelOption] = [], traits: [String: ComposerModelTraits] = [:]) {
        self.models = models
        self.traits = traits
    }
}

/// Everything the new-task screens list, as one snapshot of the paired machines.
public struct NewTaskContextSnapshot: Sendable, Equatable {
    public var environments: [NewTaskEnvironmentOption]
    public var projects: [NewTaskProjectOption]
    public var modelsByEnvironment: [String: NewTaskEnvironmentModels]
    /// Whether the host can import draft attachments. The attach control stays hidden while this is false.
    public var supportsAttachmentImport: Bool
    /// RN attachment count limit per provider; nil when the host gives none.
    public var maxAttachments: Int?
    /// The first machine did not answer yet, or a connected one did not send its projects yet. Links wait for that.
    public var isAwaitingMachines: Bool

    public init(
        environments: [NewTaskEnvironmentOption] = [],
        projects: [NewTaskProjectOption] = [],
        modelsByEnvironment: [String: NewTaskEnvironmentModels] = [:],
        supportsAttachmentImport: Bool = false,
        maxAttachments: Int? = nil,
        isAwaitingMachines: Bool = false
    ) {
        self.environments = environments
        self.projects = projects
        self.modelsByEnvironment = modelsByEnvironment
        self.supportsAttachmentImport = supportsAttachmentImport
        self.maxAttachments = maxAttachments
        self.isAwaitingMachines = isAwaitingMachines
    }

    public func environment(_ id: String?) -> NewTaskEnvironmentOption? {
        guard let id else { return nil }
        return environments.first { $0.id == id }
    }

    public func project(environmentId: String?, projectId: String?) -> NewTaskProjectOption? {
        guard let environmentId, let projectId else { return nil }
        return projects.first { $0.environmentId == environmentId && $0.id == projectId }
    }
}

/// A Git ref (RN `VcsRef`).
public struct NewTaskBranchRef: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var name: String
    public var isRemote: Bool
    public var remoteName: String?
    public var upstreamRef: String?
    public var current: Bool
    public var worktreePath: String?
    public var isDefault: Bool

    public var id: String { (isRemote ? "remote:" : "local:") + name }

    public init(
        name: String,
        isRemote: Bool = false,
        remoteName: String? = nil,
        upstreamRef: String? = nil,
        current: Bool = false,
        worktreePath: String? = nil,
        isDefault: Bool = false
    ) {
        self.name = name
        self.isRemote = isRemote
        self.remoteName = remoteName
        self.upstreamRef = upstreamRef
        self.current = current
        self.worktreePath = worktreePath
        self.isDefault = isDefault
    }
}

public enum NewTaskRefKind: String, Sendable, Equatable, Codable {
    case local
    case remote
    case all
}

/// One page of RN `vcsEnvironment.readRefs` (`VcsListRefsResult`).
public struct NewTaskBranchPage: Sendable, Equatable {
    public var refs: [NewTaskBranchRef]
    public var nextCursor: Int?
    /// nil when the host does not say (older servers); worktree reuse then refuses (`checkout-new-task-branch.ts:58-66`).
    public var isAtRepositoryRoot: Bool?

    public init(refs: [NewTaskBranchRef], nextCursor: Int? = nil, isAtRepositoryRoot: Bool? = true) {
        self.refs = refs
        self.nextCursor = nextCursor
        self.isAtRepositoryRoot = isAtRepositoryRoot
    }
}

/// Local folder or a new worktree, with the branch it starts from (RN workspace selection).
public struct NewTaskWorkspaceSelection: Sendable, Equatable, Hashable, Codable {
    public var mode: NewTaskWorkspaceMode
    public var branch: NewTaskBranchRef?
    /// An existing worktree the thread reuses (RN `Worktree` label); nil for Local or a new worktree.
    public var worktreePath: String?
    /// RN `Start from remote` in worktree mode.
    public var startFromOrigin: Bool

    public init(mode: NewTaskWorkspaceMode = .local, branch: NewTaskBranchRef? = nil, worktreePath: String? = nil, startFromOrigin: Bool = false) {
        self.mode = mode
        self.branch = branch
        self.worktreePath = worktreePath
        self.startFromOrigin = startFromOrigin
    }
}

/// Where a no-project or folder-path thread starts (RN `projectEnvironment.openScratch`, `NewTaskRouteScreen.tsx:517-537`).
public struct NewTaskStartLocation: Sendable, Equatable, Hashable, Codable {
    public var environmentId: String
    public var projectId: String
    public var cwd: String

    public init(environmentId: String, projectId: String, cwd: String) {
        self.environmentId = environmentId
        self.projectId = projectId
        self.cwd = cwd
    }
}

/// The pending first message of a new thread (RN `buildPendingTaskMessage` + `enqueueThreadOutboxMessage`,
/// `NewTaskDraftScreen.tsx:883-944`). Ids are made on the device and kept for retries, so a repeated enqueue of
/// the same `messageId` adds nothing.
public struct NewTaskEnqueueRequest: Sendable, Equatable {
    public var threadId: String
    public var commandId: String
    public var messageId: String
    public var createdAt: Date
    public var environmentId: String
    public var projectId: String
    public var cwd: String?
    public var workspace: NewTaskWorkspaceSelection
    /// The branch checked out in the project folder when the thread starts locally (RN `currentCheckoutBranch`).
    public var currentCheckoutBranch: String?
    public var configuration: ComposerConfiguration
    public var text: String
    public var attachments: [ComposerAttachmentItem]

    public init(
        threadId: String,
        commandId: String,
        messageId: String,
        createdAt: Date,
        environmentId: String,
        projectId: String,
        cwd: String?,
        workspace: NewTaskWorkspaceSelection,
        currentCheckoutBranch: String?,
        configuration: ComposerConfiguration,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) {
        self.threadId = threadId
        self.commandId = commandId
        self.messageId = messageId
        self.createdAt = createdAt
        self.environmentId = environmentId
        self.projectId = projectId
        self.cwd = cwd
        self.workspace = workspace
        self.currentCheckoutBranch = currentCheckoutBranch
        self.configuration = configuration
        self.text = text
        self.attachments = attachments
    }
}

/// A pending new-thread creation sitting in the durable outbox (RN `QueuedThreadMessage` with `creation`,
/// `pending-new-tasks-model.ts:17-30`).
public struct NewTaskPendingCreation: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { outboxEntryID }
    public var messageId: String
    public var outboxEntryID: String
    public var threadRef: GoatThreadRef
    public var environmentId: String
    public var projectId: String
    public var projectTitle: String?
    public var cwd: String?
    public var branch: String?
    public var text: String
    public var attachmentCount: Int
    public var createdAt: Date
    public var status: OutboxEntryStatus
    public var waitReason: OutboxMessageWaitReason?

    public init(
        messageId: String,
        outboxEntryID: String,
        threadRef: GoatThreadRef,
        environmentId: String,
        projectId: String,
        projectTitle: String? = nil,
        cwd: String? = nil,
        branch: String? = nil,
        text: String,
        attachmentCount: Int = 0,
        createdAt: Date,
        status: OutboxEntryStatus = .queued,
        waitReason: OutboxMessageWaitReason? = nil
    ) {
        self.messageId = messageId
        self.outboxEntryID = outboxEntryID
        self.threadRef = threadRef
        self.environmentId = environmentId
        self.projectId = projectId
        self.projectTitle = projectTitle
        self.cwd = cwd
        self.branch = branch
        self.text = text
        self.attachmentCount = attachmentCount
        self.createdAt = createdAt
        self.status = status
        self.waitReason = waitReason
    }
}
