import Foundation

// MARK: - PAR-13 Git & Workspace RPC Models & Protocol

/// Decoded `LocalGitCommit` (`crates/goat2-contracts/src/vcs.rs`).
public struct LocalGitCommitRecord: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { sha }
    public let sha: String
    public let subject: String
    public let author: String
    public let committedAt: String
    public let parents: [String]

    public init(
        sha: String,
        subject: String,
        author: String,
        committedAt: String,
        parents: [String] = []
    ) {
        self.sha = sha
        self.subject = subject
        self.author = author
        self.committedAt = committedAt
        self.parents = parents
    }
}

/// Decoded `HostFrame::VcsCommits` (`LocalGitCommitList`).
public struct LocalGitCommitListSnapshot: Sendable, Equatable, Hashable {
    public let threadID: String
    public let commits: [LocalGitCommitRecord]
    public let truncated: Bool

    public init(threadID: String, commits: [LocalGitCommitRecord], truncated: Bool) {
        self.threadID = threadID
        self.commits = commits
        self.truncated = truncated
    }
}

/// Closed-schema `WorkspaceTextFormat` (`crates/goat2-contracts/src/workspace_files.rs`).
public struct WorkspaceFileTextFormat: Sendable, Equatable, Hashable {
    public let encoding: String
    public let bom: Bool
    public let lineEnding: String

    public init(encoding: String = "utf-8", bom: Bool = false, lineEnding: String = "lf") {
        self.encoding = encoding
        self.bom = bom
        self.lineEnding = lineEnding
    }

    public func wireObject() -> [String: Any] {
        [
            "encoding": encoding,
            "bom": bom,
            "lineEnding": lineEnding,
        ]
    }
}

/// Decoded `CommandValue.workspaceFileWritten` (`WorkspaceFileWritten`).
public struct WorkspaceFileWrittenResult: Sendable, Equatable, Hashable {
    public let relativePath: String
    public let version: String?

    public init(relativePath: String, version: String?) {
        self.relativePath = relativePath
        self.version = version
    }
}

/// Decoded `CommandValue.gitDeleteBranch` (`GitDeleteBranchResult`).
public struct GitDeleteBranchOutcome: Sendable, Equatable, Hashable {
    public let branch: String
    public let forced: Bool
    public let deletedSHA: String

    public init(branch: String, forced: Bool, deletedSHA: String) {
        self.branch = branch
        self.forced = forced
        self.deletedSHA = deletedSHA
    }
}

/// Closed-schema `GitPreparePullRequestThreadMode` (`crates/goat2-contracts/src/pr_checkout.rs`).
public enum GitPreparePullRequestMode: String, Sendable, Equatable, Hashable, CaseIterable {
    case local
    case worktree
}

/// Decoded `GitResolvedPullRequest` inside `GitPreparePullRequestThreadResult`.
public struct GitResolvedPullRequestSummary: Sendable, Equatable, Hashable {
    public let number: Int
    public let title: String
    public let url: String
    public let baseBranch: String
    public let headBranch: String
    public let state: String

    public init(
        number: Int,
        title: String,
        url: String,
        baseBranch: String,
        headBranch: String,
        state: String
    ) {
        self.number = number
        self.title = title
        self.url = url
        self.baseBranch = baseBranch
        self.headBranch = headBranch
        self.state = state
    }
}

/// Decoded `CommandValue.gitPreparePullRequestThread` (`GitPreparePullRequestThreadResult`).
public struct GitPreparePullRequestThreadOutcome: Sendable, Equatable, Hashable {
    public let pullRequest: GitResolvedPullRequestSummary
    public let branch: String
    public let worktreePath: String?
    public let isOnPullRequestHead: Bool

    public init(
        pullRequest: GitResolvedPullRequestSummary,
        branch: String,
        worktreePath: String?,
        isOnPullRequestHead: Bool
    ) {
        self.pullRequest = pullRequest
        self.branch = branch
        self.worktreePath = worktreePath
        self.isOnPullRequestHead = isOnPullRequestHead
    }
}

/// Closed-schema `PullRequestChangeType` (`crates/goat2-contracts/src/forge_pr.rs`).
public enum PullRequestDiffChangeType: String, Sendable, Equatable, Hashable {
    case change = "change"
    case renamePure = "rename-pure"
    case renameChanged = "rename-changed"
    case new = "new"
    case deleted = "deleted"
}

/// Decoded `CommandValue.pullRequestDiffFileContents` (`PullRequestDiffFileContentsResult`).
public struct PullRequestDiffFileContentsSnapshot: Sendable, Equatable, Hashable {
    public let oldContents: String
    public let newContents: String

    public init(oldContents: String, newContents: String) {
        self.oldContents = oldContents
        self.newContents = newContents
    }
}

/// Decoded `WorkspaceGitStatusEntry` (`crates/goat2-contracts/src/workspace_files.rs`).
public struct WorkspaceGitStatusItem: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { path }
    public let path: String
    public let status: String

    public init(path: String, status: String) {
        self.path = path
        self.status = status
    }
}

/// Decoded `CommandValue.workspaceGitStatus` (`WorkspaceGitStatusList`).
public struct WorkspaceGitStatusSnapshot: Sendable, Equatable, Hashable {
    public let entries: [WorkspaceGitStatusItem]
    public let truncated: Bool

    public init(entries: [WorkspaceGitStatusItem], truncated: Bool) {
        self.entries = entries
        self.truncated = truncated
    }
}

/// UTF-16 highlight range inside a `ProjectContentMatch` line.
public struct WorkspaceContentMatchRange: Sendable, Equatable, Hashable {
    public let start: Int
    public let end: Int

    public init(start: Int, end: Int) {
        self.start = start
        self.end = end
    }
}

/// Decoded `ProjectContentMatch` (`crates/goat2-contracts/src/project_search.rs`).
public struct WorkspaceContentSearchMatch: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { "\(path):\(lineNumber):\(matchRanges.first?.start ?? 0)" }
    public let path: String
    public let lineNumber: Int
    public let lineContent: String
    public let matchRanges: [WorkspaceContentMatchRange]

    public init(
        path: String,
        lineNumber: Int,
        lineContent: String,
        matchRanges: [WorkspaceContentMatchRange] = []
    ) {
        self.path = path
        self.lineNumber = lineNumber
        self.lineContent = lineContent
        self.matchRanges = matchRanges
    }
}

/// Decoded `CommandValue.workspaceSearchContents` (`ProjectSearchContentsResult`).
public struct WorkspaceSearchContentsSnapshot: Sendable, Equatable, Hashable {
    public let matches: [WorkspaceContentSearchMatch]
    public let truncated: Bool
    public let regexFallbackError: String?

    public init(
        matches: [WorkspaceContentSearchMatch],
        truncated: Bool,
        regexFallbackError: String? = nil
    ) {
        self.matches = matches
        self.truncated = truncated
        self.regexFallbackError = regexFallbackError
    }
}

/// Closed-schema PAR-13 Git & Workspace RPC protocol.
public protocol GoatGitAndWorkspaceOpsClientProtocol: Sendable {
    func loadVcsCommits(threadID: String, runID: String?) async throws -> LocalGitCommitListSnapshot
    func writeWorkspaceFile(
        environmentID: String?,
        cwd: String,
        threadID: String,
        relativePath: String,
        contents: String,
        expectedVersion: String?,
        textFormat: WorkspaceFileTextFormat?
    ) async throws -> WorkspaceFileWrittenResult
    func deleteGitBranch(
        environmentID: String?,
        cwd: String,
        branch: String,
        force: Bool?,
        threadID: String?
    ) async throws -> GitDeleteBranchOutcome
    func preparePullRequestThread(
        environmentID: String?,
        cwd: String,
        reference: String,
        mode: GitPreparePullRequestMode,
        threadID: String?
    ) async throws -> GitPreparePullRequestThreadOutcome
    func loadPullRequestDiffFileContents(
        target: GoatPullRequestTarget,
        commit: String?,
        changeType: PullRequestDiffChangeType,
        oldPath: String,
        newPath: String
    ) async throws -> PullRequestDiffFileContentsSnapshot
    func refreshVcsUpstream(
        environmentID: String?,
        cwd: String,
        threadID: String?,
        includePR: Bool?,
        includeBranchChanges: Bool?
    ) async throws -> ThreadGitStatusSummary
    func loadWorkspaceGitStatus(
        environmentID: String?,
        cwd: String,
        threadID: String?
    ) async throws -> WorkspaceGitStatusSnapshot
    func searchWorkspaceContents(
        environmentID: String?,
        cwd: String,
        query: String,
        limit: Int,
        caseSensitive: Bool,
        wholeWord: Bool,
        useRegex: Bool,
        threadID: String?
    ) async throws -> WorkspaceSearchContentsSnapshot
}
