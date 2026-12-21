import Foundation

/// Optional capability hook letting a PR client declare whether `.mergeStack` is supported on its transport
/// (`S1-P1-9`: prevents `PullRequestDetailViewModel` from confirming a stack merge that always throws).
public protocol PullRequestStackMergeCapabilityProviding: Sendable {
    var supportsPullRequestStackMerge: Bool { get }
}

/// Throwing default implementations for Pull Requests V2 operations so shipping clients without
/// a live host binding fail closed with `GoatCoreError.coreBindingNotAttached` (`M3-INT` attaches them).
public extension GoatCoreClientProtocol {
    func loadPullRequestList(request: PullRequestListRequest) async throws -> PullRequestListPage {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.list")
    }

    func loadPullRequestListStats(environmentID: String, refs: [PullRequestReference]) async throws -> [String: PullRequestDiffCounts] {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.listStats(\(environmentID))")
    }

    func invalidatePullRequests(environmentID: String, reference: PullRequestReference?) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.invalidate(\(environmentID))")
    }

    func searchPullRequestFilterOptions(request: PullRequestFilterOptionsRequest) async throws -> PullRequestFilterOptionsResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.filterOptions(\(request.kind.rawValue))")
    }

    func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.detail(#\(target.number))")
    }

    func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.checks(#\(target.number))")
    }

    func loadPullRequestActivity(target: GoatPullRequestTarget) async throws -> PullRequestActivityRecord {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.activity(#\(target.number))")
    }

    func loadPullRequestDiff(target: GoatPullRequestTarget, commit: String?, cursor: String?) async throws -> PullRequestDiffPage {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.diff(#\(target.number))")
    }

    func loadPullRequestWithheldDiff(target: GoatPullRequestTarget, path: String, revision: String?) async throws -> DiffFileDetail {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.diff(withheld:\(path))")
    }

    func loadPullRequestChangeBreakdown(target: GoatPullRequestTarget) async throws -> [PullRequestChangeBreakdownItem] {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.changeBreakdown(#\(target.number))")
    }

    func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.filesViewed(#\(target.number))")
    }

    func setPullRequestFilesViewed(target: GoatPullRequestTarget, updates: [String: Bool]) async throws -> Set<String> {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.setFilesViewed(#\(target.number))")
    }

    func loadPullRequestStack(target: GoatPullRequestTarget) async throws -> PullRequestStackRecord? {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.stack(#\(target.number))")
    }

    func loadPullRequestLinkedThreads(target: GoatPullRequestTarget) async throws -> [PullRequestLinkedThread] {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.linkedThreads(#\(target.number))")
    }

    func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.reviewGuide(#\(target.number))")
    }

    func generatePullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.generateReviewGuide(#\(target.number))")
    }

    func runPullRequestAction(target: GoatPullRequestTarget, action: PullRequestMutationAction) async throws -> PullRequestDetailRecord {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.runAction(#\(target.number))")
    }

    func updatePullRequest(target: GoatPullRequestTarget, update: PullRequestFieldUpdate) async throws -> PullRequestDetailRecord {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.update(#\(target.number))")
    }

    func submitPullRequestReview(target: GoatPullRequestTarget, submission: PRReviewSubmission) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.submitReview(#\(target.number))")
    }

    func postPullRequestComment(target: GoatPullRequestTarget, body: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.comment(#\(target.number))")
    }

    func updatePullRequestComment(target: GoatPullRequestTarget, commentID: String, kind: PullRequestCommentKind, body: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.updateComment(\(commentID))")
    }

    func replyToPullRequestThread(target: GoatPullRequestTarget, threadID: String, body: String) async throws -> ReviewThreadComment {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.replyToThread(\(threadID))")
    }

    func setPullRequestThreadResolution(target: GoatPullRequestTarget, threadID: String, resolved: Bool) async throws -> ReviewThread {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.setThreadResolution(\(threadID))")
    }

    func loadPullRequestThreadComments(target: GoatPullRequestTarget, threadID: String, cursor: String) async throws -> PullRequestThreadCommentsPage {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.threadComments(\(threadID))")
    }

    func setPullRequestReaction(target: GoatPullRequestTarget, subjectID: String?, content: PullRequestReactionKind, reacted: Bool) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.setReaction(\(content.rawValue))")
    }

    func loadPullRequestLabelCandidates(target: GoatPullRequestTarget) async throws -> PullRequestLabelCandidatesResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.labelCandidates(#\(target.number))")
    }

    func setPullRequestLabels(target: GoatPullRequestTarget, labels: [String], applied: Bool) async throws -> [PullRequestLabelItem] {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.setLabels(#\(target.number))")
    }

    func loadPullRequestReviewerCandidates(target: GoatPullRequestTarget, query: String?) async throws -> PullRequestReviewerCandidatesResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.reviewerCandidates(#\(target.number))")
    }

    func requestPullRequestReviewers(target: GoatPullRequestTarget, reviewers: [PullRequestReviewerInput], requested: Bool) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.requestReviewers(#\(target.number))")
    }

    func loadThreadLinkedPullRequests(thread: GoatThreadRef) async throws -> [ThreadLinkedPullRequestRecord] {
        throw GoatCoreError.coreBindingNotAttached(operation: "thread.pullRequests(\(thread.threadId))")
    }

    func linkThreadPullRequest(thread: GoatThreadRef, input: String) async throws -> [ThreadLinkedPullRequestRecord] {
        throw GoatCoreError.coreBindingNotAttached(operation: "thread.pull-request.link(\(thread.threadId))")
    }

    func unlinkThreadPullRequest(thread: GoatThreadRef, pullRequestURL: String) async throws -> [ThreadLinkedPullRequestRecord] {
        throw GoatCoreError.coreBindingNotAttached(operation: "thread.pull-request.unlink(\(thread.threadId))")
    }

    func setThreadPullRequestWatch(thread: GoatThreadRef, pullRequestURL: String, watching: Bool) async throws -> [ThreadLinkedPullRequestRecord] {
        throw GoatCoreError.coreBindingNotAttached(operation: "thread.pull-request.watch(\(thread.threadId))")
    }
}
