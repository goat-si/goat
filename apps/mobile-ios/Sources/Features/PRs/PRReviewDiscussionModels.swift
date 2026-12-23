import Foundation

// Wave 12E-iOS: PR discussions, diff annotations and the PR review service seam.

// MARK: - PR discussions (PullRequestDiscussionScreen.tsx, pullRequestDiffComments.ts)

public struct ReviewThreadComment: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let authorLogin: String?
    public let body: String
    public let createdAtMs: UInt64

    public init(id: String, authorLogin: String?, body: String, createdAtMs: UInt64) {
        self.id = id
        self.authorLogin = authorLogin
        self.body = body
        self.createdAtMs = createdAtMs
    }
}

/// RN 'PullRequestReviewThread' fields the diff and discussion screens read.
public struct ReviewThread: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let path: String?
    public let line: Int?
    public let side: ReviewDiffSide
    public var isResolved: Bool
    public let isOutdated: Bool
    public var comments: [ReviewThreadComment]
    public let commentCount: Int?

    public init(
        id: String,
        path: String?,
        line: Int?,
        side: ReviewDiffSide = .right,
        isResolved: Bool = false,
        isOutdated: Bool = false,
        comments: [ReviewThreadComment],
        commentCount: Int? = nil
    ) {
        self.id = id
        self.path = path
        self.line = line
        self.side = side
        self.isResolved = isResolved
        self.isOutdated = isOutdated
        self.comments = comments
        self.commentCount = commentCount
    }

    /// Comments in time order (PullRequestDiscussionScreen.tsx:158-162).
    public var orderedComments: [ReviewThreadComment] {
        comments.sorted { $0.createdAtMs == $1.createdAtMs ? $0.id < $1.id : $0.createdAtMs < $1.createdAtMs }
    }
}

public enum ReviewDiscussionRules {
    /// RN 'discussionCommentCountLabel' (pullRequestDiffComments.ts:21-23).
    public static func commentCountLabel(_ count: Int) -> String {
        ForgeText.commentCount(count)
    }

    /// RN discussion annotation text (pullRequestDiffComments.ts:76-83).
    public static func annotationText(_ thread: ReviewThread) -> String {
        let first = thread.comments.first
        let author = first?.authorLogin ?? ForgeText.discussion.string()
        let resolved = thread.isResolved ? " · \(ForgeText.resolvedState.string())" : ""
        let count = commentCountLabel(thread.commentCount ?? thread.comments.count)
        return "\(author)\(resolved)\n\(first?.body ?? "")\n\(count) · \(ForgeText.tapToOpen.string())"
    }

    public static func annotationLabel(_ thread: ReviewThread) -> String {
        thread.line.map(String.init) ?? ForgeText.discussionFile.string()
    }

    /// RN draft annotation text (pullRequestDiffComments.ts:96-101).
    public static func draftAnnotationText(_ draft: PendingReviewComment) -> String {
        "\(ForgeText.pendingReviewTap.string())\n\(draft.body)"
    }

    /// RN toolbar label (PullRequestDiscussionScreen.tsx:171).
    public static func resolveLabel(isResolved: Bool) -> String { (isResolved ? ForgeText.unresolveDiscussion : .resolveDiscussion).string() }

    /// RN status line (PullRequestDiscussionScreen.tsx:239-242).
    public static func statusLabel(_ thread: ReviewThread) -> String {
        (thread.isResolved ? ForgeText.resolvedState : .unresolvedState).string() + (thread.isOutdated ? " · \(ForgeText.outdated.string())" : "")
    }

    /// RN location line (PullRequestDiscussionScreen.tsx:232-237).
    public static func locationLabel(_ thread: ReviewThread) -> String? {
        guard let path = thread.path else { return nil }
        return path + (thread.line.map { ":\($0)" } ?? "")
    }

    public static func replyTitle(isBusy: Bool) -> String { (isBusy ? ForgeText.posting : .reply).string() }
    public static var title: String { ForgeText.discussion.string() }
    public static var replyPlaceholder: String { ForgeText.replyPlaceholder.string() }
    public static var replyPosted: String { ForgeText.replyPosted.string() }
    public static var unavailable: String { ForgeText.discussionGone.string() }
    public static var unknownAuthor: String { ForgeText.unknownAuthor.string() }
    public static var actionFailureFallback: String { ForgeText.failedAction.string() }
}

/// One inline row the PR diff adds after an anchor line (RN 'annotatePullRequestDiff').
public enum ReviewInlineAnnotation: Sendable, Equatable, Identifiable {
    case discussion(ReviewThread)
    case draft(PendingReviewComment)

    public var id: String {
        switch self {
        case .discussion(let thread): return "discussion:\(thread.id)"
        case .draft(let draft): return "draft:\(draft.id)"
        }
    }
}

public enum ReviewAnnotationLayout {
    /// RN 'annotatePullRequestDiff' (pullRequestDiffComments.ts:34-105) for one file. Returns the annotations shown
    /// at the top of the file (threads without a line) and those after each line index. Outdated threads and drafts
    /// written against another head are not shown; a later line row with the same side and number wins the anchor.
    public static func annotations(
        path: String,
        lines: [DiffLineItem],
        threads: [ReviewThread],
        drafts: [PendingReviewComment],
        headSHA: String?
    ) -> (fileLevel: [ReviewInlineAnnotation], byLineIndex: [Int: [ReviewInlineAnnotation]]) {
        var anchors: [String: Int] = [:]
        for (index, line) in lines.enumerated() where line.kind != .noNewline {
            if let old = line.oldLine { anchors["left:\(old)"] = index }
            if let new = line.newLine { anchors["right:\(new)"] = index }
        }
        var fileLevel: [ReviewInlineAnnotation] = []
        var byLine: [Int: [ReviewInlineAnnotation]] = [:]
        for thread in threads where !thread.isOutdated && thread.path == path {
            if let line = thread.line {
                if let index = anchors["\(thread.side.rawValue):\(line)"] {
                    byLine[index, default: []].append(.discussion(thread))
                }
            } else {
                fileLevel.append(.discussion(thread))
            }
        }
        for draft in drafts where draft.headSHA == headSHA && draft.path == path {
            if let index = anchors["\(draft.position.side.rawValue):\(draft.position.line)"] {
                byLine[index, default: []].append(.draft(draft))
            }
        }
        return (fileLevel, byLine)
    }
}

// MARK: - PR review service seam

public struct PRInlineReviewContext: Sendable, Equatable {
    public let prID: String
    public let number: Int
    public let repository: String
    public let title: String
    public let headSHA: String
    public let files: [DiffFileDetail]
    public var threads: [ReviewThread]
    public let permissions: PRReviewPermissions

    public init(
        prID: String,
        number: Int,
        repository: String,
        title: String,
        headSHA: String,
        files: [DiffFileDetail],
        threads: [ReviewThread],
        permissions: PRReviewPermissions
    ) {
        self.prID = prID
        self.number = number
        self.repository = repository
        self.title = title
        self.headSHA = headSHA
        self.files = files
        self.threads = threads
        self.permissions = permissions
    }
}

/// RN 'PullRequestReviewCommentDraft' as sent (PullRequestReviewSheet.tsx:126-133 drops id, headSha and code).
public struct PRReviewSubmissionComment: Sendable, Equatable, Hashable {
    public let path: String
    public let oldPath: String?
    public let position: ReviewPosition
    /// The start of a range on hosts that support range comments (pullRequest.ts:904-905). The mobile PR diff
    /// comments on one line, so it is nil from this screen.
    public let startPosition: ReviewPosition?
    public let body: String

    public init(path: String, oldPath: String?, position: ReviewPosition, startPosition: ReviewPosition? = nil, body: String) {
        self.path = path
        self.oldPath = oldPath
        self.position = position
        self.startPosition = startPosition
        self.body = body
    }
}

public struct PRReviewSubmission: Sendable, Equatable {
    public let verdict: ReviewVerdict
    public let body: String
    public let comments: [PRReviewSubmissionComment]
    public let expectedHeadSHA: String

    public init(verdict: ReviewVerdict, body: String, comments: [PRReviewSubmissionComment], expectedHeadSHA: String) {
        self.verdict = verdict
        self.body = body
        self.comments = comments
        self.expectedHeadSHA = expectedHeadSHA
    }
}

public protocol PRInlineReviewService: Sendable {
    func loadReviewContext(prID: String) async throws -> PRInlineReviewContext
    func submitReview(prID: String, submission: PRReviewSubmission) async throws
    func replyToThread(prID: String, threadID: String, body: String) async throws -> ReviewThreadComment
    func setThreadResolved(prID: String, threadID: String, resolved: Bool) async throws -> ReviewThread
}
