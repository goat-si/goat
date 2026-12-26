import Foundation

// Wave 12E-iOS: PR review positions, pending review drafts and submit rules
// (origin/goat2 apps/mobile/src/features/pull-requests).

// MARK: - PR review positions (apps/mobile/src/features/pull-requests/pullRequestDiffComments.ts)

public enum ReviewDiffSide: String, Sendable, Equatable, Hashable, Codable {
    case left
    case right
}

/// RN 'PullRequestReviewPosition' (packages/contracts/src/pullRequest.ts:881-896).
public enum ReviewPosition: Sendable, Equatable, Hashable, Codable {
    case added(newLine: Int)
    case deleted(oldLine: Int)
    case context(oldLine: Int, newLine: Int, side: ReviewDiffSide)

    /// RN 'reviewPosition' (pullRequestDiffComments.ts:6-19). A '\ No newline' row is not a line row and never anchors.
    public static func from(line: DiffLineItem) -> ReviewPosition? {
        if line.kind == .noNewline { return nil }
        if line.kind == .addition, let newLine = line.newLine, newLine > 0 { return .added(newLine: newLine) }
        if line.kind == .deletion, let oldLine = line.oldLine, oldLine > 0 { return .deleted(oldLine: oldLine) }
        if let oldLine = line.oldLine, let newLine = line.newLine, oldLine > 0, newLine > 0 {
            return .context(oldLine: oldLine, newLine: newLine, side: .right)
        }
        return nil
    }

    public var side: ReviewDiffSide {
        switch self {
        case .added: return .right
        case .deleted: return .left
        case .context(_, _, let side): return side
        }
    }

    /// RN 'reviewLine' (pullRequestDiffComments.ts:29-33).
    public var line: Int {
        switch self {
        case .added(let newLine): return newLine
        case .deleted(let oldLine): return oldLine
        case .context(let oldLine, let newLine, let side): return side == .left ? oldLine : newLine
        }
    }

    /// RN 'reviewPositionLabel' (pullRequestDiffComments.ts:24-28): 'Old line N' on the old side, else 'Line N'.
    public var label: String {
        side == .left ? GoatL10n.sourceText("Old line \(line)") : GoatL10n.sourceText("Line \(line)")
    }
}

// MARK: - PR pending review (pullRequestReviewDrafts.ts, PullRequestReviewSheet.tsx, PullRequestInlineCommentScreen.tsx)

/// RN 'PendingReviewComment' (pullRequestReviewDrafts.ts:6-10).
/// Decodes both the current `position` object format and legacy flat fields
/// (`positionKind`, `oldLine`, `newLine`, `side`) saved under `goat.pr.reviewDrafts`.
public struct PendingReviewComment: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: String
    public var path: String
    public var oldPath: String?
    public var position: ReviewPosition
    public var headSHA: String
    public var code: String
    public var body: String

    public init(id: String, path: String, oldPath: String? = nil, position: ReviewPosition, headSHA: String, code: String, body: String) {
        self.id = id
        self.path = path
        self.oldPath = oldPath
        self.position = position
        self.headSHA = headSHA
        self.code = code
        self.body = body
    }

    private enum CodingKeys: String, CodingKey {
        case id, path, oldPath, position, headSHA, code, body
        case positionKind, oldLine, newLine, side
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        path = try c.decode(String.self, forKey: .path)
        oldPath = try c.decodeIfPresent(String.self, forKey: .oldPath)
        headSHA = try c.decode(String.self, forKey: .headSHA)
        code = try c.decode(String.self, forKey: .code)
        body = try c.decode(String.self, forKey: .body)
        if let decoded = try c.decodeIfPresent(ReviewPosition.self, forKey: .position) {
            position = decoded
        } else {
            let kind = try c.decode(String.self, forKey: .positionKind)
            let oldLine = try c.decodeIfPresent(Int.self, forKey: .oldLine)
            let newLine = try c.decodeIfPresent(Int.self, forKey: .newLine)
            let sideRaw = try c.decodeIfPresent(String.self, forKey: .side) ?? "right"
            switch kind {
            case "added":
                guard let newLine else { throw DecodingError.dataCorruptedError(forKey: .newLine, in: c, debugDescription: "Missing newLine") }
                position = .added(newLine: newLine)
            case "deleted":
                guard let oldLine else { throw DecodingError.dataCorruptedError(forKey: .oldLine, in: c, debugDescription: "Missing oldLine") }
                position = .deleted(oldLine: oldLine)
            default:
                guard let oldLine, let newLine else { throw DecodingError.dataCorruptedError(forKey: .oldLine, in: c, debugDescription: "Missing context lines") }
                position = .context(oldLine: oldLine, newLine: newLine, side: ReviewDiffSide(rawValue: sideRaw) ?? .right)
            }
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(path, forKey: .path)
        try c.encodeIfPresent(oldPath, forKey: .oldPath)
        try c.encode(position, forKey: .position)
        try c.encode(headSHA, forKey: .headSHA)
        try c.encode(code, forKey: .code)
        try c.encode(body, forKey: .body)
    }
}

/// RN 'ReviewDraft' (pullRequestReviewDrafts.ts:11-16), review summary plus pending line comments.
public struct PendingReviewDraft: Sendable, Equatable {
    public var summary: String
    public var comments: [PendingReviewComment]

    public init(summary: String = "", comments: [PendingReviewComment] = []) {
        self.summary = summary
        self.comments = comments
    }

    /// RN 'clearSubmittedReview' (pullRequestReviewDrafts.ts:58-76): drops only comments that did not change while
    /// the review was sending, and the summary only when it is still the submitted text.
    public static func clearSubmitted(current: PendingReviewDraft, submitted: PendingReviewDraft) -> PendingReviewDraft {
        PendingReviewDraft(
            summary: current.summary == submitted.summary ? "" : current.summary,
            comments: current.comments.filter { comment in !submitted.comments.contains(comment) }
        )
    }
}

/// RN 'VERDICTS' (PullRequestReviewSheet.tsx:57-64).
public enum ReviewVerdict: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable {
    case comment
    case approve
    case requestChanges = "request-changes"

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .comment: return GoatL10n.sourceTextInContext("review verdict", "Comment")
        case .approve: return GoatL10n.sourceText("Approve")
        case .requestChanges: return GoatL10n.sourceText("Request changes")
        }
    }

    public var prEvent: PrReviewEvent {
        switch self {
        case .comment: return .comment
        case .approve: return .approve
        case .requestChanges: return .requestChanges
        }
    }
}

/// RN 'usePullRequestPermissions' fields the review screens read, plus the provider's
/// 'reviewSummaryRequired' answer (Forgejo needs a summary to request changes).
public struct PRReviewPermissions: Sendable, Equatable {
    public let verdicts: [ReviewVerdict]
    public let canInlineComment: Bool
    public let canReply: Bool
    public let canResolve: Bool
    public let summaryRequiredVerdicts: Set<ReviewVerdict>
    /// The forge's word for a change request ('pull request', GitLab 'merge request').
    public let changeRequestSingular: String

    public init(
        verdicts: [ReviewVerdict] = ReviewVerdict.allCases,
        canInlineComment: Bool = true,
        canReply: Bool = true,
        canResolve: Bool = true,
        summaryRequiredVerdicts: Set<ReviewVerdict> = [],
        changeRequestSingular: String = "pull request"
    ) {
        self.verdicts = verdicts
        self.canInlineComment = canInlineComment
        self.canReply = canReply
        self.canResolve = canResolve
        self.summaryRequiredVerdicts = summaryRequiredVerdicts
        self.changeRequestSingular = changeRequestSingular
    }
}

public enum PRReviewRules {
    /// RN offered verdicts and fallback (PullRequestReviewSheet.tsx:101-103): VERDICTS order filtered by permission,
    /// the requested one when offered, else the first offered.
    public static func offeredVerdicts(_ permissions: PRReviewPermissions) -> [ReviewVerdict] {
        ReviewVerdict.allCases.filter { permissions.verdicts.contains($0) }
    }

    public static func effectiveVerdict(requested: ReviewVerdict, permissions: PRReviewPermissions) -> ReviewVerdict? {
        let offered = offeredVerdicts(permissions)
        return offered.contains(requested) ? requested : offered.first
    }

    public static func isStale(_ draft: PendingReviewDraft, headSHA: String?) -> Bool {
        draft.comments.contains { $0.headSHA != headSHA }
    }

    public static func summaryRequired(_ verdict: ReviewVerdict?, permissions: PRReviewPermissions) -> Bool {
        guard let verdict else { return false }
        return permissions.summaryRequiredVerdicts.contains(verdict)
    }

    /// RN 'canSubmit' for review mode (PullRequestReviewSheet.tsx:104-117).
    public static func canSubmit(draft: PendingReviewDraft, verdict: ReviewVerdict?, headSHA: String?, permissions: PRReviewPermissions) -> Bool {
        let canSubmitComments = draft.comments.isEmpty || permissions.canInlineComment
        guard !isStale(draft, headSHA: headSHA), canSubmitComments, let verdict else { return false }
        let hasSummary = !draft.summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        if summaryRequired(verdict, permissions: permissions) { return hasSummary }
        return verdict == .approve || hasSummary || !draft.comments.isEmpty
    }

    /// RN submit button label (PullRequestReviewSheet.tsx:151-163).
    public static func submitTitle(verdict: ReviewVerdict?, isBusy: Bool) -> String {
        if isBusy { return GoatL10n.sourceText("Submitting…") }
        switch verdict {
        case .approve: return GoatL10n.sourceText("Approve")
        case .requestChanges: return GoatL10n.sourceText("Request changes")
        case .comment, .none: return GoatL10n.sourceText("Submit review")
        }
    }

    /// RN summary placeholder (PullRequestReviewSheet.tsx:191-197).
    public static func summaryPlaceholder(summaryRequired: Bool) -> String {
        summaryRequired ? GoatL10n.sourceText("Summary required to request changes…") : GoatL10n.sourceText("Summarize your review…")
    }

    /// RN pending count (PullRequestReviewSheet.tsx:208-211).
    public static func pendingCountLabel(_ count: Int) -> String {
        count == 1 ? GoatL10n.sourceText("1 pending line comment") : GoatL10n.sourceText("\(count) pending line comments")
    }

    /// RN sheet subtitle (PullRequestReviewSheet.tsx:148).
    public static func reviewSubtitle(number: Int, headSHA: String?, repository: String? = nil) -> String {
        if let headSHA, !headSHA.isEmpty { return GoatL10n.sourceText("#\(number) · reviewing \(headSHA.prefix(7))") }
        if let repository, !repository.isEmpty { return "#\(number) \u{00B7} \(repository)" }
        return "#\(number)"
    }

    /// The entry that opens the submit sheet. RN shows 'Submit review · N' as the primary control while line
    /// comments are pending and a verdict is offered (PullRequestControls.tsx:127-132), and a 'Submit review' menu
    /// action whenever a verdict is offered (PullRequestRouteScreen.tsx:1069-1071). No verdict, no entry.
    public static func submitEntryTitle(pendingCount: Int, permissions: PRReviewPermissions) -> String? {
        guard !offeredVerdicts(permissions).isEmpty else { return nil }
        return pendingCount > 0 ? GoatL10n.sourceText("Submit review · \(pendingCount)") : GoatL10n.sourceText("Submit review")
    }

    /// RN 'lineCommentLabel' (PullRequestRouteScreen.tsx:1018-1020).
    public static func lineCommentLabel(isReplacingDraft: Bool) -> String {
        isReplacingDraft ? GoatL10n.sourceText("Move draft to this line") : GoatL10n.sourceText("Add review comment")
    }

    public static var submitSheetTitle: String { GoatL10n.sourceText("Submit review") }
    public static var summaryHeading: String { GoatL10n.sourceText("Summary") }
    public static var staleMessage: String { GoatL10n.sourceText("The branch changed since you wrote a comment. Choose its current line before submitting.") }
    public static var notSubmittableMessage: String { GoatL10n.sourceText("Add your feedback and check your permissions before submitting.") }
    public static var submitFailureFallback: String { GoatL10n.sourceText("The provider could not complete this action. Try again.") }
    public static var draftRowCurrentFooter: String { GoatL10n.sourceText("Tap to edit") }
    public static var draftRowStaleFooter: String { GoatL10n.sourceText("Branch changed · Tap to choose a new line") }
    /// RN blocked-line-comments sentence with the forge's change request noun (PullRequestReviewSheet.tsx:258-264).
    public static func lineCommentsBlockedMessage(changeRequestSingular: String) -> String {
        switch changeRequestSingular {
        case "pull request": GoatL10n.sourceText("You can no longer submit line comments on this pull request. Your drafts are kept here.")
        case "merge request": GoatL10n.sourceText("You can no longer submit line comments on this merge request. Your drafts are kept here.")
        default: "You can no longer submit line comments on this \(changeRequestSingular). Your drafts are kept here."
        }
    }

    // PullRequestInlineCommentScreen.tsx copy.
    public static func inlineCommentTitle(isEditing: Bool) -> String {
        isEditing ? GoatL10n.sourceText("Edit review comment") : GoatL10n.sourceText("Review comment")
    }
    public static func inlineCommentSubtitle(number: Int, position: ReviewPosition) -> String {
        "#\(number) · \(position.label)"
    }
    public static func saveTitle(isBusy: Bool) -> String { isBusy ? GoatL10n.sourceText("Saving…") : GoatL10n.sourceText("Save draft") }
    public static var inlineCommentPlaceholder: String { GoatL10n.sourceText("Write feedback on this line…") }
    public static var inlineCommentPrivacyNote: String { GoatL10n.sourceText("Saved comments are private until you submit your review.") }
    public static var inlineCommentStaleMessage: String { GoatL10n.sourceText("The branch changed. Return to the current diff and select the line again.") }
    public static var deleteDraftTitle: String { GoatL10n.sourceText("Delete draft") }
    public static var deleteDraftConfirmTitle: String { GoatL10n.sourceText("Delete this draft?") }
    public static var deleteDraftConfirmMessage: String { GoatL10n.sourceText("Your other review comments will be kept.") }
    public static var copyLineTitle: String { GoatL10n.sourceText("Copy line") }
    public static var deleteDraftConfirmAction: String { GoatL10n.sourceText("Delete") }
    public static var cancelTitle: String { GoatL10n.sourceText("Cancel") }
    /// RN banner while an outdated draft waits for its new line (PullRequestRouteScreen.tsx:1161-1165).
    public static var replacingDraftBanner: String { GoatL10n.sourceText("Select a current line, then choose “Move draft to this line” from its menu.") }

    /// RN 'PullRequestReadStatus' error title (PullRequestPresentation.tsx:26-31); the error is the detail.
    public static func loadErrorTitle(changeRequestSingular: String) -> String {
        switch changeRequestSingular {
        case "pull request": GoatL10n.sourceText("Couldn't load this pull request")
        case "merge request": GoatL10n.sourceText("Couldn't load this merge request")
        case "change request": GoatL10n.sourceText("Couldn't load this change request")
        default: "Couldn't load this \(changeRequestSingular)"
        }
    }
}
