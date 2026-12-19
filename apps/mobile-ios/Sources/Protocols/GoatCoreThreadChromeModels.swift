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
    public var mergeBackAvailable: Bool
    /// Another machine's thread (RN `decodeRemoteMachineThreadId`); it has no Search history (`ConversationFind.tsx:63-64`).
    public var isRemoteMachineThread: Bool
    /// Remote-machine notice (RN `ThreadRouteScreen.tsx:445-453`); also hides history and follow.
    public var remoteManagementReason: String?
    /// Connection or sync status line (RN `threadSyncLabel`).
    public var syncLabel: String?
    public var board: ThreadBoardEntrySummary?
    public var sideChat: ThreadSideChatRole
    /// RN `useThreadHistoryMenu` `canRead`.
    public var canReadComputerUseHistory: Bool
    /// RN `useMobileThreadFollowMenu` `available`.
    public var followAvailable: Bool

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
        isRemoteMachineThread: Bool = false,
        remoteManagementReason: String? = nil,
        syncLabel: String? = nil,
        board: ThreadBoardEntrySummary? = nil,
        sideChat: ThreadSideChatRole = .mainThread(canOpen: false),
        canReadComputerUseHistory: Bool = false,
        followAvailable: Bool = false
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
        self.mergeBackAvailable = mergeBackAvailable
        self.isRemoteMachineThread = isRemoteMachineThread
        self.remoteManagementReason = remoteManagementReason
        self.syncLabel = syncLabel
        self.board = board
        self.sideChat = sideChat
        self.canReadComputerUseHistory = canReadComputerUseHistory
        self.followAvailable = followAvailable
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
