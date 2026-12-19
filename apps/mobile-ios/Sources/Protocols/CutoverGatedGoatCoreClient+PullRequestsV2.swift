import Foundation

extension CutoverGatedGoatCoreClient {
    public func loadPullRequestList(request: PullRequestListRequest) async throws -> PullRequestListPage {
        try await ensureCutoverAllowed(operation: "loading pull requests")
        return try await underlying.loadPullRequestList(request: request)
    }

    public func loadPullRequestListStats(environmentID: String, refs: [PullRequestReference]) async throws -> [String: PullRequestDiffCounts] {
        try await ensureCutoverAllowed(operation: "loading pull request stats")
        return try await underlying.loadPullRequestListStats(environmentID: environmentID, refs: refs)
    }

    public func invalidatePullRequests(environmentID: String, reference: PullRequestReference?) async throws {
        try await ensureCutoverAllowed(operation: "refreshing pull requests")
        try await underlying.invalidatePullRequests(environmentID: environmentID, reference: reference)
    }

    public func searchPullRequestFilterOptions(request: PullRequestFilterOptionsRequest) async throws -> PullRequestFilterOptionsResult {
        try await ensureCutoverAllowed(operation: "searching pull request filters")
        return try await underlying.searchPullRequestFilterOptions(request: request)
    }

    public func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
        try await ensureCutoverAllowed(operation: "loading pull request detail")
        return try await underlying.loadPullRequestDetailV2(target: target)
    }

    public func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] {
        try await ensureCutoverAllowed(operation: "loading pull request checks")
        return try await underlying.loadPullRequestChecks(target: target)
    }

    public func loadPullRequestActivity(target: GoatPullRequestTarget) async throws -> PullRequestActivityRecord {
        try await ensureCutoverAllowed(operation: "loading pull request activity")
        return try await underlying.loadPullRequestActivity(target: target)
    }

    public func loadPullRequestDiff(target: GoatPullRequestTarget, commit: String?, cursor: String?) async throws -> PullRequestDiffPage {
        try await ensureCutoverAllowed(operation: "loading pull request diff")
        return try await underlying.loadPullRequestDiff(target: target, commit: commit, cursor: cursor)
    }

    public func loadPullRequestWithheldDiff(target: GoatPullRequestTarget, path: String, revision: String?) async throws -> DiffFileDetail {
        try await ensureCutoverAllowed(operation: "loading withheld file diff")
        return try await underlying.loadPullRequestWithheldDiff(target: target, path: path, revision: revision)
    }

    public func loadPullRequestChangeBreakdown(target: GoatPullRequestTarget) async throws -> [PullRequestChangeBreakdownItem] {
        try await ensureCutoverAllowed(operation: "loading change breakdown")
        return try await underlying.loadPullRequestChangeBreakdown(target: target)
    }

    public func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> {
        try await ensureCutoverAllowed(operation: "loading viewed files")
        return try await underlying.loadPullRequestFilesViewed(target: target)
    }

    public func setPullRequestFilesViewed(target: GoatPullRequestTarget, updates: [String: Bool]) async throws -> Set<String> {
        try await ensureCutoverAllowed(operation: "updating viewed files")
        return try await underlying.setPullRequestFilesViewed(target: target, updates: updates)
    }

    public func loadPullRequestStack(target: GoatPullRequestTarget) async throws -> PullRequestStackRecord? {
        try await ensureCutoverAllowed(operation: "loading pull request stack")
        return try await underlying.loadPullRequestStack(target: target)
    }

    public func loadPullRequestLinkedThreads(target: GoatPullRequestTarget) async throws -> [PullRequestLinkedThread] {
        try await ensureCutoverAllowed(operation: "loading linked threads")
        return try await underlying.loadPullRequestLinkedThreads(target: target)
    }

    public func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        try await ensureCutoverAllowed(operation: "loading review guide")
        return try await underlying.loadPullRequestReviewGuide(target: target)
    }

    public func generatePullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        try await ensureCutoverAllowed(operation: "generating review guide")
        return try await underlying.generatePullRequestReviewGuide(target: target)
    }

    public func runPullRequestAction(target: GoatPullRequestTarget, action: PullRequestMutationAction) async throws -> PullRequestDetailRecord {
        try await ensureCutoverAllowed(operation: "running pull request action")
        return try await underlying.runPullRequestAction(target: target, action: action)
    }

    public func updatePullRequest(target: GoatPullRequestTarget, update: PullRequestFieldUpdate) async throws -> PullRequestDetailRecord {
        try await ensureCutoverAllowed(operation: "updating pull request")
        return try await underlying.updatePullRequest(target: target, update: update)
    }

    public func submitPullRequestReview(target: GoatPullRequestTarget, submission: PRReviewSubmission) async throws {
        try await ensureCutoverAllowed(operation: "submitting pull request review")
        try await underlying.submitPullRequestReview(target: target, submission: submission)
    }

    public func postPullRequestComment(target: GoatPullRequestTarget, body: String) async throws {
        try await ensureCutoverAllowed(operation: "posting pull request comment")
        try await underlying.postPullRequestComment(target: target, body: body)
    }

    public func updatePullRequestComment(target: GoatPullRequestTarget, commentID: String, kind: PullRequestCommentKind, body: String) async throws {
        try await ensureCutoverAllowed(operation: "updating pull request comment")
        try await underlying.updatePullRequestComment(target: target, commentID: commentID, kind: kind, body: body)
    }

    public func replyToPullRequestThread(target: GoatPullRequestTarget, threadID: String, body: String) async throws -> ReviewThreadComment {
        try await ensureCutoverAllowed(operation: "replying to pull request discussion")
        return try await underlying.replyToPullRequestThread(target: target, threadID: threadID, body: body)
    }

    public func setPullRequestThreadResolution(target: GoatPullRequestTarget, threadID: String, resolved: Bool) async throws -> ReviewThread {
        try await ensureCutoverAllowed(operation: "updating pull request discussion resolution")
        return try await underlying.setPullRequestThreadResolution(target: target, threadID: threadID, resolved: resolved)
    }

    public func loadPullRequestThreadComments(target: GoatPullRequestTarget, threadID: String, cursor: String) async throws -> PullRequestThreadCommentsPage {
        try await ensureCutoverAllowed(operation: "loading discussion replies")
        return try await underlying.loadPullRequestThreadComments(target: target, threadID: threadID, cursor: cursor)
    }

    public func setPullRequestReaction(target: GoatPullRequestTarget, subjectID: String?, content: PullRequestReactionKind, reacted: Bool) async throws {
        try await ensureCutoverAllowed(operation: "updating reaction")
        try await underlying.setPullRequestReaction(target: target, subjectID: subjectID, content: content, reacted: reacted)
    }

    public func loadPullRequestLabelCandidates(target: GoatPullRequestTarget) async throws -> PullRequestLabelCandidatesResult {
        try await ensureCutoverAllowed(operation: "loading label candidates")
        return try await underlying.loadPullRequestLabelCandidates(target: target)
    }

    public func setPullRequestLabels(target: GoatPullRequestTarget, labels: [String], applied: Bool) async throws -> [PullRequestLabelItem] {
        try await ensureCutoverAllowed(operation: "updating pull request labels")
        return try await underlying.setPullRequestLabels(target: target, labels: labels, applied: applied)
    }

    public func loadPullRequestReviewerCandidates(target: GoatPullRequestTarget, query: String?) async throws -> PullRequestReviewerCandidatesResult {
        try await ensureCutoverAllowed(operation: "loading reviewer candidates")
        return try await underlying.loadPullRequestReviewerCandidates(target: target, query: query)
    }

    public func requestPullRequestReviewers(target: GoatPullRequestTarget, reviewers: [PullRequestReviewerInput], requested: Bool) async throws {
        try await ensureCutoverAllowed(operation: "requesting reviewers")
        try await underlying.requestPullRequestReviewers(target: target, reviewers: reviewers, requested: requested)
    }

    public func loadThreadLinkedPullRequests(thread: GoatThreadRef) async throws -> [ThreadLinkedPullRequestRecord] {
        try await ensureCutoverAllowed(operation: "loading thread pull requests")
        return try await underlying.loadThreadLinkedPullRequests(thread: thread)
    }

    public func linkThreadPullRequest(thread: GoatThreadRef, input: String) async throws -> [ThreadLinkedPullRequestRecord] {
        try await ensureCutoverAllowed(operation: "linking pull request to thread")
        return try await underlying.linkThreadPullRequest(thread: thread, input: input)
    }

    public func unlinkThreadPullRequest(thread: GoatThreadRef, pullRequestURL: String) async throws -> [ThreadLinkedPullRequestRecord] {
        try await ensureCutoverAllowed(operation: "unlinking pull request from thread")
        return try await underlying.unlinkThreadPullRequest(thread: thread, pullRequestURL: pullRequestURL)
    }

    public func setThreadPullRequestWatch(thread: GoatThreadRef, pullRequestURL: String, watching: Bool) async throws -> [ThreadLinkedPullRequestRecord] {
        try await ensureCutoverAllowed(operation: "updating thread pull request watch")
        return try await underlying.setThreadPullRequestWatch(thread: thread, pullRequestURL: pullRequestURL, watching: watching)
    }
}

extension CutoverGatedGoatCoreClient: PullRequestRoutingVerifying {
    public var supportsPullRequestRoutingVerification: Bool {
        cutoverGate.allowsClientStartupSync
            ? ((underlying as? any PullRequestRoutingVerifying)?.supportsPullRequestRoutingVerification == true)
            : false
    }

    public func loadPullRequestRoutingOrigin(target: GoatPullRequestTarget) async throws -> PullRequestRoutingOriginIdentity? {
        try await ensureCutoverAllowed(operation: "verifying pull request routing origin")
        guard let verifier = underlying as? any PullRequestRoutingVerifying else { return nil }
        return try await verifier.loadPullRequestRoutingOrigin(target: target)
    }

    public func loadPullRequestRoutingIdentity(environmentID: String, host: String) async throws -> PullRequestRoutingAccountIdentity? {
        try await ensureCutoverAllowed(operation: "verifying pull request routing identity")
        guard let verifier = underlying as? any PullRequestRoutingVerifying else { return nil }
        return try await verifier.loadPullRequestRoutingIdentity(environmentID: environmentID, host: host)
    }

    public func reportPullRequestRoutedState(target: GoatPullRequestTarget, state: PrState, isDraft: Bool) async {
        guard (try? await ensureCutoverAllowed(operation: "reporting pull request state")) != nil,
              let verifier = underlying as? any PullRequestRoutingVerifying else { return }
        await verifier.reportPullRequestRoutedState(target: target, state: state, isDraft: isDraft)
    }
}
