import Foundation

/// Terminal permissions and host OS, as used by RN ThreadTerminalRouteScreen.tsx:117 and TerminalOverlayControls.tsx:36-49.
public struct TerminalAccess: Sendable, Equatable {
    public let canRead: Bool
    public let canOperate: Bool
    public let isMac: Bool
    public init(canRead: Bool, canOperate: Bool, isMac: Bool) {
        self.canRead = canRead
        self.canOperate = canOperate
        self.isMac = isMac
    }
}

// MARK: - Terminal Models (aligned 1:1 with M1-H1 `domains_mvp_ffi::terminal`)

public enum TerminalStatus: String, Sendable, Equatable, Codable {
    case starting
    case running
    case reconnecting
    case exited
    case closed
    case error

    public var label: String {
        switch self {
        case .starting: return GoatL10n.sourceText("Starting")
        case .running: return GoatL10n.sourceText("Running")
        case .reconnecting: return GoatL10n.sourceText("Reconnecting")
        case .exited: return GoatL10n.sourceText("Exited")
        case .closed: return GoatL10n.sourceText("Closed")
        case .error: return GoatL10n.sourceText("Disconnected")
        }
    }

    public var isInteractive: Bool {
        self == .running || self == .starting
    }
}

public struct TerminalDimensions: Sendable, Equatable, Hashable {
    public let cols: Int
    public let rows: Int

    public init(cols: Int = 80, rows: Int = 24) {
        self.cols = cols
        self.rows = rows
    }
}

public struct TerminalCursor: Sendable, Equatable, Hashable {
    public let epoch: UInt64
    public let byteOffset: UInt64

    public init(epoch: UInt64 = 1, byteOffset: UInt64 = 0) {
        self.epoch = epoch
        self.byteOffset = byteOffset
    }
}

public struct TerminalMetadata: Sendable, Equatable, Hashable {
    public let title: String
    public let scrollbackLines: Int
    public let scrollbackLimit: Int
    public let altScreen: Bool
    public let bellCount: UInt64
    public let lastOutputAtMs: UInt64?

    public init(
        title: String,
        scrollbackLines: Int,
        scrollbackLimit: Int = 500,
        altScreen: Bool = false,
        bellCount: UInt64 = 0,
        lastOutputAtMs: UInt64? = nil
    ) {
        self.title = title
        self.scrollbackLines = scrollbackLines
        self.scrollbackLimit = scrollbackLimit
        self.altScreen = altScreen
        self.bellCount = bellCount
        self.lastOutputAtMs = lastOutputAtMs
    }
}

public struct TerminalOutputLine: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let text: String

    public init(id: String, text: String) {
        self.id = id
        self.text = text
    }
}

/// What the program in a terminal reports about itself (`TerminalProgramState`, `crates/goat2-contracts/src/terminal.rs`).
public struct TerminalProgramState: Sendable, Equatable, Hashable {
    public enum Kind: String, Sendable, Equatable, Hashable { case idle, working, done, blocked, error }

    public let kind: Kind
    public let title: String?
    public let message: String?

    public init(kind: Kind, title: String? = nil, message: String? = nil) {
        self.kind = kind
        self.title = title
        self.message = message
    }

    /// Nil for a state this build does not know.
    init?(wire: [String: Any]) {
        guard let kind = (wire["state"] as? String).flatMap(Kind.init(rawValue:)) else { return nil }
        func text(_ key: String) -> String? {
            let value = (wire[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return value.isEmpty ? nil : value
        }
        self.init(kind: kind, title: text("title"), message: text("message"))
    }
}

public struct TerminalSessionItem: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { sessionID }
    public let sessionID: String
    public let environmentID: String
    public let threadID: String
    public let cwd: String
    public let worktreePath: String?
    public let status: TerminalStatus
    public let exitCode: Int?
    public let dimensions: TerminalDimensions
    public let metadata: TerminalMetadata
    public let reconnectGeneration: UInt64
    public let cursor: TerminalCursor
    public let outputLines: [TerminalOutputLine]
    /// Set by the Terminals list. The host sends it only to a terminal's subscribers, so it is nil for a terminal this
    /// phone has not opened.
    public var programState: TerminalProgramState?

    public init(
        sessionID: String,
        environmentID: String,
        threadID: String,
        cwd: String,
        worktreePath: String? = nil,
        status: TerminalStatus,
        exitCode: Int? = nil,
        dimensions: TerminalDimensions = TerminalDimensions(),
        metadata: TerminalMetadata,
        reconnectGeneration: UInt64 = 1,
        cursor: TerminalCursor = TerminalCursor(),
        outputLines: [TerminalOutputLine] = []
    ) {
        self.sessionID = sessionID
        self.environmentID = environmentID
        self.threadID = threadID
        self.cwd = cwd
        self.worktreePath = worktreePath
        self.status = status
        self.exitCode = exitCode
        self.dimensions = dimensions
        self.metadata = metadata
        self.reconnectGeneration = reconnectGeneration
        self.cursor = cursor
        self.outputLines = outputLines
    }
}

public struct TerminalSnapshot: Sendable, Equatable {
    public let revision: UInt64
    public let activeSessionID: String?
    public let resizeDebounceMs: UInt64
    public let sessions: [TerminalSessionItem]

    public init(
        revision: UInt64,
        activeSessionID: String?,
        resizeDebounceMs: UInt64 = 150,
        sessions: [TerminalSessionItem]
    ) {
        self.revision = revision
        self.activeSessionID = activeSessionID
        self.resizeDebounceMs = resizeDebounceMs
        self.sessions = sessions
    }
}

// MARK: - Pull Requests Models (aligned 1:1 with M1-H1 `domains_mvp_ffi::prs_types`)

public enum PrState: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case open = "Open"
    case draft = "Draft"
    case merged = "Merged"
    case closed = "Closed"

    public var id: String { rawValue }
}

public enum PrMergeableState: String, Sendable, Equatable, Codable {
    case mergeable
    case conflicting
    case behind
    case blocked
    case unknown

    public var label: String {
        switch self {
        case .mergeable: return "Ready to merge"
        case .conflicting: return "Has conflicts"
        case .behind: return "Behind base"
        case .blocked: return "Merge blocked"
        case .unknown: return "Checking mergeability"
        }
    }
}

public enum PrCheckStatus: String, Sendable, Equatable, Codable {
    case queued
    case inProgress
    case completed
}

public enum PrCheckConclusion: String, Sendable, Equatable, Codable {
    case success
    case failure
    case neutral
    case cancelled
    case timedOut
    case skipped
    case actionRequired
    case pending
}

public enum PrCheckRollupState: String, Sendable, Equatable, Codable {
    case empty
    case passing
    case pending
    case failing
    case cancelled

    public var label: String {
        switch self {
        case .empty: return "No checks"
        case .passing: return "Checks passing"
        case .pending: return "Checks running"
        case .failing: return "Checks failing"
        case .cancelled: return "Checks cancelled"
        }
    }
}

public enum PrReviewEvent: String, Sendable, Equatable, Codable {
    case comment
    case approve
    case requestChanges

    public var label: String {
        switch self {
        case .comment: return "Commented"
        case .approve: return "Approved"
        case .requestChanges: return "Changes requested"
        }
    }
}

public struct PrCheckRunItem: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { checkID }
    public let checkID: String
    public let name: String
    public let status: PrCheckStatus
    public let conclusion: PrCheckConclusion
    public let detailsURL: String?
    public let updatedAtMs: UInt64?

    public init(
        checkID: String,
        name: String,
        status: PrCheckStatus,
        conclusion: PrCheckConclusion,
        detailsURL: String? = nil,
        updatedAtMs: UInt64? = nil
    ) {
        self.checkID = checkID
        self.name = name
        self.status = status
        self.conclusion = conclusion
        self.detailsURL = detailsURL
        self.updatedAtMs = updatedAtMs
    }
}

public struct PrCheckRollupItem: Sendable, Equatable, Hashable {
    public let state: PrCheckRollupState
    public let total: Int
    public let passed: Int
    public let failed: Int
    public let pending: Int
    public let skipped: Int
    public let neutral: Int
    public let cancelled: Int

    public init(
        state: PrCheckRollupState,
        total: Int,
        passed: Int,
        failed: Int,
        pending: Int,
        skipped: Int = 0,
        neutral: Int = 0,
        cancelled: Int = 0
    ) {
        self.state = state
        self.total = total
        self.passed = passed
        self.failed = failed
        self.pending = pending
        self.skipped = skipped
        self.neutral = neutral
        self.cancelled = cancelled
    }
}

public struct PrReviewCommentItem: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { commentID }
    public let commentID: String
    public let author: String
    public let body: String
    public let path: String?
    public let line: Int?
    public let resolved: Bool
    public let createdAtMs: UInt64
    public let event: PrReviewEvent?

    public init(
        commentID: String,
        author: String,
        body: String,
        path: String? = nil,
        line: Int? = nil,
        resolved: Bool = false,
        createdAtMs: UInt64 = 0,
        event: PrReviewEvent? = nil
    ) {
        self.commentID = commentID
        self.author = author
        self.body = body
        self.path = path
        self.line = line
        self.resolved = resolved
        self.createdAtMs = createdAtMs
        self.event = event
    }
}

public struct PrSummaryItem: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { prID }
    public let prID: String
    public let repo: String
    public let number: UInt64
    public let title: String
    public let author: String
    public let state: PrState
    public let mergeable: PrMergeableState
    public let headRef: String
    public let baseRef: String
    public let headSHA: String
    public let observedSeq: UInt64
    public let watched: Bool
    public let checkRollup: PrCheckRollupItem
    public let commentCount: Int
    public let unresolvedCommentCount: Int
    public let changedFilesCount: Int
    public let additions: Int
    public let deletions: Int
    public let updatedAtMs: UInt64

    public init(
        prID: String,
        repo: String,
        number: UInt64,
        title: String,
        author: String,
        state: PrState,
        mergeable: PrMergeableState,
        headRef: String,
        baseRef: String,
        headSHA: String,
        observedSeq: UInt64 = 1,
        watched: Bool = false,
        checkRollup: PrCheckRollupItem,
        commentCount: Int = 0,
        unresolvedCommentCount: Int = 0,
        changedFilesCount: Int = 0,
        additions: Int = 0,
        deletions: Int = 0,
        updatedAtMs: UInt64 = 0
    ) {
        self.prID = prID
        self.repo = repo
        self.number = number
        self.title = title
        self.author = author
        self.state = state
        self.mergeable = mergeable
        self.headRef = headRef
        self.baseRef = baseRef
        self.headSHA = headSHA
        self.observedSeq = observedSeq
        self.watched = watched
        self.checkRollup = checkRollup
        self.commentCount = commentCount
        self.unresolvedCommentCount = unresolvedCommentCount
        self.changedFilesCount = changedFilesCount
        self.additions = additions
        self.deletions = deletions
        self.updatedAtMs = updatedAtMs
    }
}

public struct PrDetailItem: Sendable, Equatable, Hashable {
    public let summary: PrSummaryItem
    public let body: String
    public let url: String?
    public let checks: [PrCheckRunItem]
    public let reviewComments: [PrReviewCommentItem]

    public init(
        summary: PrSummaryItem,
        body: String,
        url: String? = nil,
        checks: [PrCheckRunItem] = [],
        reviewComments: [PrReviewCommentItem] = []
    ) {
        self.summary = summary
        self.body = body
        self.url = url
        self.checks = checks
        self.reviewComments = reviewComments
    }
}

public struct PrFilter: Sendable, Equatable {
    public var state: PrState?
    public var repo: String?
    public var watchedOnly: Bool
    public var searchQuery: String?

    public init(
        state: PrState? = nil,
        repo: String? = nil,
        watchedOnly: Bool = false,
        searchQuery: String? = nil
    ) {
        self.state = state
        self.repo = repo
        self.watchedOnly = watchedOnly
        self.searchQuery = searchQuery
    }
}

public struct PrSnapshot: Sendable, Equatable {
    public let revision: UInt64
    public let filter: PrFilter
    public let totalCount: Int
    public let watchedCount: Int
    public let items: [PrSummaryItem]

    public init(
        revision: UInt64,
        filter: PrFilter,
        totalCount: Int,
        watchedCount: Int,
        items: [PrSummaryItem]
    ) {
        self.revision = revision
        self.filter = filter
        self.totalCount = totalCount
        self.watchedCount = watchedCount
        self.items = items
    }
}

public enum PrMergeMethod: String, CaseIterable, Identifiable, Sendable, Equatable {
    case squash = "Squash"
    case merge = "Merge"
    case rebase = "Rebase"
    /// Adds the commits as they are. Lowercased this is the host's name for it.
    case fastForward = "Fast-forward"

    public var id: String { rawValue }

    /// The name on a button or in a menu. The raw value is saved and sent, so it stays English.
    func title(_ locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .squash: GoatL10n.sourceTextInContext("merge method", "Squash", locale: locale)
        case .merge: GoatL10n.sourceTextInContext("merge method", "Merge", locale: locale)
        case .rebase: GoatL10n.sourceTextInContext("merge method", "Rebase", locale: locale)
        case .fastForward: GoatL10n.sourceTextInContext("merge method", "Fast-forward", locale: locale)
        }
    }

    /// The name inside a sentence. German nouns keep their capital.
    func nameInSentence(_ locale: Locale = GoatL10n.activeLocale) -> String {
        let title = self.title(locale)
        return GoatSupportedLocale.resolve(from: locale) == .de ? title : title.lowercased()
    }
}

public enum PrActionKind: Sendable, Equatable {
    case merge(method: PrMergeMethod, expectedHeadSHA: String)
    case approve(expectedHeadSHA: String)
    case requestChanges(body: String, expectedHeadSHA: String)
    case close(expectedHeadSHA: String)
    case reopen(expectedHeadSHA: String)
}
