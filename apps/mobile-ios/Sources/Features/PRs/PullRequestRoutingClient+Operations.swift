import Foundation

extension PullRequestRoutingClient {
    // MARK: - Unrouted Operations (always stay on origin)

    public func loadPullRequestList(request: PullRequestListRequest) async throws -> PullRequestListPage {
        try await underlying.loadPullRequestList(request: request)
    }

    public func loadPullRequestListStats(environmentID: String, refs: [PullRequestReference]) async throws -> [String: PullRequestDiffCounts] {
        try await underlying.loadPullRequestListStats(environmentID: environmentID, refs: refs)
    }

    public func searchPullRequestFilterOptions(request: PullRequestFilterOptionsRequest) async throws -> PullRequestFilterOptionsResult {
        try await underlying.searchPullRequestFilterOptions(request: request)
    }

    public func loadPullRequestLinkedThreads(target: GoatPullRequestTarget) async throws -> [PullRequestLinkedThread] {
        try await underlying.loadPullRequestLinkedThreads(target: target)
    }

    /// Review guides are never routed: each environment keeps its own guide runs (`pullRequestRouting.ts:46-47`).
    public func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        try await underlying.loadPullRequestReviewGuide(target: target)
    }

    public func generatePullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        try await underlying.generatePullRequestReviewGuide(target: target)
    }

    public func loadThreadLinkedPullRequests(thread: GoatThreadRef) async throws -> [ThreadLinkedPullRequestRecord] {
        try await underlying.loadThreadLinkedPullRequests(thread: thread)
    }

    public func linkThreadPullRequest(thread: GoatThreadRef, input: String) async throws -> [ThreadLinkedPullRequestRecord] {
        try await underlying.linkThreadPullRequest(thread: thread, input: input)
    }

    public func unlinkThreadPullRequest(thread: GoatThreadRef, pullRequestURL: String) async throws -> [ThreadLinkedPullRequestRecord] {
        try await underlying.unlinkThreadPullRequest(thread: thread, pullRequestURL: pullRequestURL)
    }

    public func setThreadPullRequestWatch(thread: GoatThreadRef, pullRequestURL: String, watching: Bool) async throws -> [ThreadLinkedPullRequestRecord] {
        try await underlying.setThreadPullRequestWatch(thread: thread, pullRequestURL: pullRequestURL, watching: watching)
    }

    // MARK: - Invalidation (`pullRequestRouting.ts:212-235`)

    public func invalidatePullRequests(environmentID: String, reference: PullRequestReference?) async throws {
        try await underlying.invalidatePullRequests(environmentID: environmentID, reference: reference)
        for (targetID, ref) in matchingRecordedReaders(origin: environmentID, filter: reference) {
            if targetID != environmentID, !(await isRoutingAllowed(originID: environmentID, destinationID: targetID, isWrite: false)) {
                continue
            }
            try? await underlying.invalidatePullRequests(environmentID: targetID, reference: reference == nil ? nil : ref)
        }
    }

    // MARK: - Routed Reads (`pullRequestRouting.ts:32-45`)

    public func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
        let (detail, routedFrom) = try await executeRoutedRead(target: target) { try await self.underlying.loadPullRequestDetailV2(target: $0) }
        guard let (destID, identity) = routedFrom else { return detail }
        let normalized = Self.normalizeDetail(detail, for: target, identity: identity)
        if let verifier = underlying as? any PullRequestRoutingVerifying, destID != target.environmentId {
            try await reportRoutedStateBounded(verifier: verifier, target: target, state: normalized.entry.state, isDraft: normalized.entry.isDraft)
        }
        return normalized
    }

    public func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] {
        try await executeRoutedRead(target: target) { try await self.underlying.loadPullRequestChecks(target: $0) }.result
    }

    public func loadPullRequestActivity(target: GoatPullRequestTarget) async throws -> PullRequestActivityRecord {
        try await executeRoutedRead(target: target) { try await self.underlying.loadPullRequestActivity(target: $0) }.result
    }

    public func loadPullRequestDiff(target: GoatPullRequestTarget, commit: String?, cursor: String?) async throws -> PullRequestDiffPage {
        try await executeRoutedRead(target: target) { try await self.underlying.loadPullRequestDiff(target: $0, commit: commit, cursor: cursor) }.result
    }

    public func loadPullRequestWithheldDiff(target: GoatPullRequestTarget, path: String, revision: String?) async throws -> DiffFileDetail {
        try await executeRoutedRead(target: target) { try await self.underlying.loadPullRequestWithheldDiff(target: $0, path: path, revision: revision) }.result
    }

    public func loadPullRequestChangeBreakdown(target: GoatPullRequestTarget) async throws -> [PullRequestChangeBreakdownItem] {
        try await executeRoutedRead(target: target) { try await self.underlying.loadPullRequestChangeBreakdown(target: $0) }.result
    }

    public func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> {
        try await executeRoutedRead(target: target) { try await self.underlying.loadPullRequestFilesViewed(target: $0) }.result
    }

    public func loadPullRequestStack(target: GoatPullRequestTarget) async throws -> PullRequestStackRecord? {
        try await executeRoutedRead(target: target) { try await self.underlying.loadPullRequestStack(target: $0) }.result
    }

    public func loadPullRequestThreadComments(target: GoatPullRequestTarget, threadID: String, cursor: String) async throws -> PullRequestThreadCommentsPage {
        try await executeRoutedRead(target: target) { try await self.underlying.loadPullRequestThreadComments(target: $0, threadID: threadID, cursor: cursor) }.result
    }

    public func loadPullRequestLabelCandidates(target: GoatPullRequestTarget) async throws -> PullRequestLabelCandidatesResult {
        try await executeRoutedRead(target: target) { try await self.underlying.loadPullRequestLabelCandidates(target: $0) }.result
    }

    public func loadPullRequestReviewerCandidates(target: GoatPullRequestTarget, query: String?) async throws -> PullRequestReviewerCandidatesResult {
        try await executeRoutedRead(target: target) { try await self.underlying.loadPullRequestReviewerCandidates(target: $0, query: query) }.result
    }

    // MARK: - Routed Writes (`pullRequestRouting.ts:48-60`)

    public func setPullRequestFilesViewed(target: GoatPullRequestTarget, updates: [String: Bool]) async throws -> Set<String> {
        try await executeRoutedWrite(target: target, invalidateOnFailure: true) { try await self.underlying.setPullRequestFilesViewed(target: $0, updates: updates) }.result
    }

    public func runPullRequestAction(target: GoatPullRequestTarget, action: PullRequestMutationAction) async throws -> PullRequestDetailRecord {
        let (detail, routedFrom) = try await executeRoutedWrite(target: target) { try await self.underlying.runPullRequestAction(target: $0, action: action) }
        return routedFrom.map { Self.normalizeDetail(detail, for: target, identity: $0.1) } ?? detail
    }

    public func updatePullRequest(target: GoatPullRequestTarget, update: PullRequestFieldUpdate) async throws -> PullRequestDetailRecord {
        let (detail, routedFrom) = try await executeRoutedWrite(target: target) { try await self.underlying.updatePullRequest(target: $0, update: update) }
        return routedFrom.map { Self.normalizeDetail(detail, for: target, identity: $0.1) } ?? detail
    }

    public func submitPullRequestReview(target: GoatPullRequestTarget, submission: PRReviewSubmission) async throws {
        _ = try await executeRoutedWrite(target: target) { try await self.underlying.submitPullRequestReview(target: $0, submission: submission) }
    }

    public func postPullRequestComment(target: GoatPullRequestTarget, body: String) async throws {
        _ = try await executeRoutedWrite(target: target) { try await self.underlying.postPullRequestComment(target: $0, body: body) }
    }

    public func updatePullRequestComment(target: GoatPullRequestTarget, commentID: String, kind: PullRequestCommentKind, body: String) async throws {
        _ = try await executeRoutedWrite(target: target) { try await self.underlying.updatePullRequestComment(target: $0, commentID: commentID, kind: kind, body: body) }
    }

    public func replyToPullRequestThread(target: GoatPullRequestTarget, threadID: String, body: String) async throws -> ReviewThreadComment {
        try await executeRoutedWrite(target: target) { try await self.underlying.replyToPullRequestThread(target: $0, threadID: threadID, body: body) }.result
    }

    public func setPullRequestThreadResolution(target: GoatPullRequestTarget, threadID: String, resolved: Bool) async throws -> ReviewThread {
        try await executeRoutedWrite(target: target) { try await self.underlying.setPullRequestThreadResolution(target: $0, threadID: threadID, resolved: resolved) }.result
    }

    public func setPullRequestReaction(target: GoatPullRequestTarget, subjectID: String?, content: PullRequestReactionKind, reacted: Bool) async throws {
        _ = try await executeRoutedWrite(target: target) { try await self.underlying.setPullRequestReaction(target: $0, subjectID: subjectID, content: content, reacted: reacted) }
    }

    public func setPullRequestLabels(target: GoatPullRequestTarget, labels: [String], applied: Bool) async throws -> [PullRequestLabelItem] {
        try await executeRoutedWrite(target: target) { try await self.underlying.setPullRequestLabels(target: $0, labels: labels, applied: applied) }.result
    }

    public func requestPullRequestReviewers(target: GoatPullRequestTarget, reviewers: [PullRequestReviewerInput], requested: Bool) async throws {
        _ = try await executeRoutedWrite(target: target) { try await self.underlying.requestPullRequestReviewers(target: $0, reviewers: reviewers, requested: requested) }
    }

    /// Preserves the origin environment/project identity on routed PR detail answers (`pullRequestRouting.ts:375-384`).
    static func normalizeDetail(
        _ detail: PullRequestDetailRecord,
        for originTarget: GoatPullRequestTarget,
        identity: PullRequestRoutingOriginIdentity
    ) -> PullRequestDetailRecord {
        let entry = detail.entry.updating(
            environmentId: originTarget.environmentId,
            projectId: originTarget.projectId,
            projectName: identity.projectTitle ?? detail.entry.projectName,
            host: detail.entry.host ?? identity.host
        )
        return PullRequestDetailRecord(
            entry: entry, body: detail.body, checks: detail.checks, checksUrl: detail.checksUrl,
            reviewers: detail.reviewers, maintainerCanModify: detail.maintainerCanModify,
            autoMergeMethod: detail.autoMergeMethod, mergeBlockedReason: detail.mergeBlockedReason,
            behindBy: detail.behindBy, reactions: detail.reactions, capabilities: detail.capabilities,
            isConnected: detail.isConnected, mergeQueue: detail.mergeQueue
        )
    }
}
