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

    public init(
        number: Int? = nil,
        state: String? = nil,
        url: String? = nil,
        title: String? = nil
    ) {
        self.number = number
        self.state = state
        self.url = url
        self.title = title
    }
}

public struct ThreadGitCapabilities: Sendable, Equatable, Hashable {
    public let canWriteSourceControl: Bool
    public let canChangeThreadBranch: Bool
    public let canManageBranchRefs: Bool
    public let canCreateWorktree: Bool
    public let gitPullSupported: Bool
    public let gitTextGenerationAvailable: Bool

    public init(
        canWriteSourceControl: Bool = true,
        canChangeThreadBranch: Bool = true,
        canManageBranchRefs: Bool = true,
        canCreateWorktree: Bool = true,
        gitPullSupported: Bool = true,
        gitTextGenerationAvailable: Bool = true
    ) {
        self.canWriteSourceControl = canWriteSourceControl
        self.canChangeThreadBranch = canChangeThreadBranch
        self.canManageBranchRefs = canManageBranchRefs
        self.canCreateWorktree = canCreateWorktree
        self.gitPullSupported = gitPullSupported
        self.gitTextGenerationAvailable = gitTextGenerationAvailable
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

public struct ThreadGitActionOutcome: Sendable, Equatable, Hashable {
    public let summary: String
    public let updatedStatus: ThreadGitStatusSnapshot
    public let prURL: String?

    public init(
        summary: String,
        updatedStatus: ThreadGitStatusSnapshot,
        prURL: String? = nil
    ) {
        self.summary = summary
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
