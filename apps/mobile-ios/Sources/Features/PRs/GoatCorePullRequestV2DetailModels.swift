import Foundation

// MARK: - Pull Request Detail, Activity, Guide, Diff & Thread Link Models

public enum PullRequestReactionKind: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    case thumbsUp = "thumbs-up"
    case thumbsDown = "thumbs-down"
    case laugh
    case hooray
    case confused
    case heart
    case rocket
    case eyes

    public var id: String { rawValue }

    public var emoji: String {
        switch self {
        case .thumbsUp: return "👍"
        case .thumbsDown: return "👎"
        case .laugh: return "😄"
        case .hooray: return "🎉"
        case .confused: return "😕"
        case .heart: return "❤️"
        case .rocket: return "🚀"
        case .eyes: return "👀"
        }
    }

    public var accessibilityLabel: String {
        switch self {
        case .thumbsUp: return GoatL10n.sourceTextInContext("reaction", "Thumbs up")
        case .thumbsDown: return GoatL10n.sourceTextInContext("reaction", "Thumbs down")
        case .laugh: return GoatL10n.sourceTextInContext("reaction", "Laugh")
        case .hooray: return GoatL10n.sourceTextInContext("reaction", "Hooray")
        case .confused: return GoatL10n.sourceTextInContext("reaction", "Confused")
        case .heart: return GoatL10n.sourceTextInContext("reaction", "Heart")
        case .rocket: return GoatL10n.sourceTextInContext("reaction", "Rocket")
        case .eyes: return GoatL10n.sourceTextInContext("reaction", "Eyes")
        }
    }
}

public struct PullRequestReactionSummary: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { content.rawValue }
    public let content: PullRequestReactionKind
    public var count: Int
    public var viewerHasReacted: Bool

    public init(content: PullRequestReactionKind, count: Int, viewerHasReacted: Bool) {
        self.content = content
        self.count = count
        self.viewerHasReacted = viewerHasReacted
    }
}

public enum PullRequestCommentKind: String, Sendable, Equatable, Hashable, Codable {
    case issueComment = "issue-comment"
    case reviewComment = "review-comment"
    case reviewSummary = "review-summary"
}

public struct PullRequestStackExpectedHead: Sendable, Equatable, Hashable, Codable {
    public let number: Int
    public let headSha: String

    public init(number: Int, headSha: String) {
        self.number = number
        self.headSha = headSha
    }
}

public enum PullRequestMutationAction: Sendable, Equatable, Hashable {
    /// headSha is the commit the person looked at. The host refuses the merge when the pull request has moved on.
    case merge(method: PrMergeMethod, headSha: String? = nil)
    case mergeStack(stackNumber: Int, method: PrMergeMethod, expectedHeads: [PullRequestStackExpectedHead])
    case enableAutoMerge(method: PrMergeMethod)
    case disableAutoMerge
    case close
    case reopen
    case ready
    case draft
    case revert
    case deleteBranch
    case approveWorkflows
    case updateBranch(method: String)
}

public struct PullRequestFieldUpdate: Sendable, Equatable, Hashable {
    public let title: String?
    public let body: String?
    public let maintainerCanModify: Bool?

    public init(title: String? = nil, body: String? = nil, maintainerCanModify: Bool? = nil) {
        self.title = title
        self.body = body
        self.maintainerCanModify = maintainerCanModify
    }
}

public struct PullRequestCapabilities: Sendable, Equatable {
    public let diff: Bool
    public let comment: Bool
    public let labels: Bool
    public let requestReviewers: Bool
    public let listReviewerCandidates: Bool
    public let searchReviewerCandidates: Bool
    public let deleteBranch: Bool
    public let maintainerCanModify: Bool
    public let mentions: Bool
    public let referenceSigils: [String]
    public let allowedMergeMethods: [PrMergeMethod]
    public let allowedUpdateMethods: [String]
    public let autoMerge: Bool
    public let reviewGuidesEnabled: Bool
    public let canGenerateReviewGuide: Bool
    public let canEditChangeRequest: Bool
    public let canEditMaintainerEdits: Bool
    public let canReact: Bool
    public let canWrite: Bool
    public let canWatch: Bool
    public let supportsStackActions: Bool
    public let canApproveWorkflows: Bool
    public let waitingWorkflowsCount: Int
    public let canToggleFilesViewed: Bool
    public let reviewPermissions: PRReviewPermissions
    /// Allowed by the host, the viewer and this phone.
    public let forgeActions: Set<PullRequestForgeActionKind>

    public init(
        diff: Bool = true,
        comment: Bool = true,
        labels: Bool = true,
        requestReviewers: Bool = true,
        listReviewerCandidates: Bool = true,
        searchReviewerCandidates: Bool = true,
        deleteBranch: Bool = false,
        maintainerCanModify: Bool = true,
        mentions: Bool = true,
        referenceSigils: [String] = ["#"],
        allowedMergeMethods: [PrMergeMethod] = [.squash, .merge, .rebase],
        allowedUpdateMethods: [String] = ["merge", "rebase"],
        autoMerge: Bool = true,
        reviewGuidesEnabled: Bool = true,
        canGenerateReviewGuide: Bool = true,
        canEditChangeRequest: Bool = true,
        canEditMaintainerEdits: Bool = true,
        canReact: Bool = true,
        canWrite: Bool = true,
        canWatch: Bool = true,
        supportsStackActions: Bool = true,
        canApproveWorkflows: Bool = false,
        waitingWorkflowsCount: Int = 0,
        canToggleFilesViewed: Bool = true,
        reviewPermissions: PRReviewPermissions = PRReviewPermissions(),
        forgeActions: Set<PullRequestForgeActionKind> = []
    ) {
        self.diff = diff
        self.comment = comment
        self.labels = labels
        self.requestReviewers = requestReviewers
        self.listReviewerCandidates = listReviewerCandidates
        self.searchReviewerCandidates = searchReviewerCandidates
        self.deleteBranch = deleteBranch
        self.maintainerCanModify = maintainerCanModify
        self.mentions = mentions
        self.referenceSigils = referenceSigils
        self.allowedMergeMethods = allowedMergeMethods
        self.allowedUpdateMethods = allowedUpdateMethods
        self.autoMerge = autoMerge
        self.reviewGuidesEnabled = reviewGuidesEnabled
        self.canGenerateReviewGuide = canGenerateReviewGuide
        self.canEditChangeRequest = canEditChangeRequest
        self.canEditMaintainerEdits = canEditMaintainerEdits
        self.canReact = canReact
        self.canWrite = canWrite
        self.canWatch = canWatch
        self.supportsStackActions = supportsStackActions
        self.canApproveWorkflows = canApproveWorkflows
        self.waitingWorkflowsCount = waitingWorkflowsCount
        self.canToggleFilesViewed = canToggleFilesViewed
        self.reviewPermissions = reviewPermissions
        self.forgeActions = forgeActions
    }
}

public struct PullRequestReviewerEntry: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: String
    public let login: String
    public let name: String?
    public let avatarUrl: String?
    public let isTeam: Bool
    public let reviewState: String? // "APPROVED", "CHANGES_REQUESTED", "COMMENTED", nil (pending)
    public let isOutdated: Bool
    public let isRequested: Bool

    public init(
        id: String,
        login: String,
        name: String? = nil,
        avatarUrl: String? = nil,
        isTeam: Bool = false,
        reviewState: String? = nil,
        isOutdated: Bool = false,
        isRequested: Bool = false
    ) {
        self.id = id
        self.login = login
        self.name = name
        self.avatarUrl = avatarUrl
        self.isTeam = isTeam
        self.reviewState = reviewState
        self.isOutdated = isOutdated
        self.isRequested = isRequested
    }
}

public struct PullRequestReviewerInput: Sendable, Equatable, Hashable, Codable {
    public let id: String
    public let isTeam: Bool

    public init(id: String, isTeam: Bool = false) {
        self.id = id
        self.isTeam = isTeam
    }
}

/// The merge queue of the base branch (PullRequestMergeQueue in forge.rs). entryState is nil while the pull request
/// is not in the queue.
public struct PullRequestMergeQueueState: Sendable, Equatable, Hashable {
    public let enabled: Bool
    public let autoMergeAllowed: Bool
    public let entryState: String?

    public init(enabled: Bool, autoMergeAllowed: Bool = false, entryState: String? = nil) {
        self.enabled = enabled
        self.autoMergeAllowed = autoMergeAllowed
        self.entryState = entryState
    }
}

public struct PullRequestDetailRecord: Sendable, Equatable {
    public let entry: PullRequestListEntry
    public let body: String
    public let checks: [PrCheckRunItem]
    public let checksUrl: String?
    public let reviewers: [PullRequestReviewerEntry]
    public let maintainerCanModify: Bool
    public let autoMergeMethod: PrMergeMethod?
    public let mergeBlockedReason: String?
    public let behindBy: Int
    public let reactions: [PullRequestReactionSummary]
    public let capabilities: PullRequestCapabilities
    public let isConnected: Bool
    public let mergeQueue: PullRequestMergeQueueState?

    public init(
        entry: PullRequestListEntry,
        body: String,
        checks: [PrCheckRunItem] = [],
        checksUrl: String? = nil,
        reviewers: [PullRequestReviewerEntry] = [],
        maintainerCanModify: Bool = false,
        autoMergeMethod: PrMergeMethod? = nil,
        mergeBlockedReason: String? = nil,
        behindBy: Int = 0,
        reactions: [PullRequestReactionSummary] = [],
        capabilities: PullRequestCapabilities = PullRequestCapabilities(),
        isConnected: Bool = true,
        mergeQueue: PullRequestMergeQueueState? = nil
    ) {
        self.entry = entry
        self.body = body
        self.checks = checks
        self.checksUrl = checksUrl
        self.reviewers = reviewers
        self.maintainerCanModify = maintainerCanModify
        self.autoMergeMethod = autoMergeMethod
        self.mergeBlockedReason = mergeBlockedReason
        self.behindBy = behindBy
        self.reactions = reactions
        self.capabilities = capabilities
        self.isConnected = isConnected
        self.mergeQueue = mergeQueue
    }
}

extension PullRequestDetailRecord {
    /// Whether the pull request itself differs. What this person may do and auto-merge can come from other answers, the state of
    /// all checks is derived from them, and the update time can be the time a machine looked last.
    func differsInContent(from other: PullRequestDetailRecord) -> Bool {
        let a = entry, b = other.entry
        return a.title != b.title || a.state != b.state || a.isDraft != b.isDraft || a.mergeability != b.mergeability
            || a.headSha != b.headSha || a.headBranch != b.headBranch || a.baseBranch != b.baseBranch || a.labels != b.labels
            || a.reviewDecision != b.reviewDecision || a.additions != b.additions || a.deletions != b.deletions
            || a.changedFiles != b.changedFiles || body != other.body || checks != other.checks || reviewers != other.reviewers
            || mergeBlockedReason != other.mergeBlockedReason || behindBy != other.behindBy || reactions != other.reactions
            || mergeQueue != other.mergeQueue
    }
}

public struct PullRequestStackLayer: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { "\(repository)#\(number)" }
    public let projectId: String
    public let repository: String
    public let number: Int
    public let title: String?
    public let headBranch: String
    public let headSha: String?
    public let state: PrState
    public let isDraft: Bool
    public let position: Int
    public let total: Int
    public let isCurrent: Bool

    public init(
        projectId: String,
        repository: String,
        number: Int,
        title: String? = nil,
        headBranch: String,
        headSha: String? = nil,
        state: PrState,
        isDraft: Bool = false,
        position: Int,
        total: Int,
        isCurrent: Bool = false
    ) {
        self.projectId = projectId
        self.repository = repository
        self.number = number
        self.title = title
        self.headBranch = headBranch
        self.headSha = headSha
        self.state = state
        self.isDraft = isDraft
        self.position = position
        self.total = total
        self.isCurrent = isCurrent
    }
}

public struct PullRequestStackRecord: Sendable, Equatable, Hashable, Codable {
    public let number: Int
    public let baseBranch: String
    public let layers: [PullRequestStackLayer]
    public let isFresh: Bool

    public init(number: Int = 0, baseBranch: String, layers: [PullRequestStackLayer], isFresh: Bool = true) {
        self.number = number
        self.baseBranch = baseBranch
        self.layers = layers
        self.isFresh = isFresh
    }
}

public struct PullRequestLinkedThread: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: String
    public let environmentId: String
    public let title: String
    public let isSettled: Bool
    public let isArchived: Bool

    public init(
        id: String,
        environmentId: String,
        title: String,
        isSettled: Bool = false,
        isArchived: Bool = false
    ) {
        self.id = id
        self.environmentId = environmentId
        self.title = title
        self.isSettled = isSettled
        self.isArchived = isArchived
    }
}
