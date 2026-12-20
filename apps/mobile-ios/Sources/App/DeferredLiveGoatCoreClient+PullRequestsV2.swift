import Foundation

/// Forwards all 33 Pull Requests V2 methods through `DeferredLiveGoatCoreClient` to match
/// `LiveGoatCoreClient` and `CutoverGatedGoatCoreClient`.
extension DeferredLiveGoatCoreClient {
    func loadPullRequestList(request: PullRequestListRequest) async throws -> PullRequestListPage {
        try await resolveForPenPairing().loadPullRequestList(request: request)
    }

    func loadPullRequestListStats(
        environmentID: String,
        refs: [PullRequestReference]
    ) async throws -> [String: PullRequestDiffCounts] {
        try await resolveForPenPairing().loadPullRequestListStats(environmentID: environmentID, refs: refs)
    }

    func invalidatePullRequests(environmentID: String, reference: PullRequestReference?) async throws {
        try await resolveForPenPairing().invalidatePullRequests(environmentID: environmentID, reference: reference)
    }

    func searchPullRequestFilterOptions(
        request: PullRequestFilterOptionsRequest
    ) async throws -> PullRequestFilterOptionsResult {
        try await resolveForPenPairing().searchPullRequestFilterOptions(request: request)
    }

    func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
        try await resolveForPenPairing().loadPullRequestDetailV2(target: target)
    }

    func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] {
        try await resolveForPenPairing().loadPullRequestChecks(target: target)
    }

    func loadPullRequestActivity(target: GoatPullRequestTarget) async throws -> PullRequestActivityRecord {
        try await resolveForPenPairing().loadPullRequestActivity(target: target)
    }

    func loadPullRequestDiff(
        target: GoatPullRequestTarget,
        commit: String?,
        cursor: String?
    ) async throws -> PullRequestDiffPage {
        try await resolveForPenPairing().loadPullRequestDiff(target: target, commit: commit, cursor: cursor)
    }

    func loadPullRequestWithheldDiff(
        target: GoatPullRequestTarget,
        path: String,
        revision: String?
    ) async throws -> DiffFileDetail {
        try await resolveForPenPairing().loadPullRequestWithheldDiff(target: target, path: path, revision: revision)
    }

    func loadPullRequestChangeBreakdown(
        target: GoatPullRequestTarget
    ) async throws -> [PullRequestChangeBreakdownItem] {
        try await resolveForPenPairing().loadPullRequestChangeBreakdown(target: target)
    }

    func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> {
        try await resolveForPenPairing().loadPullRequestFilesViewed(target: target)
    }

    func setPullRequestFilesViewed(
        target: GoatPullRequestTarget,
        updates: [String: Bool]
    ) async throws -> Set<String> {
        try await resolveForPenPairing().setPullRequestFilesViewed(target: target, updates: updates)
    }

    func loadPullRequestStack(target: GoatPullRequestTarget) async throws -> PullRequestStackRecord? {
        try await resolveForPenPairing().loadPullRequestStack(target: target)
    }

    func loadPullRequestLinkedThreads(target: GoatPullRequestTarget) async throws -> [PullRequestLinkedThread] {
        try await resolveForPenPairing().loadPullRequestLinkedThreads(target: target)
    }

    func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        try await resolveForPenPairing().loadPullRequestReviewGuide(target: target)
    }

    func generatePullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        try await resolveForPenPairing().generatePullRequestReviewGuide(target: target)
    }

    func runPullRequestAction(
        target: GoatPullRequestTarget,
        action: PullRequestMutationAction
    ) async throws -> PullRequestDetailRecord {
        try await resolveForPenPairing().runPullRequestAction(target: target, action: action)
    }

    func updatePullRequest(
        target: GoatPullRequestTarget,
        update: PullRequestFieldUpdate
    ) async throws -> PullRequestDetailRecord {
        try await resolveForPenPairing().updatePullRequest(target: target, update: update)
    }

    func submitPullRequestReview(target: GoatPullRequestTarget, submission: PRReviewSubmission) async throws {
        try await resolveForPenPairing().submitPullRequestReview(target: target, submission: submission)
    }

    func postPullRequestComment(target: GoatPullRequestTarget, body: String) async throws {
        try await resolveForPenPairing().postPullRequestComment(target: target, body: body)
    }

    func updatePullRequestComment(
        target: GoatPullRequestTarget,
        commentID: String,
        kind: PullRequestCommentKind,
        body: String
    ) async throws {
        try await resolveForPenPairing().updatePullRequestComment(
            target: target,
            commentID: commentID,
            kind: kind,
            body: body
        )
    }

    func replyToPullRequestThread(
        target: GoatPullRequestTarget,
        threadID: String,
        body: String
    ) async throws -> ReviewThreadComment {
        try await resolveForPenPairing().replyToPullRequestThread(target: target, threadID: threadID, body: body)
    }

    func setPullRequestThreadResolution(
        target: GoatPullRequestTarget,
        threadID: String,
        resolved: Bool
    ) async throws -> ReviewThread {
        try await resolveForPenPairing().setPullRequestThreadResolution(
            target: target,
            threadID: threadID,
            resolved: resolved
        )
    }

    func loadPullRequestThreadComments(
        target: GoatPullRequestTarget,
        threadID: String,
        cursor: String
    ) async throws -> PullRequestThreadCommentsPage {
        try await resolveForPenPairing().loadPullRequestThreadComments(
            target: target,
            threadID: threadID,
            cursor: cursor
        )
    }

    func setPullRequestReaction(
        target: GoatPullRequestTarget,
        subjectID: String?,
        content: PullRequestReactionKind,
        reacted: Bool
    ) async throws {
        try await resolveForPenPairing().setPullRequestReaction(
            target: target,
            subjectID: subjectID,
            content: content,
            reacted: reacted
        )
    }

    func loadPullRequestLabelCandidates(target: GoatPullRequestTarget) async throws -> PullRequestLabelCandidatesResult {
        try await resolveForPenPairing().loadPullRequestLabelCandidates(target: target)
    }

    func setPullRequestLabels(
        target: GoatPullRequestTarget,
        labels: [String],
        applied: Bool
    ) async throws -> [PullRequestLabelItem] {
        try await resolveForPenPairing().setPullRequestLabels(target: target, labels: labels, applied: applied)
    }

    func loadPullRequestReviewerCandidates(
        target: GoatPullRequestTarget,
        query: String?
    ) async throws -> PullRequestReviewerCandidatesResult {
        try await resolveForPenPairing().loadPullRequestReviewerCandidates(target: target, query: query)
    }

    func requestPullRequestReviewers(
        target: GoatPullRequestTarget,
        reviewers: [PullRequestReviewerInput],
        requested: Bool
    ) async throws {
        try await resolveForPenPairing().requestPullRequestReviewers(
            target: target,
            reviewers: reviewers,
            requested: requested
        )
    }

    func loadThreadLinkedPullRequests(thread: GoatThreadRef) async throws -> [ThreadLinkedPullRequestRecord] {
        try await resolveForPenPairing().loadThreadLinkedPullRequests(thread: thread)
    }

    func linkThreadPullRequest(thread: GoatThreadRef, input: String) async throws -> [ThreadLinkedPullRequestRecord] {
        try await resolveForPenPairing().linkThreadPullRequest(thread: thread, input: input)
    }

    func unlinkThreadPullRequest(
        thread: GoatThreadRef,
        pullRequestURL: String
    ) async throws -> [ThreadLinkedPullRequestRecord] {
        try await resolveForPenPairing().unlinkThreadPullRequest(thread: thread, pullRequestURL: pullRequestURL)
    }

    func setThreadPullRequestWatch(
        thread: GoatThreadRef,
        pullRequestURL: String,
        watching: Bool
    ) async throws -> [ThreadLinkedPullRequestRecord] {
        try await resolveForPenPairing().setThreadPullRequestWatch(
            thread: thread,
            pullRequestURL: pullRequestURL,
            watching: watching
        )
    }
}
