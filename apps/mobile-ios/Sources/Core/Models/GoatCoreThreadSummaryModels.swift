import Foundation

public enum ThreadRunState: String, Sendable, Equatable, Codable {
    case running
    case needsApproval
    case idle
    case failed
}

/// The host's thread status (`FfiThreadStatus`, RN `ThreadListStatus`, `threadListPriority.ts:9-17`). The row
/// words it; `ready` is the default and shows no word.
public enum ThreadListStatus: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case approval
    case input
    case request
    case working
    case waiting
    case failed
    case limited
    case ready

    /// The coarse run state older callers read.
    public var runState: ThreadRunState {
        switch self {
        case .approval, .input, .request: return .needsApproval
        case .working, .waiting: return .running
        case .failed, .limited: return .failed
        case .ready: return .idle
        }
    }

    /// A status for callers that only know the coarse run state.
    public init(runState: ThreadRunState) {
        switch runState {
        case .needsApproval: self = .approval
        case .running: self = .working
        case .failed: self = .failed
        case .idle: self = .ready
        }
    }
}

public struct ThreadSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public private(set) var title: String
    public let projectName: String
    public let machineID: String
    public let machineName: String
    public let previewText: String
    /// When the thread last changed (`FfiThreadSummary.updated_at_ms`); the row formats it. Nil when unknown.
    public let updatedAt: Date?
    /// When the thread last had a message or a run, as its card says. Nil before the first one or when the card is too old to say.
    public var lastActivityAt: Date?
    /// The session of the Codex app this thread runs on, in lower case. A `codex://threads` link names it.
    public var codexSessionID: String?
    /// The thread works in a worktree, so it cannot move to another project.
    public var worksInWorktree = false
    /// The host has a run, a queued one or an open question for the thread, so it refuses to move it. The status of the row does not always say so.
    public var isBusyOnHost = false
    /// When the thread was created. Nil when its card does not say.
    public var createdAt: Date?
    /// The card's own update time, which orders Settled as on the web. updatedAt prefers the last message or run.
    public var cardUpdatedAt: Date?
    /// The thread it belongs under is archived or deleted, so it has a row of its own. A delegated task has none, as on the web.
    public var isOwnerGone = false
    /// Where it works. Nil when its card is not here.
    public var place: ThreadPlace?
    /// RN `threadLastPromptAt`: `max(createdAt, latestUserAuthoredMessageAt ?? latestUserMessageAt)` used
    /// by `sortByRankThenPrompt` so streaming `updatedAt` churn never reorders Priority rows. Nil when unknown.
    public let lastPromptAt: Date?
    /// The thread's provider driver (RN `runtime.providerInstanceId ?? modelSelection.instanceId` resolved to its driver,
    /// e.g. "codex"); nil when the client does not send it (e.g. `FfiThreadSummary` cache records do not carry it).
    public let providerID: String?
    /// The host status (`FfiThreadSummary.status`).
    public let status: ThreadListStatus
    /// The host project id (`FfiThreadSummary.project_id`).
    public let projectID: String
    /// The project record the client joins by environment and project id (`FfiProjectRecord.title` and
    /// `workspace_root`); nil when the client has none.
    public let projectTitle: String?
    public let projectWorkspaceRoot: String?
    public let unreadCount: Int
    public private(set) var isPinned: Bool
    public private(set) var isArchived: Bool
    public let isOwnedAgent: Bool
    /// True when the card is a bot's session thread (`kind == "bot"` / `botId != nil`).
    public let botSession: Bool?
    /// The bot of a bot's own conversation, by its ID on its computer. Nil for every other thread, also for work a bot started.
    public let botID: String?
    /// Host `botWorkKind` (`"coding"` / `"general"`), nil when absent.
    public let botWorkKind: String?
    /// Origin launcher kind or thread id from `launchedBy`, nil when started directly.
    public let launchedBy: String?
    /// Origin launcher mechanism from `launchedBy.via` (e.g. `"thread_launch"`, `"delegate_task"`), nil when absent.
    public let launchedByVia: String?
    /// Origin launcher environment id from `launchedBy.environmentId` for cross-machine launches, nil when local/absent.
    public let launchedByEnvironmentID: String?
    /// Parent thread id from `parent.threadId` or `launchedBy.threadId`.
    public let lineageParentThreadID: String?
    /// Lineage relationship kind (`parent.relationship` / `launchedBy.kind`), nil when absent.
    public let lineageRelationship: String?
    /// Main thread id for a side chat (`sideChatOf`), nil when not a side chat.
    public let sideChatOfThreadID: String?
    /// Direct parent thread id from `ThreadCard.parent.threadId` (local `task.create` / `thread.start`, never `forkedFrom`).
    public let parentThreadID: String?
    /// Full structured launch lineage from `ThreadCard.launchedBy` (same-machine and cross-machine).
    public let launchOrigin: ThreadLaunchOrigin?
    /// Manual sidebar organization override from `ThreadCard.organizedParentThreadId`.
    public let organizedParent: ThreadOrganizedParentOverride
    /// Host-projected child counts from `ThreadCard.children` (`running`, `total`, `needsYou`, `failed`, `done`).
    public let childCounts: ThreadChildCounts
    /// The external job this thread works for.
    public let externalJob: ExternalJobRef?
    /// Where the card of this row ended (`appliedSeq`), so a read ends there too. Zero when the card named none.
    public let cardSequence: UInt64
    /// Host attribution for the title (`person`, `auto`, or an unknown future value).
    public let titleSource: String?

    public var runState: ThreadRunState { status.runState }

    /// True when the lineage fields represent a hidden subagent or side chat
    /// (always excluded from top-level browse roots even if orphaned).
    public static func isHiddenLineageChild(
        sideChatOfThreadID: String?,
        lineageRelationship: String?,
        botWorkKind: String?
    ) -> Bool {
        if let sideChat = sideChatOfThreadID, !sideChat.isEmpty {
            return true
        }
        if lineageRelationship?.lowercased() == "subagent" {
            return botWorkKind?.lowercased() != "coding"
        }
        return false
    }

    /// True when the lineage fields represent an unpinned folded launched child
    /// (folds under its launcher when that launcher is in scope).
    public static func isFoldedLaunchedChild(
        isPinned: Bool,
        launchedBy: String?,
        launchedByVia: String?,
        launchedByEnvironmentID: String?,
        sideChatOfThreadID: String?,
        lineageRelationship: String?,
        botWorkKind: String?
    ) -> Bool {
        if let sideChat = sideChatOfThreadID, !sideChat.isEmpty {
            return false
        }
        if lineageRelationship?.lowercased() == "subagent" {
            return false
        }
        guard !isPinned, let launchedBy, !launchedBy.isEmpty else {
            return false
        }
        if launchedBy.lowercased() == "promotion" {
            return false
        }
        if launchedByVia != "delegate_task" {
            return true
        }
        return launchedByEnvironmentID.map { !$0.isEmpty } ?? false
    }

    private var effectiveLaunchedBy: String? {
        launchOrigin?.kind ?? launchedBy
    }

    private var effectiveLaunchedByVia: String? {
        launchOrigin?.via ?? launchedByVia
    }

    private var effectiveLaunchedByEnvironmentID: String? {
        launchOrigin?.environmentID ?? launchedByEnvironmentID
    }

    /// True when this thread is a hidden subagent or side chat (always excluded from top-level browse roots).
    public var isHiddenLineageChild: Bool {
        Self.isHiddenLineageChild(
            sideChatOfThreadID: sideChatOfThreadID,
            lineageRelationship: lineageRelationship,
            botWorkKind: botWorkKind
        )
    }

    /// True when this thread is an unpinned folded launched child (folds under its launcher when in scope).
    public var isFoldedLaunchedChild: Bool {
        if isOwnerGone || organizedParent == .detached {
            return false
        }
        if case .parent = organizedParent {
            return false
        }
        if let directParent = parentThreadID, !directParent.isEmpty {
            return false
        }
        return Self.isFoldedLaunchedChild(
            isPinned: isPinned,
            launchedBy: effectiveLaunchedBy,
            launchedByVia: effectiveLaunchedByVia,
            launchedByEnvironmentID: effectiveLaunchedByEnvironmentID,
            sideChatOfThreadID: sideChatOfThreadID,
            lineageRelationship: lineageRelationship,
            botWorkKind: botWorkKind
        )
    }

    /// True when this thread is a hidden subagent, side chat, or unpinned folded launched/organized child
    /// (not a top-level browse root).
    public var isFoldedChild: Bool {
        if isHiddenLineageChild {
            return true
        }
        if isOwnerGone {
            return effectiveLaunchedByVia == "delegate_task" && organizedParent == .unspecified
        }
        if organizedParent == .detached {
            return false
        }
        if !isPinned, case .parent(let target) = organizedParent, !target.isEmpty {
            return true
        }
        if let directParent = parentThreadID, !directParent.isEmpty {
            return botWorkKind?.lowercased() != "coding"
        }
        return isFoldedLaunchedChild
    }

    /// True when this thread belongs in top-level browse root listings (excludes hidden subagents,
    /// side chats, and unpinned folded launched children).
    public var isTopLevelRoot: Bool {
        !isFoldedChild
    }

    /// True when this thread should appear as a top-level browse row when viewing `machineID` (`nil` = all machines).
    /// Keeps cross-machine folded launched children visible in their host machine's single-machine view when their
    /// launcher lives on another machine.
    public func isVisibleBrowseRoot(inMachineID machineID: String?) -> Bool {
        if isTopLevelRoot {
            return true
        }
        guard let machineID, !machineID.isEmpty,
              isFoldedLaunchedChild,
              let launcherEnv = effectiveLaunchedByEnvironmentID, !launcherEnv.isEmpty else {
            return false
        }
        return launcherEnv != machineID
    }

    /// Walks `sideChatOfThreadID` / `organizedParent` / `parentThreadID` / `lineageParentThreadID` / `launchOrigin`
    /// from a folded child to find its top-level root launcher in `byID` / `byScopedKey`, with cycle protection.
    /// Only uses `effectiveLaunchedByEnvironmentID` when traversing a `launchedBy` edge — never on `sideChatOfThreadID`,
    /// `organizedParent`, or local subagent `parentThreadID` / `lineageParentThreadID`.
    public static func rootLauncher(
        for child: ThreadSummary,
        byID: [String: ThreadSummary],
        byScopedKey: [String: ThreadSummary]
    ) -> ThreadSummary? {
        rootLauncher(
            for: child,
            lookupByID: { byID[$0] },
            lookupByScopedKey: { byScopedKey[$0] }
        )
    }

    public static func rootLauncher(
        for child: ThreadSummary,
        lookupByID: (String) -> ThreadSummary?,
        lookupByScopedKey: (String) -> ThreadSummary?
    ) -> ThreadSummary? {
        guard !child.isTopLevelRoot else { return nil }
        var visited: Set<String> = [child.id]
        var current = child
        while true {
            let parentRef: String?
            let isTraversingLaunchedByEdge: Bool
            if let sideChat = current.sideChatOfThreadID, !sideChat.isEmpty {
                parentRef = sideChat
                isTraversingLaunchedByEdge = false
            } else if !current.isPinned, case .parent(let organizedTarget) = current.organizedParent, !organizedTarget.isEmpty {
                parentRef = organizedTarget
                isTraversingLaunchedByEdge = false
            } else if let directParent = current.parentThreadID, !directParent.isEmpty {
                parentRef = directParent
                isTraversingLaunchedByEdge = false
            } else if let lineageParent = current.lineageParentThreadID, !lineageParent.isEmpty {
                parentRef = lineageParent
                let isLocalSubagent = current.lineageRelationship?.lowercased() == "subagent"
                isTraversingLaunchedByEdge = !isLocalSubagent && (current.effectiveLaunchedBy.map { !$0.isEmpty } ?? false)
            } else if let origin = current.launchOrigin, !origin.threadID.isEmpty {
                parentRef = origin.threadID
                isTraversingLaunchedByEdge = true
            } else {
                parentRef = nil
                isTraversingLaunchedByEdge = false
            }
            guard let parentRef else { return nil }
            let parentEnv: String
            if isTraversingLaunchedByEdge,
               let env = current.effectiveLaunchedByEnvironmentID, !env.isEmpty {
                parentEnv = env
            } else {
                parentEnv = current.machineID
            }
            let scopedKey = HostScopedThreadID.format(
                environmentID: parentEnv,
                threadID: HostScopedThreadID.rawThreadID(from: parentRef)
            )
            let directMatch = lookupByID(parentRef).flatMap { candidate in
                (candidate.machineID == parentEnv || HostScopedThreadID.parse(parentRef) != nil) ? candidate : nil
            }
            guard let parent = lookupByScopedKey(scopedKey) ?? directMatch else {
                return nil
            }
            guard visited.insert(parent.id).inserted else {
                return nil
            }
            if parent.isTopLevelRoot {
                return parent
            }
            current = parent
        }
    }

    /// The same thread under a new title (every other field kept).
    public func renamed(_ title: String) -> ThreadSummary {
        var copy = self
        copy.title = title
        return copy
    }

    /// The same thread pinned or unpinned (every other field kept).
    public func pinned(_ isPinned: Bool) -> ThreadSummary {
        var copy = self
        copy.isPinned = isPinned
        return copy
    }

    /// The same thread archived or restored; archiving also unpins it.
    public func archived(_ isArchived: Bool) -> ThreadSummary {
        var copy = self
        copy.isArchived = isArchived
        if isArchived { copy.isPinned = false }
        return copy
    }

    /// Returns a copy updating selected metadata fields while preserving lineage, launch, and child-count fields.
    public func copying(
        projectName: String? = nil,
        unreadCount: Int? = nil,
        isPinned: Bool? = nil,
        isArchived: Bool? = nil,
        projectTitle: String?? = nil,
        projectWorkspaceRoot: String?? = nil,
        providerID: String?? = nil,
        childCounts: ThreadChildCounts? = nil
    ) -> ThreadSummary {
        var copy = ThreadSummary(
            id: id,
            title: title,
            projectName: projectName ?? self.projectName,
            machineName: machineName,
            previewText: previewText,
            runState: runState,
            unreadCount: unreadCount ?? self.unreadCount,
            isPinned: isPinned ?? self.isPinned,
            isArchived: isArchived ?? self.isArchived,
            isOwnedAgent: isOwnedAgent,
            machineID: machineID,
            status: status,
            projectID: projectID,
            projectTitle: projectTitle ?? self.projectTitle,
            projectWorkspaceRoot: projectWorkspaceRoot ?? self.projectWorkspaceRoot,
            updatedAt: updatedAt,
            lastPromptAt: lastPromptAt,
            providerID: providerID ?? self.providerID,
            botSession: botSession,
            botID: botID,
            botWorkKind: botWorkKind,
            launchedBy: launchedBy,
            launchedByVia: launchedByVia,
            launchedByEnvironmentID: launchedByEnvironmentID,
            lineageParentThreadID: lineageParentThreadID,
            lineageRelationship: lineageRelationship,
            sideChatOfThreadID: sideChatOfThreadID,
            parentThreadID: parentThreadID,
            launchOrigin: launchOrigin,
            organizedParent: organizedParent,
            childCounts: childCounts ?? self.childCounts,
            externalJob: externalJob,
            cardSequence: cardSequence,
            titleSource: titleSource
        )
        (copy.lastActivityAt, copy.createdAt, copy.cardUpdatedAt, copy.isOwnerGone) = (lastActivityAt, createdAt, cardUpdatedAt, isOwnerGone)
        (copy.codexSessionID, copy.worksInWorktree, copy.isBusyOnHost, copy.place) = (codexSessionID, worksInWorktree, isBusyOnHost, place)
        return copy
    }

    public init(
        id: String,
        title: String,
        projectName: String,
        machineName: String,
        previewText: String,
        runState: ThreadRunState,
        unreadCount: Int,
        isPinned: Bool,
        isArchived: Bool = false,
        isOwnedAgent: Bool = true,
        machineID: String = "",
        status: ThreadListStatus? = nil,
        projectID: String = "",
        projectTitle: String? = nil,
        projectWorkspaceRoot: String? = nil,
        updatedAt: Date? = nil,
        lastPromptAt: Date? = nil,
        providerID: String? = nil,
        botSession: Bool? = nil,
        botID: String? = nil,
        botWorkKind: String? = nil,
        launchedBy: String? = nil,
        launchedByVia: String? = nil,
        launchedByEnvironmentID: String? = nil,
        lineageParentThreadID: String? = nil,
        lineageRelationship: String? = nil,
        sideChatOfThreadID: String? = nil,
        parentThreadID: String? = nil,
        launchOrigin: ThreadLaunchOrigin? = nil,
        organizedParent: ThreadOrganizedParentOverride = .unspecified,
        childCounts: ThreadChildCounts = .zero,
        externalJob: ExternalJobRef? = nil,
        cardSequence: UInt64 = 0,
        titleSource: String? = nil
    ) {
        self.id = id
        self.title = title
        self.projectName = projectName
        self.machineID = machineID.isEmpty ? machineName : machineID
        self.machineName = machineName
        self.previewText = previewText
        self.updatedAt = updatedAt
        self.lastPromptAt = lastPromptAt
        self.providerID = providerID
        self.status = status ?? ThreadListStatus(runState: runState)
        self.projectID = projectID
        self.projectTitle = projectTitle
        self.projectWorkspaceRoot = projectWorkspaceRoot
        self.unreadCount = unreadCount
        self.isPinned = isPinned
        self.isArchived = isArchived
        self.isOwnedAgent = isOwnedAgent
        self.botSession = botSession
        self.botID = botID
        self.botWorkKind = botWorkKind
        self.launchedBy = launchedBy
        self.launchedByVia = launchedByVia
        self.launchedByEnvironmentID = launchedByEnvironmentID
        self.lineageParentThreadID = lineageParentThreadID
        self.lineageRelationship = lineageRelationship
        self.sideChatOfThreadID = sideChatOfThreadID
        self.parentThreadID = parentThreadID
        self.launchOrigin = launchOrigin
        self.organizedParent = organizedParent
        self.childCounts = childCounts
        self.externalJob = externalJob
        self.cardSequence = cardSequence
        self.titleSource = titleSource
    }
}
