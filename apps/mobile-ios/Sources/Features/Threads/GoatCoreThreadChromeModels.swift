import Foundation

/// The words a source-control host uses for its change requests (RN `forge-definitions/*/definition.ts` `changeRequest`).
public struct ChangeRequestTerminology: Sendable, Equatable, Hashable {
    public let shortLabel: String
    public let shortLabelWithArticle: String
    public let singular: String

    public init(shortLabel: String, shortLabelWithArticle: String, singular: String) {
        self.shortLabel = shortLabel
        self.shortLabelWithArticle = shortLabelWithArticle
        self.singular = singular
    }

    /// GitHub, Bitbucket, Forgejo, Azure DevOps (`github/definition.ts:61-63`).
    public static let pullRequest = ChangeRequestTerminology(
        shortLabel: "PR", shortLabelWithArticle: "a PR", singular: "pull request"
    )
    /// GitLab (`gitlab/definition.ts:52-54`).
    public static let mergeRequest = ChangeRequestTerminology(
        shortLabel: "MR", shortLabelWithArticle: "an MR", singular: "merge request"
    )
    /// An unknown host (`forge-definitions/definition.ts:476-478`).
    public static let changeRequest = ChangeRequestTerminology(
        shortLabel: "change request", shortLabelWithArticle: "a change request", singular: "change request"
    )
}

/// The open change request of the thread's branch (RN `VcsStatusResult.pr` while `state === "open"`).
public struct ThreadOpenChangeRequest: Sendable, Equatable, Hashable {
    public let number: Int
    public let url: String

    public init(number: Int, url: String) {
        self.number = number
        self.url = url
    }
}

/// The parts of the host's `VcsStatusResult` the thread header reads (RN `ThreadGitControls.tsx:42-70`,
/// `gitActions.ts:119-262`).
public struct ThreadGitStatusSummary: Sendable, Equatable, Hashable {
    public var isRepo: Bool
    public var refName: String?
    public var hasWorkingTreeChanges: Bool
    /// RN `workingTree.files.length` (`ThreadGitControls.tsx:52`).
    public var changedFileCount: Int
    public var aheadCount: Int
    public var behindCount: Int
    /// Commits ahead of the default branch; nil when the host did not report it (RN falls back to `aheadCount`).
    public var aheadOfDefaultCount: Int?
    public var hasUpstream: Bool
    public var hasPrimaryRemote: Bool
    public var isDefaultRef: Bool
    public var openChangeRequest: ThreadOpenChangeRequest?
    public var terminology: ChangeRequestTerminology
    /// False when the host's source-control provider is unknown (RN `canCreateChangeRequest`, `gitActions.ts:48-50`).
    public var canCreateChangeRequest: Bool

    public init(
        isRepo: Bool = true,
        refName: String?,
        hasWorkingTreeChanges: Bool = false,
        changedFileCount: Int = 0,
        aheadCount: Int = 0,
        behindCount: Int = 0,
        aheadOfDefaultCount: Int? = nil,
        hasUpstream: Bool = true,
        hasPrimaryRemote: Bool = true,
        isDefaultRef: Bool = false,
        openChangeRequest: ThreadOpenChangeRequest? = nil,
        terminology: ChangeRequestTerminology = .pullRequest,
        canCreateChangeRequest: Bool = true
    ) {
        self.isRepo = isRepo
        self.refName = refName
        self.hasWorkingTreeChanges = hasWorkingTreeChanges
        self.changedFileCount = changedFileCount
        self.aheadCount = aheadCount
        self.behindCount = behindCount
        self.aheadOfDefaultCount = aheadOfDefaultCount
        self.hasUpstream = hasUpstream
        self.hasPrimaryRemote = hasPrimaryRemote
        self.isDefaultRef = isDefaultRef
        self.openChangeRequest = openChangeRequest
        self.terminology = terminology
        self.canCreateChangeRequest = canCreateChangeRequest
    }
}

/// A saved project script (RN `ProjectScript` with `projectScriptMenuLabel` already applied).
public struct ThreadProjectScript: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let command: String
    public let symbolName: String

    public init(id: String, label: String, command: String, symbolName: String = "play") {
        self.id = id
        self.label = label
        self.command = command
        self.symbolName = symbolName
    }
}

/// One of the thread's terminals (RN `TerminalMenuSession`, subtitle = status · cwd basename, `ThreadGitControls.tsx:137-150`).
public struct ThreadTerminalSessionSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let displayLabel: String
    public let subtitle: String
    /// Running or starting (RN `ThreadRouteScreen.tsx:998-1000`).
    public let isLive: Bool

    public init(id: String, displayLabel: String, subtitle: String, isLive: Bool) {
        self.id = id
        self.displayLabel = displayLabel
        self.subtitle = subtitle
        self.isLive = isLive
    }
}

/// The thread's Board while it is available (RN `BoardEntry`, `threadBoardEntry.ts:9-15`).
public struct ThreadBoardEntrySummary: Sendable, Equatable, Hashable {
    public let boardID: String
    public let needsYou: Int
    public let active: Int

    public init(boardID: String, needsYou: Int, active: Int) {
        self.boardID = boardID
        self.needsYou = needsYou
        self.active = active
    }
}

/// The thread this one was forked from or started by, and the computer it is on.
public struct ThreadParentLink: Sendable, Equatable, Hashable {
    public let threadID: String
    public let environmentID: String
    /// Nil when this phone has no card for the parent.
    public let title: String?

    public init(threadID: String, environmentID: String, title: String? = nil) {
        self.threadID = threadID
        self.environmentID = environmentID
        self.title = title
    }
}

/// How the thread relates to side chats (RN `useSideChatHeader.ts:86-121`).
public enum ThreadSideChatRole: Sendable, Equatable, Hashable {
    /// A main thread; `canOpen` is RN's `canOpenSideChat && canStartSideChat(thread)`.
    case mainThread(canOpen: Bool)
    /// A side chat. `hasParent` offers "Back to main thread"; `canArchive` offers "Archive side chat".
    case sideChat(hasParent: Bool, canArchive: Bool, subtitle: String?)
}

/// Everything the thread screen's chrome reads from the host, one snapshot per thread.
public struct ThreadChromeSnapshot: Sendable, Equatable {
    public var threadID: String
    /// The thread's project (RN `useThreadShell().projectId`); opening the branch's pull request in the app needs it
    /// (`useOpenPullRequest.ts`). Nil until the host answers or for a thread outside a project.
    public var projectId: String?
    /// A new-task draft that has no thread yet (RN `draft`).
    public var isDraft: Bool
    /// RN `hasThread`: false until the first message creates the thread.
    public var hasThread: Bool
    public var currentBranch: String?
    /// Nil until the host answers (RN shows "Checking status").
    public var gitStatus: ThreadGitStatusSummary?
    /// A running git operation's label (RN `gitOperationLabel`); non-nil means busy.
    public var gitOperationLabel: String?
    public var gitPullSupported: Bool
    public var canWriteSourceControl: Bool
    /// Why git writes are locked even with the write scope, e.g. a new worktree draft
    /// ("Start the worktree thread before changing Git", RN `DraftThreadHeader.tsx:68-70`).
    public var gitWriteDisabledReason: String?
    /// RN `localWorkspaceAvailable` (`ThreadRouteScreen.tsx:1236`); false hides Git.
    public var localWorkspaceAvailable: Bool
    public var canOpenFiles: Bool
    public var canOpenTerminal: Bool
    public var canOperateTerminal: Bool
    public var projectScripts: [ThreadProjectScript]
    public var terminalSessions: [ThreadTerminalSessionSummary]
    /// Whether this forked worktree thread can merge back into its origin thread (`ClientFrame::MergeBack`).
    public var mergeBackAvailable: Bool
    /// Explicit merge-back target metadata (`targetThreadId` + optional `runId`) when known from the host.
    public var mergeBackTarget: ThreadMergeBackTarget?
    /// Another machine's thread (RN `decodeRemoteMachineThreadId`); it has no Search history (`ConversationFind.tsx:63-64`).
    public var isRemoteMachineThread: Bool
    /// Remote-machine notice (RN `ThreadRouteScreen.tsx:445-453`); also hides history and follow.
    public var remoteManagementReason: String?
    /// Connection or sync status line (RN `threadSyncLabel`).
    public var syncLabel: String?
    public var board: ThreadBoardEntrySummary?
    public var sideChat: ThreadSideChatRole
    /// The parent of a fork or a child thread. A side chat names its main thread in `sideChat`.
    public var parentThread: ThreadParentLink?
    /// RN `useThreadHistoryMenu` `canRead`.
    public var canReadComputerUseHistory: Bool
    /// RN `useMobileThreadFollowMenu` `available`.
    public var followAvailable: Bool
    /// Host reports auto-review active on this thread; silent (`false`) by default (`PHIL-02`).
    public var autoReviewActive: Bool = false

    public init(
        threadID: String,
        projectId: String? = nil,
        isDraft: Bool = false,
        hasThread: Bool = true,
        currentBranch: String? = nil,
        gitStatus: ThreadGitStatusSummary? = nil,
        gitOperationLabel: String? = nil,
        gitPullSupported: Bool = false,
        canWriteSourceControl: Bool = false,
        gitWriteDisabledReason: String? = nil,
        localWorkspaceAvailable: Bool = true,
        canOpenFiles: Bool = false,
        canOpenTerminal: Bool = false,
        canOperateTerminal: Bool = false,
        projectScripts: [ThreadProjectScript] = [],
        terminalSessions: [ThreadTerminalSessionSummary] = [],
        mergeBackAvailable: Bool = false,
        mergeBackTarget: ThreadMergeBackTarget? = nil,
        isRemoteMachineThread: Bool = false,
        remoteManagementReason: String? = nil,
        syncLabel: String? = nil,
        board: ThreadBoardEntrySummary? = nil,
        sideChat: ThreadSideChatRole = .mainThread(canOpen: false),
        canReadComputerUseHistory: Bool = false,
        followAvailable: Bool = false,
        parentThread: ThreadParentLink? = nil,
        autoReviewActive: Bool = false
    ) {
        self.threadID = threadID
        self.projectId = projectId
        self.isDraft = isDraft
        self.hasThread = hasThread
        self.currentBranch = currentBranch
        self.gitStatus = gitStatus
        self.gitOperationLabel = gitOperationLabel
        self.gitPullSupported = gitPullSupported
        self.canWriteSourceControl = canWriteSourceControl
        self.gitWriteDisabledReason = gitWriteDisabledReason
        self.localWorkspaceAvailable = localWorkspaceAvailable
        self.canOpenFiles = canOpenFiles
        self.canOpenTerminal = canOpenTerminal
        self.canOperateTerminal = canOperateTerminal
        self.projectScripts = projectScripts
        self.terminalSessions = terminalSessions
        self.mergeBackAvailable = mergeBackAvailable || mergeBackTarget != nil
        self.mergeBackTarget = mergeBackTarget
        self.isRemoteMachineThread = isRemoteMachineThread
        self.remoteManagementReason = remoteManagementReason
        self.syncLabel = syncLabel
        self.board = board
        self.sideChat = sideChat
        self.canReadComputerUseHistory = canReadComputerUseHistory
        self.followAvailable = followAvailable
        self.parentThread = parentThread
        self.autoReviewActive = autoReviewActive
    }

    /// The header before the host answers: RN's state while its queries are still loading
    /// (git status nil, no workspace root, no scopes).
    public static func unloaded(threadID: String) -> ThreadChromeSnapshot {
        ThreadChromeSnapshot(threadID: threadID)
    }

    /// Terminals still running or starting (RN `TerminalButton.liveCount`).
    public var terminalLiveCount: Int {
        terminalSessions.filter(\.isLive).count
    }
}

// MARK: - PAR-07 Thread Worktree, Goal & Queue Control Models

/// Origin thread target for a live `merge_back` RPC (`crates/goat2-contracts` `ClientFrame::MergeBack`).
public struct ThreadMergeBackTarget: Sendable, Equatable, Hashable {
    public let targetThreadID: String
    public let runID: String?

    public init(targetThreadID: String, runID: String? = nil) {
        self.targetThreadID = targetThreadID
        self.runID = runID
    }
}

/// Closed-schema action for `ClientFrame::GoalControl` (`crates/goat2-contracts/src/goal.rs`).
public enum ThreadGoalControlAction: String, Sendable, Equatable, Hashable, CaseIterable {
    case resume
    case pause
    case clear
}

/// Decoded `ProviderGoal` returned inside `CommandValue.goalControl`.
public struct ThreadProviderGoalSnapshot: Sendable, Equatable, Hashable {
    public let objective: String
    public let status: String
    public let tokensUsed: UInt64?
    public let tokenBudget: UInt64?
    public let timeUsedSeconds: UInt64?
    public let checks: UInt64?
    public let lastCheck: String?

    public init(
        objective: String,
        status: String,
        tokensUsed: UInt64? = nil,
        tokenBudget: UInt64? = nil,
        timeUsedSeconds: UInt64? = nil,
        checks: UInt64? = nil,
        lastCheck: String? = nil
    ) {
        self.objective = objective
        self.status = status
        self.tokensUsed = tokensUsed
        self.tokenBudget = tokenBudget
        self.timeUsedSeconds = timeUsedSeconds
        self.checks = checks
        self.lastCheck = lastCheck
    }
}

/// Decoded `CommandValue.goalControl` (`GoalControlResult`).
public struct ThreadGoalControlResult: Sendable, Equatable, Hashable {
    public let goal: ThreadProviderGoalSnapshot?
    public let cleared: Bool

    public init(goal: ThreadProviderGoalSnapshot?, cleared: Bool) {
        self.goal = goal
        self.cleared = cleared
    }
}

/// Closed-schema action for `ClientFrame::PersistenceControl` (`crates/goat2-contracts/src/model.rs`).
public enum ThreadPersistenceControlAction: String, Sendable, Equatable, Hashable, CaseIterable {
    case pause
    case resume
}

/// Decoded acknowledgement for `ClientFrame::PersistenceControl`.
public struct ThreadPersistenceControlResult: Sendable, Equatable, Hashable {
    public let threadID: String
    public let runID: String?
    public let accepted: Bool
    public let deduped: Bool

    public init(threadID: String, runID: String? = nil, accepted: Bool = true, deduped: Bool = false) {
        self.threadID = threadID
        self.runID = runID
        self.accepted = accepted
        self.deduped = deduped
    }
}

/// Decoded acknowledgement for `ClientFrame::MergeBack`.
public struct ThreadMergeBackResult: Sendable, Equatable, Hashable {
    public let threadID: String
    public let targetThreadID: String
    public let runID: String?
    public let accepted: Bool
    public let deduped: Bool

    public init(
        threadID: String,
        targetThreadID: String,
        runID: String? = nil,
        accepted: Bool = true,
        deduped: Bool = false
    ) {
        self.threadID = threadID
        self.targetThreadID = targetThreadID
        self.runID = runID
        self.accepted = accepted
        self.deduped = deduped
    }
}

/// Closed-schema restore mode for `ClientFrame::RestoreThreadWorkspace` (`WorkspaceRestoreMode`).
public enum ThreadWorkspaceRestoreMode: String, Sendable, Equatable, Hashable, CaseIterable {
    case restore
    case fresh
}

/// Decoded `CommandValue.threadWorkspaceRestore` (`ThreadWorkspaceRestoreResult`).
public struct ThreadWorkspaceRestoreResult: Sendable, Equatable, Hashable {
    public let threadID: String
    public let worktreePath: String
    public let branch: String
    public let headSHA: String
    public let restoredFrom: String
    public let setupScript: String
    public let startedFrom: String?

    public init(
        threadID: String,
        worktreePath: String,
        branch: String,
        headSHA: String,
        restoredFrom: String,
        setupScript: String,
        startedFrom: String? = nil
    ) {
        self.threadID = threadID
        self.worktreePath = worktreePath
        self.branch = branch
        self.headSHA = headSHA
        self.restoredFrom = restoredFrom
        self.setupScript = setupScript
        self.startedFrom = startedFrom
    }
}

/// Closed-schema `WorkspaceStrategy` for `ClientFrame::ChangeThreadWorkspace` (`crates/goat2-contracts/src/workspace.rs`).
public enum ThreadWorkspaceStrategy: Sendable, Equatable, Hashable {
    case root(branch: String? = nil)
    case worktree(
        baseRef: String? = nil,
        branch: String? = nil,
        startFromOrigin: Bool? = nil,
        submodules: String? = nil,
        repoURL: String? = nil,
        githubRepo: String? = nil
    )
    case existingWorktree(worktreePath: String, branch: String? = nil)

    public func wireObject() throws -> [String: Any] {
        switch self {
        case .root(let branch):
            var dict: [String: Any] = ["type": "root"]
            if let branch = Self.trimmedNonEmpty(branch) {
                dict["branch"] = branch
            }
            return dict
        case .worktree(let baseRef, let branch, let startFromOrigin, let submodules, let repoURL, let githubRepo):
            let cleanRepoURL = Self.trimmedNonEmpty(repoURL)
            let cleanGithubRepo = Self.trimmedNonEmpty(githubRepo)
            if cleanRepoURL != nil && cleanGithubRepo != nil {
                throw GoatCoreError.rpcFailure(message: "WorkspaceStrategy.worktree cannot set both repoUrl and githubRepo.")
            }
            var dict: [String: Any] = ["type": "worktree"]
            if let baseRef = Self.trimmedNonEmpty(baseRef) { dict["baseRef"] = baseRef }
            if let branch = Self.trimmedNonEmpty(branch) { dict["branch"] = branch }
            if let startFromOrigin { dict["startFromOrigin"] = startFromOrigin }
            if let submodules = Self.trimmedNonEmpty(submodules) { dict["submodules"] = submodules }
            if let cleanRepoURL { dict["repoUrl"] = cleanRepoURL }
            if let cleanGithubRepo { dict["githubRepo"] = cleanGithubRepo }
            return dict
        case .existingWorktree(let worktreePath, let branch):
            let cleanPath = worktreePath.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !cleanPath.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Existing worktree path cannot be empty.")
            }
            var dict: [String: Any] = [
                "type": "existing_worktree",
                "worktreePath": cleanPath,
            ]
            if let branch = Self.trimmedNonEmpty(branch) { dict["branch"] = branch }
            return dict
        }
    }

    private static func trimmedNonEmpty(_ raw: String?) -> String? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
            return nil
        }
        return trimmed
    }
}

/// Tri-state wire expectation matching Rust `Option<Option<T>>` (`omit`, `expectNull`, `expectValue`).
public enum ThreadWorkspaceExpectation: Sendable, Equatable, Hashable {
    case omit
    case expectNull
    case expectValue(String)
}

/// Decoded acknowledgement for `ClientFrame::ChangeThreadWorkspace`.
public struct ThreadWorkspaceChangeResult: Sendable, Equatable, Hashable {
    public let threadID: String
    public let accepted: Bool
    public let deduped: Bool

    public init(threadID: String, accepted: Bool = true, deduped: Bool = false) {
        self.threadID = threadID
        self.accepted = accepted
        self.deduped = deduped
    }
}

/// Summary of one queued input returned inside `CommandValue.queueState` (`ThreadQueueSnapshot`).
public struct ThreadQueuedInputSummary: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { inputID }
    public let inputID: String
    public let text: String
    public let mode: String
    /// False for a child's report, a board wake and any other input a person did not write.
    public let isFromPerson: Bool
    /// The reply runs on another model, alone in its run, so it cannot join the running turn.
    public let hasModelOverride: Bool
    public let attachments: [ThreadMessageAttachment]
    /// The message this one quotes. The host keeps it when the text is edited.
    public let quote: GoatQuotedMessage?

    public init(
        inputID: String, text: String, mode: String = "followup", isFromPerson: Bool = true, hasModelOverride: Bool = false,
        attachments: [ThreadMessageAttachment] = [], quote: GoatQuotedMessage? = nil
    ) {
        self.inputID = inputID
        self.text = text
        self.mode = mode
        self.isFromPerson = isFromPerson
        self.hasModelOverride = hasModelOverride
        self.attachments = attachments
        self.quote = quote
    }
}

/// Decoded `CommandValue.queueState` (`ThreadQueueSnapshot`).
public struct ThreadQueueStateSnapshot: Sendable, Equatable, Hashable {
    public let threadID: String
    public let queueRevision: UInt64
    public let held: Bool
    public let queuedInputs: [ThreadQueuedInputSummary]

    public init(
        threadID: String,
        queueRevision: UInt64,
        held: Bool,
        queuedInputs: [ThreadQueuedInputSummary]
    ) {
        self.threadID = threadID
        self.queueRevision = queueRevision
        self.held = held
        self.queuedInputs = queuedInputs
    }
}

/// Decoded acknowledgement for `ClientFrame::PromoteToSteer`.
public struct ThreadPromoteToSteerResult: Sendable, Equatable, Hashable {
    public let threadID: String
    public let inputID: String
    public let accepted: Bool
    public let queueState: ThreadQueueStateSnapshot?

    public init(
        threadID: String,
        inputID: String,
        accepted: Bool = true,
        queueState: ThreadQueueStateSnapshot? = nil
    ) {
        self.threadID = threadID
        self.inputID = inputID
        self.accepted = accepted
        self.queueState = queueState
    }
}

/// Closed-schema `StopHeldTurnOutcome` (`crates/goat2-contracts/src/subscribe/command_types.rs`).
public enum ThreadStopHeldTurnOutcome: String, Sendable, Equatable, Hashable {
    case stopped
    case stopping
    case none
}

/// Decoded `CommandValue.checkpointRevert` (`CheckpointRevertResult`).
public struct ThreadCheckpointRevertResult: Sendable, Equatable, Hashable {
    public let threadID: String
    public let revertedToTurn: Int?
    public let restoredFiles: Bool
    public let restoredCommit: String?
    public let undoAvailable: Bool

    public init(
        threadID: String,
        revertedToTurn: Int?,
        restoredFiles: Bool,
        restoredCommit: String?,
        undoAvailable: Bool
    ) {
        self.threadID = threadID
        self.revertedToTurn = revertedToTurn
        self.restoredFiles = restoredFiles
        self.restoredCommit = restoredCommit
        self.undoAvailable = undoAvailable
    }
}

/// Decoded acknowledgement for `ClientFrame::ApproveWorktreeScript`.
public struct ThreadApproveWorktreeScriptResult: Sendable, Equatable, Hashable {
    public let threadID: String
    public let runID: String?
    public let accepted: Bool
    public let deduped: Bool

    public init(threadID: String, runID: String? = nil, accepted: Bool = true, deduped: Bool = false) {
        self.threadID = threadID
        self.runID = runID
        self.accepted = accepted
        self.deduped = deduped
    }
}

/// Decoded acknowledgement for `ClientFrame::RetryThread`.
public struct ThreadRetryResult: Sendable, Equatable, Hashable {
    public let threadID: String
    public let runID: String?
    public let accepted: Bool
    public let deduped: Bool

    public init(threadID: String, runID: String? = nil, accepted: Bool = true, deduped: Bool = false) {
        self.threadID = threadID
        self.runID = runID
        self.accepted = accepted
        self.deduped = deduped
    }
}

/// Closed-schema PAR-07 Thread Worktree, Goal & Queue Control RPC protocol.
public protocol GoatThreadOpsControlClientProtocol: Sendable {
    func controlThreadGoal(threadID: String, action: ThreadGoalControlAction) async throws -> ThreadGoalControlResult
    func controlThreadPersistence(
        threadID: String,
        action: ThreadPersistenceControlAction,
        expectedRunID: String
    ) async throws -> ThreadPersistenceControlResult
    func mergeBackThread(
        threadID: String,
        targetThreadID: String,
        runID: String?
    ) async throws -> ThreadMergeBackResult
    func restoreThreadWorkspace(
        threadID: String,
        mode: ThreadWorkspaceRestoreMode
    ) async throws -> ThreadWorkspaceRestoreResult
    func changeThreadWorkspace(
        threadID: String,
        strategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: ThreadWorkspaceExpectation,
        expectedBranch: ThreadWorkspaceExpectation
    ) async throws -> ThreadWorkspaceChangeResult
    func reorderQueuedMessages(
        threadID: String,
        inputIDs: [String],
        expectedQueueRevision: UInt64?
    ) async throws -> ThreadQueueStateSnapshot
    func promoteQueuedToSteer(
        threadID: String,
        inputID: String
    ) async throws -> ThreadPromoteToSteerResult
    func stopHeldTurn(
        threadID: String,
        nativeTurnID: String
    ) async throws -> ThreadStopHeldTurnOutcome
    func revertThreadCheckpoint(
        threadID: String,
        turn: Int?,
        restoreFiles: Bool,
        undo: Bool?
    ) async throws -> ThreadCheckpointRevertResult
    func approveWorktreeScript(
        threadID: String,
        expectedRunID: String,
        expectedDigest: String
    ) async throws -> ThreadApproveWorktreeScriptResult
    func resyncThreadItem(
        environmentID: String?,
        subID: String,
        itemID: String
    ) async throws
    func retryThread(
        threadID: String,
        skipSetup: Bool?,
        expectedRunID: String?
    ) async throws -> ThreadRetryResult
}
