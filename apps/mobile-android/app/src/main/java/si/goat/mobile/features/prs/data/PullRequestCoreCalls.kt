package si.goat.mobile.features.prs.data

import si.goat.mobile.features.devtools.CoreValueResult

/**
 * A paired environment as the pull request screens see it. [canWriteSourceControl] is AuthSourceControlWriteScope
 * and [canOperate] is AuthOrchestrationOperateScope (packages/contracts/src/clientRpcPermissions.ts:138-150).
 * [canWatch] is the environment capability threadPullRequestWatch (usePullRequestThreads.ts), [linksThreads] is
 * threadPullRequestLinkMode "multiple", and [reviewGuidesEnabled] is the server setting reviewGuidesEnabled
 * (guide/useReviewGuide.ts:14-19).
 */
data class PullRequestEnvironment(
    val id: String,
    val name: String,
    val connected: Boolean,
    val canWriteSourceControl: Boolean,
    val canOperate: Boolean,
    val canWatch: Boolean,
    val linksThreads: Boolean,
    val reviewGuidesEnabled: Boolean,
    val canManageThreadLinks: Boolean = true,
)

/** A pull request snapshot a thread link carries (thread link snapshot read by LinkedPullRequestList.tsx:64-80). */
data class ThreadPullRequestSnapshot(
    val title: String,
    val state: PullRequestState,
    val isDraft: Boolean,
    val author: PullRequestActor? = null,
    val additions: Int = 0,
    val deletions: Int = 0,
    val updatedAt: String? = null,
    val checksState: PullRequestChecksState? = null,
    val reviewDecision: PullRequestReviewDecision? = null,
    val mergeability: PullRequestMergeability = PullRequestMergeability.UNKNOWN,
    val stack: PullRequestStackMembership? = null,
)

enum class ThreadPullRequestLinkSource { MANUAL, STACK, DETECTED }

/** One pull request linked to a thread. A null [snapshot] means the host has not reported its state yet. */
data class ThreadPullRequestLink(
    val url: String,
    val provider: String,
    val repository: String,
    val number: Int,
    val projectId: String?,
    val source: ThreadPullRequestLinkSource,
    val watching: Boolean,
    val snapshot: ThreadPullRequestSnapshot?,
)

/**
 * Host calls behind the pull request routes, one per pullRequests.* method in
 * packages/contracts/src/pullRequestMethods.ts plus the thread link commands (threadEnvironment.linkPullRequest,
 * unlinkPullRequest, watchPullRequest in useLinkedPullRequestActions.ts:48-50). Every default fails as not attached;
 * the live client (M3-INT) overrides them and the Preview client serves demo data.
 */
interface PullRequestCoreCalls {
    suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
        pullRequestsNotAttached("pull request environments")

    suspend fun listPullRequests(environmentId: String, input: PullRequestListInput): CoreValueResult<PullRequestListResult> =
        pullRequestsNotAttached("pullRequests.list")

    suspend fun loadPullRequestListStats(environmentId: String, refs: List<PullRequestRef>): CoreValueResult<List<PullRequestDiffStat>> =
        pullRequestsNotAttached("pullRequests.listStats")

    suspend fun loadPullRequestFilterOptions(
        environmentId: String,
        input: PullRequestFilterOptionsInput,
    ): CoreValueResult<PullRequestFilterOptions> = pullRequestsNotAttached("pullRequests.filterOptions")

    suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> =
        pullRequestsNotAttached("pullRequests.detail")

    suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> =
        pullRequestsNotAttached("pullRequests.activity")

    suspend fun loadPullRequestChecks(ref: PullRequestRef): CoreValueResult<List<PullRequestCheck>> =
        pullRequestsNotAttached("pullRequests.checks")

    /** Null when the host says the pull request is in no stack. */
    suspend fun loadPullRequestStack(ref: PullRequestRef): CoreValueResult<PullRequestStack?> =
        pullRequestsNotAttached("pullRequests.stack")

    suspend fun loadPullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> =
        pullRequestsNotAttached("pullRequests.reviewGuide")

    suspend fun generatePullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> =
        pullRequestsNotAttached("pullRequests.generateReviewGuide")

    suspend fun loadPullRequestThreadComments(
        ref: PullRequestRef,
        threadId: String,
        cursor: String,
    ): CoreValueResult<PullRequestThreadCommentsResult> = pullRequestsNotAttached("pullRequests.threadComments")

    suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> =
        pullRequestsNotAttached("pullRequests.diff")

    /** Full old/new file contents for one changed file (`pull_request_diff_file_contents`, PAR-13). */
    suspend fun loadPullRequestDiffFileContents(
        input: PullRequestDiffFileContentsInput,
    ): CoreValueResult<PullRequestDiffFileContentsResult> =
        pullRequestsNotAttached("pull_request_diff_file_contents")

    suspend fun loadPullRequestFilesViewed(ref: PullRequestRef): CoreValueResult<PullRequestFilesViewedResult> =
        pullRequestsNotAttached("pullRequests.filesViewed")

    suspend fun setPullRequestFilesViewed(
        ref: PullRequestRef,
        files: List<PullRequestFileViewedChange>,
    ): CoreValueResult<Unit> = pullRequestsNotAttached("pullRequests.setFilesViewed")

    /** Null when the host gives no per-file counts. */
    suspend fun loadPullRequestChangeBreakdown(ref: PullRequestRef): CoreValueResult<PullRequestChangeBreakdown?> =
        pullRequestsNotAttached("pullRequests.changeBreakdown")

    suspend fun runPullRequestAction(input: PullRequestActionInput): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.runAction")

    suspend fun updatePullRequest(input: PullRequestUpdateInput): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.update")

    suspend fun commentOnPullRequest(ref: PullRequestRef, body: String): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.comment")

    suspend fun updatePullRequestComment(
        ref: PullRequestRef,
        commentId: String,
        kind: PullRequestEditableCommentKind,
        body: String,
    ): CoreValueResult<Unit> = pullRequestsNotAttached("pullRequests.updateComment")

    suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.submitReview")

    suspend fun replyToPullRequestThread(ref: PullRequestRef, threadId: String, body: String): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.replyToThread")

    suspend fun setPullRequestThreadResolution(
        ref: PullRequestRef,
        threadId: String,
        resolved: Boolean,
    ): CoreValueResult<Unit> = pullRequestsNotAttached("pullRequests.setThreadResolution")

    suspend fun setPullRequestReaction(input: PullRequestReactionInput): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.setReaction")

    /** The explicit refresh one person presses (pullRequest.ts PullRequestInvalidateInput); null ref = the list. */
    suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.invalidate")

    suspend fun loadPullRequestReviewerCandidates(
        ref: PullRequestRef,
        query: String?,
    ): CoreValueResult<PullRequestReviewerCandidateList> = pullRequestsNotAttached("pullRequests.reviewerCandidates")

    suspend fun requestPullRequestReviewers(
        ref: PullRequestRef,
        reviewers: List<PullRequestReviewerCandidate>,
        requested: Boolean,
    ): CoreValueResult<Unit> = pullRequestsNotAttached("pullRequests.requestReviewers")

    suspend fun loadPullRequestLabelCandidates(ref: PullRequestRef): CoreValueResult<PullRequestLabelCandidateList> =
        pullRequestsNotAttached("pullRequests.labelCandidates")

    suspend fun setPullRequestLabels(ref: PullRequestRef, labels: List<String>, applied: Boolean): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.setLabels")

    suspend fun loadPullRequestLinkedThreads(ref: PullRequestRef): CoreValueResult<List<PullRequestLinkedThread>> =
        pullRequestsNotAttached("pullRequests.linkedThreads")

    suspend fun loadThreadPullRequests(environmentId: String, threadId: String): CoreValueResult<List<ThreadPullRequestLink>> =
        pullRequestsNotAttached("thread pull request links")

    /** [input] is a pull request URL or a number for the thread's repository (pullRequestLinkInput.ts). */
    suspend fun linkThreadPullRequest(environmentId: String, threadId: String, input: String): CoreValueResult<Unit> =
        pullRequestsNotAttached("threadEnvironment.linkPullRequest")

    suspend fun unlinkThreadPullRequest(environmentId: String, threadId: String, url: String): CoreValueResult<Unit> =
        pullRequestsNotAttached("threadEnvironment.unlinkPullRequest")

    suspend fun setThreadPullRequestWatch(
        environmentId: String,
        threadId: String,
        url: String,
        watching: Boolean,
    ): CoreValueResult<Unit> = pullRequestsNotAttached("threadEnvironment.watchPullRequest")
}

/** The failure every call returns until the live client attaches it. */
fun pullRequestsNotAttached(method: String): CoreValueResult.Failure =
    CoreValueResult.Failure("GOAT native core bridge is not attached for $method.", isUnavailable = true)
