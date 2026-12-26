import Foundation

// MARK: - Activity

public struct PullRequestActivityComment: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: String
    public let kind: PullRequestCommentKind
    public let author: PullRequestActor?
    public let body: String
    public let path: String?
    public let reviewState: String? // "APPROVED", "CHANGES_REQUESTED", "COMMENTED", "DISMISSED"
    public let createdAtMs: UInt64
    public let canEdit: Bool
    public var reactions: [PullRequestReactionSummary]
    public let url: String?

    public init(
        id: String,
        kind: PullRequestCommentKind = .issueComment,
        author: PullRequestActor? = nil,
        body: String,
        path: String? = nil,
        reviewState: String? = nil,
        createdAtMs: UInt64 = 0,
        canEdit: Bool = false,
        reactions: [PullRequestReactionSummary] = [],
        url: String? = nil
    ) {
        self.id = id
        self.url = url
        self.kind = kind
        self.author = author
        self.body = body
        self.path = path
        self.reviewState = reviewState
        self.createdAtMs = createdAtMs
        self.canEdit = canEdit
        self.reactions = reactions
    }
}

public struct PullRequestActivityCommit: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { oid }
    public let oid: String
    public let messageHeadline: String
    public let author: PullRequestActor?
    public let committedAtMs: UInt64

    public init(oid: String, messageHeadline: String, author: PullRequestActor? = nil, committedAtMs: UInt64 = 0) {
        self.oid = oid
        self.messageHeadline = messageHeadline
        self.author = author
        self.committedAtMs = committedAtMs
    }
}

public struct PullRequestActivityThread: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let thread: ReviewThread
    public let starter: PullRequestActor?
    public let createdAtMs: UInt64
    public let nextCommentsCursor: String?
    public let commentMetadataByID: [String: PullRequestThreadCommentMeta]
    /// Links of its comments and of the reviews that posted them.
    public let linkURLs: [String]

    public init(
        id: String,
        thread: ReviewThread,
        starter: PullRequestActor? = nil,
        createdAtMs: UInt64 = 0,
        nextCommentsCursor: String? = nil,
        commentMetadataByID: [String: PullRequestThreadCommentMeta] = [:],
        linkURLs: [String] = []
    ) {
        self.id = id
        self.linkURLs = linkURLs
        self.thread = thread
        self.starter = starter
        self.createdAtMs = createdAtMs
        self.nextCommentsCursor = nextCommentsCursor
        self.commentMetadataByID = commentMetadataByID
    }
}

public struct PullRequestThreadCommentMeta: Sendable, Equatable, Hashable, Codable {
    public let avatarUrl: String?
    public let isBot: Bool
    public let canEdit: Bool
    public var reactions: [PullRequestReactionSummary]

    public init(avatarUrl: String? = nil, isBot: Bool = false, canEdit: Bool = false, reactions: [PullRequestReactionSummary] = []) {
        self.avatarUrl = avatarUrl
        self.isBot = isBot
        self.canEdit = canEdit
        self.reactions = reactions
    }
}

public struct PullRequestThreadCommentsPage: Sendable, Equatable {
    public let comments: [ReviewThreadComment]
    public let metadataByID: [String: PullRequestThreadCommentMeta]
    public let nextCursor: String?

    public init(
        comments: [ReviewThreadComment],
        metadataByID: [String: PullRequestThreadCommentMeta] = [:],
        nextCursor: String? = nil
    ) {
        self.comments = comments
        self.metadataByID = metadataByID
        self.nextCursor = nextCursor
    }
}

public struct PullRequestActivityRecord: Sendable, Equatable {
    public let comments: [PullRequestActivityComment]
    public let discussions: [PullRequestActivityThread]
    public let commits: [PullRequestActivityCommit]
    public let prReactions: [PullRequestReactionSummary]
    public let truncated: Bool

    public init(
        comments: [PullRequestActivityComment] = [],
        discussions: [PullRequestActivityThread] = [],
        commits: [PullRequestActivityCommit] = [],
        prReactions: [PullRequestReactionSummary] = [],
        truncated: Bool = false
    ) {
        self.comments = comments
        self.discussions = discussions
        self.commits = commits
        self.prReactions = prReactions
        self.truncated = truncated
    }
}

// MARK: - Diff Pages, Change Breakdown & Withheld Files

public struct PullRequestWithheldFileInfo: Sendable, Equatable, Hashable, Codable {
    public let path: String
    public let additions: Int
    public let deletions: Int
    public let revision: String?

    public init(path: String, additions: Int, deletions: Int, revision: String? = nil) {
        self.path = path
        self.additions = additions
        self.deletions = deletions
        self.revision = revision
    }
}

public struct PullRequestDiffPage: Sendable, Equatable {
    public let headSha: String
    public let files: [DiffFileDetail]
    public let withheldFiles: [PullRequestWithheldFileInfo]
    public let nextCursor: String?
    public let truncationNotice: String?

    public init(
        headSha: String,
        files: [DiffFileDetail],
        withheldFiles: [PullRequestWithheldFileInfo] = [],
        nextCursor: String? = nil,
        truncationNotice: String? = nil
    ) {
        self.headSha = headSha
        self.files = files
        self.withheldFiles = withheldFiles
        self.nextCursor = nextCursor
        self.truncationNotice = truncationNotice
    }
}

public struct PullRequestChangeBreakdownItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { label }
    public let label: String
    public let additions: Int
    public let deletions: Int

    public init(label: String, additions: Int, deletions: Int) {
        self.label = label
        self.additions = additions
        self.deletions = deletions
    }
}

// MARK: - Review Guide

public enum PullRequestGuideAttentionKind: String, Sendable, Equatable, Hashable, Codable {
    case tradeoff
    case contract
    case product
    case risk
    case accessibility

    public var label: String {
        switch self {
        case .tradeoff: return GoatL10n.sourceText("A tradeoff to weigh")
        case .contract: return GoatL10n.sourceText("A contract to check")
        case .product: return GoatL10n.sourceText("A product call")
        case .risk: return GoatL10n.sourceText("A risk to judge")
        case .accessibility: return GoatL10n.sourceText("An accessibility call")
        }
    }
}

public struct PullRequestGuideAttention: Sendable, Equatable, Hashable, Codable {
    public let kind: PullRequestGuideAttentionKind
    public let note: String

    public init(kind: PullRequestGuideAttentionKind, note: String) {
        self.kind = kind
        self.note = note
    }
}

public struct PullRequestGuideExcerpt: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { "\(path):\(side):\(start)-\(end)" }
    public let path: String
    public let side: String
    public let start: Int
    public let end: Int
    public let caption: String?

    public init(path: String, side: String = "new", start: Int, end: Int, caption: String? = nil) {
        self.path = path
        self.side = side
        self.start = start
        self.end = end
        self.caption = caption
    }
}

public struct PullRequestGuideNote: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { "\(path):\(line):\(title)" }
    public let title: String
    public let path: String
    public let line: Int
    public let body: String

    public init(title: String, path: String, line: Int, body: String) {
        self.title = title
        self.path = path
        self.line = line
        self.body = body
    }
}

public struct PullRequestGuideFileRef: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { path }
    public let path: String
    public let note: String?

    public init(path: String, note: String? = nil) {
        self.path = path
        self.note = note
    }
}

public struct PullRequestGuideStop: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: Int { position }
    public let position: Int
    public let title: String
    public let summary: String
    public let attention: PullRequestGuideAttention?
    public let excerpts: [PullRequestGuideExcerpt]
    public let notes: [PullRequestGuideNote]
    public let files: [PullRequestGuideFileRef]
    public let questions: [String]

    public init(
        position: Int,
        title: String,
        summary: String,
        attention: PullRequestGuideAttention? = nil,
        excerpts: [PullRequestGuideExcerpt] = [],
        notes: [PullRequestGuideNote] = [],
        files: [PullRequestGuideFileRef] = [],
        questions: [String] = []
    ) {
        self.position = position
        self.title = title
        self.summary = summary
        self.attention = attention
        self.excerpts = excerpts
        self.notes = notes
        self.files = files
        self.questions = questions
    }
}

public struct PullRequestReviewGuide: Sendable, Equatable, Hashable, Codable {
    public let headSha: String
    public let generatedAt: String
    public let fileCount: Int
    public let stops: [PullRequestGuideStop]

    public init(headSha: String, generatedAt: String, fileCount: Int, stops: [PullRequestGuideStop]) {
        self.headSha = headSha
        self.generatedAt = generatedAt
        self.fileCount = fileCount
        self.stops = stops
    }
}

public enum PullRequestGuideRunState: Sendable, Equatable, Hashable {
    case idle
    case running(startedLabel: String?)
    case failed(headSha: String, detail: String)
}

public struct PullRequestReviewGuideEnvelope: Sendable, Equatable {
    public let enabled: Bool
    public let canWrite: Bool
    public let currentHeadSha: String
    public let guide: PullRequestReviewGuide?
    public let runState: PullRequestGuideRunState

    public init(
        enabled: Bool = true,
        canWrite: Bool = true,
        currentHeadSha: String,
        guide: PullRequestReviewGuide?,
        runState: PullRequestGuideRunState = .idle
    ) {
        self.enabled = enabled
        self.canWrite = canWrite
        self.currentHeadSha = currentHeadSha
        self.guide = guide
        self.runState = runState
    }
}

// MARK: - Candidates & Thread Linked PRs

public struct PullRequestLabelCandidatesResult: Sendable, Equatable {
    public let labels: [PullRequestLabelItem]
    public let truncated: Bool

    public init(labels: [PullRequestLabelItem], truncated: Bool = false) {
        self.labels = labels
        self.truncated = truncated
    }
}

public struct PullRequestReviewerCandidatesResult: Sendable, Equatable {
    public let reviewers: [PullRequestReviewerEntry]
    public let truncated: Bool

    public init(reviewers: [PullRequestReviewerEntry], truncated: Bool = false) {
        self.reviewers = reviewers
        self.truncated = truncated
    }
}

public struct ThreadLinkedPullRequestRecord: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { url }
    public let environmentId: String
    public let projectId: String
    public let repository: String
    public let number: Int
    public let host: String?
    public let url: String
    public let title: String?
    public let state: PrState?
    public let isDraft: Bool
    public let mergeability: PrMergeableState
    public let author: PullRequestActor?
    public let checksState: PrCheckRollupState
    public let reviewDecision: PullRequestListReviewStatus
    public let additions: Int
    public let deletions: Int
    public let updatedAtMs: UInt64?
    public let stack: PullRequestStackPosition?
    public let depth: Int
    public let source: String // "manual" | "branch" | "stack"
    public let isWatching: Bool
    public let canLink: Bool
    public let canWatch: Bool
    public let canEdit: Bool

    public init(
        environmentId: String,
        projectId: String,
        repository: String,
        number: Int,
        host: String? = nil,
        url: String,
        title: String? = nil,
        state: PrState? = nil,
        isDraft: Bool = false,
        mergeability: PrMergeableState = .unknown,
        author: PullRequestActor? = nil,
        checksState: PrCheckRollupState = .empty,
        reviewDecision: PullRequestListReviewStatus = .none,
        additions: Int = 0,
        deletions: Int = 0,
        updatedAtMs: UInt64? = nil,
        stack: PullRequestStackPosition? = nil,
        depth: Int = 0,
        source: String = "manual",
        isWatching: Bool = false,
        canLink: Bool = true,
        canWatch: Bool = true,
        canEdit: Bool = true
    ) {
        self.environmentId = environmentId
        self.projectId = projectId
        self.repository = repository
        self.number = number
        self.host = host
        self.url = url
        self.title = title
        self.state = state
        self.isDraft = isDraft
        self.mergeability = mergeability
        self.author = author
        self.checksState = checksState
        self.reviewDecision = reviewDecision
        self.additions = additions
        self.deletions = deletions
        self.updatedAtMs = updatedAtMs
        self.stack = stack
        self.depth = depth
        self.source = source
        self.isWatching = isWatching
        self.canLink = canLink
        self.canWatch = canWatch
        self.canEdit = canEdit
    }

    public var isOpenOrPending: Bool {
        state == nil || state == .open || state == .draft
    }

    public var target: GoatPullRequestTarget {
        GoatPullRequestTarget(
            environmentId: environmentId,
            projectId: projectId,
            repository: repository,
            number: number,
            host: host,
            navigationUrl: url
        )
    }
}
