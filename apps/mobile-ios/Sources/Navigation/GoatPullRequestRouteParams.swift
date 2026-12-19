import Foundation

/// RN `PullRequestParams` (`apps/mobile/src/features/pull-requests/usePullRequestDiff.ts:26-36`).
public struct GoatPullRequestTarget: Sendable, Hashable, Codable {
    public let environmentId: String
    public let projectId: String
    public let repository: String
    public let number: Int
    public let host: String?
    public let threadId: String?
    public let navigationUrl: String?
    public let navigationId: Int?
    /// Verified host account identifier attached by `PullRequestRoutingClient` (RN `PullRequestRef.expectedAccountId`)
    /// so a routed host rejects execution if its signed-in account changed between probe and dispatch.
    public let expectedAccountId: String?

    public init(
        environmentId: String,
        projectId: String,
        repository: String,
        number: Int,
        host: String? = nil,
        threadId: String? = nil,
        navigationUrl: String? = nil,
        navigationId: Int? = nil,
        expectedAccountId: String? = nil
    ) {
        self.environmentId = environmentId
        self.projectId = projectId
        self.repository = repository
        self.number = number
        self.host = host
        self.threadId = threadId
        self.navigationUrl = navigationUrl
        self.navigationId = navigationId
        self.expectedAccountId = expectedAccountId
    }

    /// Stable in-memory key matching RN `pullRequestReviewKey`.
    public var storageKey: String {
        "\(environmentId)|\(projectId)|\(host ?? "")|\(repository)|\(number)"
    }
}

/// RN `PullRequestDiffParams` (`usePullRequestDiff.ts:38`), used by `PullRequestFiles`.
public struct GoatPullRequestDiffParams: Sendable, Hashable, Codable {
    public let target: GoatPullRequestTarget
    public let commit: String?

    public init(target: GoatPullRequestTarget, commit: String? = nil) {
        self.target = target
        self.commit = commit
    }
}

/// RN `GuideDiffFocus` (`guide/guideDiffFocus.ts:3-8`).
public struct GoatPullRequestDiffFocus: Sendable, Hashable, Codable {
    public let side: String
    public let endSide: String?
    public let start: Int
    public let end: Int

    public init(side: String, endSide: String? = nil, start: Int, end: Int) {
        self.side = side
        self.endSide = endSide
        self.start = start
        self.end = end
    }
}

/// RN `PullRequestFile` route params (`PullRequestRouteScreen.tsx:791-798`).
public struct GoatPullRequestFileParams: Sendable, Hashable, Codable {
    public let target: GoatPullRequestTarget
    public let commit: String?
    public let path: String
    public let fileSelectionId: String?
    public let replacingDraftId: String?
    public let focus: GoatPullRequestDiffFocus?

    public init(
        target: GoatPullRequestTarget,
        commit: String? = nil,
        path: String,
        fileSelectionId: String? = nil,
        replacingDraftId: String? = nil,
        focus: GoatPullRequestDiffFocus? = nil
    ) {
        self.target = target
        self.commit = commit
        self.path = path
        self.fileSelectionId = fileSelectionId
        self.replacingDraftId = replacingDraftId
        self.focus = focus
    }
}

/// RN `GuideStopParams` (`guide/PullRequestGuideScreen.tsx:38-42`).
public struct GoatPullRequestGuideStopParams: Sendable, Hashable, Codable {
    public let target: GoatPullRequestTarget
    public let position: Int
    public let guideHeadSha: String
    public let guideGeneratedAt: String

    public init(
        target: GoatPullRequestTarget,
        position: Int,
        guideHeadSha: String,
        guideGeneratedAt: String
    ) {
        self.target = target
        self.position = position
        self.guideHeadSha = guideHeadSha
        self.guideGeneratedAt = guideGeneratedAt
    }
}

/// RN `PullRequestFilterSearchParams` (`PullRequestFilterSearchScreen.tsx:30-40`).
public struct GoatPullRequestFilterSearchParams: Sendable, Hashable, Codable {
    public enum Kind: String, Sendable, Hashable, Codable {
        case labels
        case authors
        case references
    }

    public let kind: Kind
    public let environmentId: String?
    public let environmentIds: [String]
    public let suggestions: [String]
    public let labelColors: [String: String]

    public init(
        kind: Kind,
        environmentId: String? = nil,
        environmentIds: [String] = [],
        suggestions: [String] = [],
        labelColors: [String: String] = [:]
    ) {
        self.kind = kind
        self.environmentId = environmentId
        self.environmentIds = environmentIds
        self.suggestions = suggestions
        self.labelColors = labelColors
    }
}

/// RN `PullRequestDiscussion` params (`PullRequestDiscussionScreen.tsx:41-43`).
public struct GoatPullRequestDiscussionParams: Sendable, Hashable, Codable {
    public let target: GoatPullRequestTarget
    public let discussionId: String

    public init(target: GoatPullRequestTarget, discussionId: String) {
        self.target = target
        self.discussionId = discussionId
    }
}

/// RN `PullRequestInlineComment` params (`PullRequestInlineCommentScreen.tsx:22-30`).
public struct GoatPullRequestInlineCommentParams: Sendable, Hashable, Codable {
    public let target: GoatPullRequestTarget
    public let draftId: String?
    public let path: String
    public let oldPath: String?
    public let side: String
    public let oldLine: Int?
    public let newLine: Int?
    public let positionKind: String
    public let headSha: String
    public let code: String

    public init(
        target: GoatPullRequestTarget,
        draftId: String? = nil,
        path: String,
        oldPath: String? = nil,
        side: String,
        oldLine: Int? = nil,
        newLine: Int? = nil,
        positionKind: String,
        headSha: String,
        code: String
    ) {
        self.target = target
        self.draftId = draftId
        self.path = path
        self.oldPath = oldPath
        self.side = side
        self.oldLine = oldLine
        self.newLine = newLine
        self.positionKind = positionKind
        self.headSha = headSha
        self.code = code
    }
}

/// RN `PullRequestReview` params (`PullRequestReviewSheet.tsx:66-68`).
public struct GoatPullRequestReviewParams: Sendable, Hashable, Codable {
    public enum Mode: String, Sendable, Hashable, Codable {
        case review
        case comment
    }

    public let target: GoatPullRequestTarget
    public let mode: Mode

    public init(target: GoatPullRequestTarget, mode: Mode) {
        self.target = target
        self.mode = mode
    }
}

/// RN `PullRequestEditParams` (`PullRequestEditScreen.tsx:19-31`).
public struct GoatPullRequestEditParams: Sendable, Hashable, Codable {
    public enum Field: String, Sendable, Hashable, Codable {
        case title
        case body
        case comment
    }

    public let target: GoatPullRequestTarget
    public let field: Field
    public let commentId: String?
    public let commentKind: String?
    public let commentBody: String?
    public let commentAuthor: String?
    public let commentCanEdit: Bool

    public init(
        target: GoatPullRequestTarget,
        field: Field,
        commentId: String? = nil,
        commentKind: String? = nil,
        commentBody: String? = nil,
        commentAuthor: String? = nil,
        commentCanEdit: Bool = true
    ) {
        self.target = target
        self.field = field
        self.commentId = commentId
        self.commentKind = commentKind
        self.commentBody = commentBody
        self.commentAuthor = commentAuthor
        self.commentCanEdit = commentCanEdit
    }
}
