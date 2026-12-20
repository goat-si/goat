import Foundation

// MARK: - Thread Review Models (aligned with RN `apps/mobile/src/features/review/reviewModel.ts`)

public enum ThreadReviewSectionKind: String, Sendable, Equatable, Hashable, Codable {
    case turn
    case workingTree = "working-tree"
    case staged
    case unstaged
    case branchRange = "branch-range"
}

public struct ThreadReviewFileStat: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { path }
    public let path: String
    public let additions: Int
    public let deletions: Int

    public init(path: String, additions: Int, deletions: Int) {
        self.path = path
        self.additions = additions
        self.deletions = deletions
    }
}

public struct ThreadReviewSectionPayload: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let kind: ThreadReviewSectionKind
    public let title: String
    public let subtitle: String?
    public let diff: String?
    public let diffHash: String?
    public let files: [ThreadReviewFileStat]?
    public let truncated: Bool
    public let baseRef: String?
    public let headRef: String?

    public init(
        id: String,
        kind: ThreadReviewSectionKind,
        title: String,
        subtitle: String? = nil,
        diff: String? = nil,
        diffHash: String? = nil,
        files: [ThreadReviewFileStat]? = nil,
        truncated: Bool = false,
        baseRef: String? = nil,
        headRef: String? = nil
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.subtitle = subtitle
        self.diff = diff
        self.diffHash = diffHash
        self.files = files
        self.truncated = truncated
        self.baseRef = baseRef
        self.headRef = headRef
    }
}

public struct ThreadReviewCommentImageAttachment: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let filename: String
    public let mimeType: String
    public let data: Data

    public var byteCount: Int { data.count }

    public init(
        id: String = UUID().uuidString,
        filename: String,
        mimeType: String,
        data: Data
    ) {
        self.id = id
        self.filename = filename
        self.mimeType = mimeType
        self.data = data
    }
}

public struct ThreadReviewSnapshot: Sendable, Equatable {
    public let thread: GoatThreadRef
    public let sections: [ThreadReviewSectionPayload]
    public let pendingReviewCommentCount: Int
    public let isEnvironmentConnected: Bool
    public let environmentLabel: String
    public let gitStatus: ThreadGitStatusSnapshot?

    public init(
        thread: GoatThreadRef,
        sections: [ThreadReviewSectionPayload],
        pendingReviewCommentCount: Int = 0,
        isEnvironmentConnected: Bool = true,
        environmentLabel: String = "Environment",
        gitStatus: ThreadGitStatusSnapshot? = nil
    ) {
        self.thread = thread
        self.sections = sections
        self.pendingReviewCommentCount = pendingReviewCommentCount
        self.isEnvironmentConnected = isEnvironmentConnected
        self.environmentLabel = environmentLabel
        self.gitStatus = gitStatus
    }
}

// MARK: - Thread Git Models (aligned with RN `gitActions.ts`, `GitOverviewSheet.tsx`, `GitCommitSheet.tsx`, `GitBranchesSheet.tsx`, `GitConfirmSheet.tsx`)

public enum ThreadGitProviderKind: String, Sendable, Equatable, Hashable, Codable {
    case github
    case gitlab
    case bitbucket
    case unknown
}

public extension ChangeRequestTerminology {
    var plural: String { "\(singular)s" }

    static func forProvider(_ kind: ThreadGitProviderKind?) -> ChangeRequestTerminology {
        switch kind {
        case .gitlab:
            return .mergeRequest
        case .unknown:
            return .changeRequest
        default:
            return .pullRequest
        }
    }
}

public struct ThreadGitWorkingTreeFile: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { path }
    public let path: String
    public let insertions: Int
    public let deletions: Int

    public init(path: String, insertions: Int, deletions: Int) {
        self.path = path
        self.insertions = insertions
        self.deletions = deletions
    }
}

public struct ThreadGitPullRequestInfo: Sendable, Equatable, Hashable {
    public let number: Int?
    public let state: String?
    public let url: String?
    public let title: String?
    public let repository: String?
    public let projectId: String?

    public init(
        number: Int? = nil,
        state: String? = nil,
        url: String? = nil,
        title: String? = nil,
        repository: String? = nil,
        projectId: String? = nil
    ) {
        self.number = number
        self.state = state
        self.url = url
        self.title = title
        self.repository = repository
        self.projectId = projectId
    }
}

public struct ThreadGitLinkedPullRequest: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { url }
    public let repository: String
    public let number: Int
    public let url: String
    public let title: String?
    public let state: String?
    public let isDraft: Bool
    public let checksState: String?
    public let additions: Int
    public let deletions: Int
    public let isWatching: Bool
    public let hasConflicts: Bool
    public let source: String?
    public let stackSize: Int?
    public let depth: Int
    public let projectId: String?

    public var isOpen: Bool {
        state == nil || state == "open"
    }

    public init(
        repository: String,
        number: Int,
        url: String,
        title: String? = nil,
        state: String? = "open",
        isDraft: Bool = false,
        checksState: String? = nil,
        additions: Int = 0,
        deletions: Int = 0,
        isWatching: Bool = false,
        hasConflicts: Bool = false,
        source: String? = nil,
        stackSize: Int? = nil,
        depth: Int = 0,
        projectId: String? = nil
    ) {
        self.repository = repository
        self.number = number
        self.url = url
        self.title = title
        self.state = state
        self.isDraft = isDraft
        self.checksState = checksState
        self.additions = additions
        self.deletions = deletions
        self.isWatching = isWatching
        self.hasConflicts = hasConflicts
        self.source = source
        self.stackSize = stackSize
        self.depth = depth
        self.projectId = projectId
    }
}

public struct ThreadGitCapabilities: Sendable, Equatable, Hashable {
    public let canWriteSourceControl: Bool
    public let canChangeThreadBranch: Bool
    public let canManageBranchRefs: Bool
    public let canCreateWorktree: Bool
    public let gitPullSupported: Bool
    public let gitTextGenerationAvailable: Bool
    public let canLinkPullRequests: Bool
    public let canWatchPullRequests: Bool

    public init(
        canWriteSourceControl: Bool = true,
        canChangeThreadBranch: Bool = true,
        canManageBranchRefs: Bool = true,
        canCreateWorktree: Bool = true,
        gitPullSupported: Bool = true,
        gitTextGenerationAvailable: Bool = true,
        canLinkPullRequests: Bool = false,
        canWatchPullRequests: Bool = false
    ) {
        self.canWriteSourceControl = canWriteSourceControl
        self.canChangeThreadBranch = canChangeThreadBranch
        self.canManageBranchRefs = canManageBranchRefs
        self.canCreateWorktree = canCreateWorktree
        self.gitPullSupported = gitPullSupported
        self.gitTextGenerationAvailable = gitTextGenerationAvailable
        self.canLinkPullRequests = canLinkPullRequests
        self.canWatchPullRequests = canWatchPullRequests
    }
}

public struct ThreadGitStatusSnapshot: Sendable, Equatable, Hashable {
    public let isRepo: Bool
    public let refName: String?
    public let isDefaultRef: Bool
    public let hasPrimaryRemote: Bool
    public let hasUpstream: Bool
    public let hasWorkingTreeChanges: Bool
    public let workingTreeFiles: [ThreadGitWorkingTreeFile]
    public let aheadCount: Int
    public let behindCount: Int
    public let aheadOfDefaultCount: Int?
    public let pr: ThreadGitPullRequestInfo?
    public let sourceControlProviderKind: ThreadGitProviderKind?
    public let worktreePath: String?
    public let projectId: String?
    public let repository: String?
    public let linkedPullRequests: [ThreadGitLinkedPullRequest]
    public let capabilities: ThreadGitCapabilities

    public init(
        isRepo: Bool = true,
        refName: String? = "main",
        isDefaultRef: Bool = false,
        hasPrimaryRemote: Bool = true,
        hasUpstream: Bool = true,
        hasWorkingTreeChanges: Bool = false,
        workingTreeFiles: [ThreadGitWorkingTreeFile] = [],
        aheadCount: Int = 0,
        behindCount: Int = 0,
        aheadOfDefaultCount: Int? = nil,
        pr: ThreadGitPullRequestInfo? = nil,
        sourceControlProviderKind: ThreadGitProviderKind? = .github,
        worktreePath: String? = nil,
        projectId: String? = nil,
        repository: String? = nil,
        linkedPullRequests: [ThreadGitLinkedPullRequest] = [],
        capabilities: ThreadGitCapabilities = ThreadGitCapabilities()
    ) {
        self.isRepo = isRepo
        self.refName = refName
        self.isDefaultRef = isDefaultRef
        self.hasPrimaryRemote = hasPrimaryRemote
        self.hasUpstream = hasUpstream
        self.hasWorkingTreeChanges = hasWorkingTreeChanges
        self.workingTreeFiles = workingTreeFiles
        self.aheadCount = aheadCount
        self.behindCount = behindCount
        self.aheadOfDefaultCount = aheadOfDefaultCount
        self.pr = pr
        self.sourceControlProviderKind = sourceControlProviderKind
        self.worktreePath = worktreePath
        self.projectId = projectId
        self.repository = repository
        self.linkedPullRequests = linkedPullRequests
        self.capabilities = capabilities
    }
}

public struct ThreadGitBranchEntry: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { name }
    public let name: String
    public let current: Bool
    public let isDefault: Bool
    public let isRemote: Bool
    public let worktreePath: String?

    public init(
        name: String,
        current: Bool = false,
        isDefault: Bool = false,
        isRemote: Bool = false,
        worktreePath: String? = nil
    ) {
        self.name = name
        self.current = current
        self.isDefault = isDefault
        self.isRemote = isRemote
        self.worktreePath = worktreePath
    }
}

public struct ThreadGitBranchPage: Sendable, Equatable, Hashable {
    public let branches: [ThreadGitBranchEntry]
    public let nextCursor: String?

    public init(branches: [ThreadGitBranchEntry], nextCursor: String? = nil) {
        self.branches = branches
        self.nextCursor = nextCursor
    }
}

public extension ThreadGitStackedAction {
    var confirmAction: GoatGitConfirmAction? {
        switch self {
        case .commit: return nil
        case .push: return .push
        case .createPR: return .createPR
        case .commitPush: return .commitPush
        case .commitPushPR: return .commitPushPR
        }
    }

    init(_ confirmAction: GoatGitConfirmAction) {
        switch confirmAction {
        case .push: self = .push
        case .createPR: self = .createPR
        case .commitPush: self = .commitPush
        case .commitPushPR: self = .commitPushPR
        }
    }
}

public struct ThreadGitActionRequest: Sendable, Equatable, Hashable {
    public let action: ThreadGitStackedAction
    public let commitMessage: String?
    public let featureBranch: Bool
    public let filePaths: [String]?

    public init(
        action: ThreadGitStackedAction,
        commitMessage: String? = nil,
        featureBranch: Bool = false,
        filePaths: [String]? = nil
    ) {
        self.action = action
        self.commitMessage = commitMessage
        self.featureBranch = featureBranch
        self.filePaths = filePaths
    }
}

/// Streaming phase and hook progress events emitted while a stacked Git action runs
/// (RN `VcsActionEvent` in `packages/client-runtime/src/state/vcsAction.ts:344-394`, P11O-02).
public enum ThreadGitActionProgressEvent: Sendable, Equatable, Hashable {
    case phaseStarted(label: String)
    case hookStarted(hookName: String)
    case hookOutput(text: String)
    case hookFinished
}

public struct ThreadGitActionOutcome: Sendable, Equatable, Hashable {
    public let summary: String
    public let description: String?
    public let updatedStatus: ThreadGitStatusSnapshot
    public let prURL: String?

    public init(
        summary: String,
        description: String? = nil,
        updatedStatus: ThreadGitStatusSnapshot,
        prURL: String? = nil
    ) {
        self.summary = summary
        self.description = description
        self.updatedStatus = updatedStatus
        self.prURL = prURL
    }
}

public struct ThreadGitCreateWorktreeInput: Sendable, Equatable, Hashable {
    public let baseBranch: String
    public let newBranch: String

    public init(baseBranch: String, newBranch: String) {
        self.baseBranch = baseBranch
        self.newBranch = newBranch
    }
}
