package si.goat.mobile.features.prs.data

/**
 * Pull request shapes from packages/contracts/src/pullRequest.ts, kept to the fields the mobile screens read.
 * Enum [wire] values are the contract literals, so the live client maps them one to one.
 */

enum class PullRequestState(val wire: String) { OPEN("open"), CLOSED("closed"), MERGED("merged") }

/** PullRequestListState (pullRequest.ts:23). */
enum class PullRequestListState(val wire: String) { ALL("all"), OPEN("open"), CLOSED("closed"), MERGED("merged") }

/** PullRequestInvolvement (pullRequest.ts:17). */
enum class PullRequestInvolvement(val wire: String) { ALL("all"), REVIEWING("reviewing"), AUTHORED("authored") }

enum class PullRequestReviewDecision(val wire: String) {
    APPROVED("approved"),
    CHANGES_REQUESTED("changes-requested"),
    REVIEW_REQUIRED("review-required"),
}

enum class PullRequestChecksState(val wire: String) { PASSING("passing"), FAILING("failing"), PENDING("pending") }

enum class PullRequestMergeability(val wire: String) { MERGEABLE("mergeable"), CONFLICTING("conflicting"), UNKNOWN("unknown") }

enum class PullRequestMergeMethod(val wire: String) {
    MERGE("merge"),
    SQUASH("squash"),
    REBASE("rebase"),
    FAST_FORWARD("fast-forward"),
}

/** PullRequestAction (pullRequest.ts:66-78). */
enum class PullRequestAction(val wire: String) {
    MERGE("merge"),
    READY("ready"),
    DRAFT("draft"),
    CLOSE("close"),
    REOPEN("reopen"),
    DELETE_BRANCH("delete-branch"),
    UPDATE_BRANCH("update-branch"),
    ENABLE_AUTO_MERGE("enable-auto-merge"),
    DISABLE_AUTO_MERGE("disable-auto-merge"),
    REVERT("revert"),
    APPROVE_WORKFLOWS("approve-workflows"),
}

enum class PullRequestUpdateMethod(val wire: String) { MERGE("merge"), REBASE("rebase") }

enum class PullRequestBaseComparison(val wire: String) { UP_TO_DATE("up-to-date"), BEHIND("behind"), UNKNOWN("unknown") }

enum class PullRequestReviewVerdict(val wire: String) {
    COMMENT("comment"),
    APPROVE("approve"),
    REQUEST_CHANGES("request-changes"),
}

/** PullRequestListFilters.draft. */
enum class PullRequestDraftFilter(val wire: String) { ONLY("only"), HIDE("hide") }

/** PullRequestListFilters.review. */
enum class PullRequestReviewFilter(val wire: String) {
    APPROVED("approved"),
    CHANGES_REQUESTED("changes-requested"),
    REVIEW_REQUIRED("review-required"),
    NONE("none"),
}

/** PullRequestListFilters.checks. */
enum class PullRequestChecksFilter(val wire: String) { PASSING("passing"), FAILING("failing") }

data class PullRequestActor(
    val login: String,
    val name: String? = null,
    val avatarUrl: String? = null,
    val isBot: Boolean = false,
)

data class PullRequestLabel(val name: String, val color: String? = null, val description: String? = null)

/** PullRequestListFilters (pullRequest.ts:38-48). Label groups: every group must match, any name in a group. */
data class PullRequestListFilters(
    val draft: PullRequestDraftFilter? = null,
    val review: PullRequestReviewFilter? = null,
    val checks: PullRequestChecksFilter? = null,
    val labels: List<List<String>>? = null,
    val excludedLabels: List<String>? = null,
    val author: String? = null,
) {
    val isEmpty: Boolean
        get() = draft == null && review == null && checks == null && labels.isNullOrEmpty() &&
            excludedLabels.isNullOrEmpty() && author == null
}

data class PullRequestStackMembership(val number: Int, val position: Int, val size: Int, val base: String)

/** PullRequestListEntry (pullRequest.ts:359-386). */
data class PullRequestListEntry(
    val provider: String,
    val host: String,
    val projectId: String,
    val projectTitle: String,
    val repository: String,
    val number: Int,
    val title: String,
    val url: String,
    val author: PullRequestActor?,
    val headBranch: String,
    val baseBranch: String,
    val state: PullRequestState,
    val isDraft: Boolean,
    val mergeability: PullRequestMergeability,
    val additions: Int,
    val deletions: Int,
    val createdAt: String,
    val updatedAt: String,
    val viewerReviewRequested: Boolean,
    val labels: List<PullRequestLabel>,
    val reviewDecision: PullRequestReviewDecision? = null,
    val checksState: PullRequestChecksState? = null,
    val rebaseRequired: Boolean = false,
    val stack: PullRequestStackMembership? = null,
)

/** PullRequestListInput (pullRequest.ts:397-411). */
data class PullRequestListInput(
    val state: PullRequestListState,
    val involvement: PullRequestInvolvement? = null,
    val filters: PullRequestListFilters? = null,
    val projectId: String? = null,
    val projectIds: List<String>? = null,
    val host: String? = null,
    val includeUpstream: Boolean? = null,
    val limit: Int? = null,
    val cursors: Map<String, String>? = null,
    val query: String? = null,
)

data class PullRequestProviderSummary(
    val host: String,
    val kind: String,
    val searchesOnHost: Boolean,
    val projectCount: Int,
    val configured: Boolean,
    val detail: String?,
    val projectIds: List<String>? = null,
)

data class PullRequestListProjectError(val projectId: String, val projectTitle: String, val message: String)

/** PullRequestListResult (pullRequest.ts:434-443). */
data class PullRequestListResult(
    val viewers: Map<String, String>,
    val providers: List<PullRequestProviderSummary>,
    val entries: List<PullRequestListEntry>,
    val errors: List<PullRequestListProjectError>,
    val truncated: Boolean,
    val nextCursors: Map<String, String>,
)

/** PullRequestRef (pullRequest.ts:446-453), plus the environment the request goes to. */
data class PullRequestRef(
    val environmentId: String,
    val projectId: String,
    val repository: String,
    val number: Int,
    val host: String? = null,
)

data class PullRequestDiffStat(
    val projectId: String,
    val repository: String,
    val number: Int,
    val additions: Int,
    val deletions: Int,
    val host: String? = null,
)

enum class PullRequestFilterOptionKind(val wire: String) { LABELS("labels"), AUTHORS("authors"), REFERENCES("references") }

/** PullRequestFilterOptionsInput (pullRequest.ts:589-599). */
data class PullRequestFilterOptionsInput(
    val kind: PullRequestFilterOptionKind,
    val projectId: String? = null,
    val projectIds: List<String>? = null,
    val host: String? = null,
    val repository: String? = null,
    val includeUpstream: Boolean? = null,
    val query: String? = null,
)

data class PullRequestFilterOptions(
    val labels: List<PullRequestLabel>,
    val authors: List<PullRequestActor>,
    val truncated: Boolean,
)

enum class PullRequestCheckStatus(val wire: String) {
    PENDING("pending"),
    ACTION_REQUIRED("action-required"),
    SUCCESS("success"),
    FAILURE("failure"),
    SKIPPED("skipped"),
    NEUTRAL("neutral"),
    CANCELLED("cancelled"),
}

data class PullRequestCheck(
    val name: String,
    val status: PullRequestCheckStatus,
    val description: String? = null,
    val url: String? = null,
    val required: Boolean = false,
)

data class PullRequestReviewCapabilities(
    val inlineComment: Boolean,
    val rangeComment: Boolean = false,
    val reply: Boolean,
    val resolve: Boolean,
    val verdicts: List<PullRequestReviewVerdict>,
)

data class PullRequestEditCapabilities(
    val changeRequest: Boolean,
    val comment: Boolean,
    val maintainerEdits: Boolean = false,
)

data class PullRequestReviewerCapabilities(
    val request: Boolean,
    val listCandidates: Boolean,
    val searchCandidates: Boolean = false,
)

/** PullRequestCapabilities (pullRequest.ts:293-324). */
data class PullRequestCapabilities(
    val diff: Boolean,
    val comment: Boolean,
    val actions: List<PullRequestAction>,
    val mergeMethods: List<PullRequestMergeMethod>,
    val search: Boolean,
    val review: PullRequestReviewCapabilities,
    val reviewers: PullRequestReviewerCapabilities,
    val deleteBranch: Boolean = false,
    val updateMethods: List<PullRequestUpdateMethod> = emptyList(),
    val reactions: Boolean = false,
    val viewedFiles: Boolean = false,
    val edit: PullRequestEditCapabilities? = null,
    val stacks: Boolean = false,
    val labels: Boolean = false,
    val mentions: Boolean = false,
    val workflowRuns: Boolean = false,
    val forgeActions: Set<PullRequestForgeActionKind> = emptySet(),
    /** The merge methods this provider can tie to an expected head; a merge with any other method is refused with one. */
    val expectedHeadMergeMethods: List<PullRequestMergeMethod> = emptyList(),
)

/** PullRequestViewerPermissions (pullRequest.ts:328-339). Null means the host did not report it. */
data class PullRequestViewerPermissions(
    val actions: List<PullRequestAction>,
    val comment: Boolean,
    val resolve: Boolean,
    val verdicts: List<PullRequestReviewVerdict>,
    val requestReviewers: Boolean,
    val updateMethods: List<PullRequestUpdateMethod>? = null,
    val labels: Boolean? = null,
    val editChangeRequest: Boolean? = null,
    val maintainerEdits: Boolean? = null,
    val forgeActions: Set<PullRequestForgeActionKind> = emptySet(),
)

data class PullRequestMergeQueueRemoval(val id: String, val removedAt: String, val reason: String?)

/** PullRequestDetail (pullRequest.ts:730-772). */
data class PullRequestDetail(
    val provider: String,
    val capabilities: PullRequestCapabilities,
    val viewerPermissions: PullRequestViewerPermissions,
    val projectId: String,
    val projectTitle: String,
    val workspaceRoot: String,
    val repository: String,
    val number: Int,
    val title: String,
    val body: String,
    val url: String,
    val author: PullRequestActor?,
    val state: PullRequestState,
    val isDraft: Boolean,
    val mergeability: PullRequestMergeability,
    val additions: Int,
    val deletions: Int,
    val changedFiles: Int,
    val headBranch: String,
    val baseBranch: String,
    val createdAt: String,
    val updatedAt: String,
    val mergedAt: String?,
    val closedAt: String?,
    val reviewers: List<PullRequestActor>,
    val labels: List<PullRequestLabel>,
    val checks: List<PullRequestCheck>,
    val mergeMethodsAllowed: Set<PullRequestMergeMethod>,
    val headSha: String? = null,
    val headRepositoryNameWithOwner: String? = null,
    val rebaseRequired: Boolean = false,
    val viewer: String? = null,
    val baseComparison: PullRequestBaseComparison? = null,
    val behindBy: Int? = null,
    val autoMergeEnabled: Boolean? = null,
    val autoMergeMethod: PullRequestMergeMethod? = null,
    val workflowApprovalsRequired: Int? = null,
    val mergeQueueRemoval: PullRequestMergeQueueRemoval? = null,
    val maintainerCanModify: Boolean? = null,
    val mergeQueue: PullRequestMergeQueue? = null,
)

/** PullRequestStack (pullRequest.ts:546-561). */
data class PullRequestStack(
    val id: String,
    val number: Int,
    val url: String,
    val base: String,
    val layers: List<Layer>,
) {
    data class Layer(
        val number: Int,
        val headBranch: String,
        val state: PullRequestState,
        val title: String? = null,
        val isDraft: Boolean = false,
        val headSha: String? = null,
    )
}

/** PullRequestActionInput (pullRequest.ts:900-911). */
data class PullRequestActionInput(
    val ref: PullRequestRef,
    val action: PullRequestAction,
    val headSha: String? = null,
    val mergeMethod: PullRequestMergeMethod? = null,
    val updateMethod: PullRequestUpdateMethod? = null,
)

/** PullRequestUpdateInput (pullRequest.ts:918-923). Null fields are left unchanged. */
data class PullRequestUpdateInput(
    val ref: PullRequestRef,
    val title: String? = null,
    val body: String? = null,
    val maintainerCanModify: Boolean? = null,
)

enum class PullRequestReviewerKind(val wire: String) { USER("user"), TEAM("team") }

data class PullRequestReviewerCandidate(
    val id: String,
    val kind: PullRequestReviewerKind,
    val login: String,
    val name: String? = null,
    val avatarUrl: String? = null,
    val isRequested: Boolean,
)

data class PullRequestReviewerCandidateList(val candidates: List<PullRequestReviewerCandidate>, val truncated: Boolean)

data class PullRequestLabelCandidate(
    val name: String,
    val color: String?,
    val description: String?,
    val isApplied: Boolean,
)

data class PullRequestLabelCandidateList(val candidates: List<PullRequestLabelCandidate>, val truncated: Boolean)

/** PullRequestLinkedThreadsResult (pullRequest.ts:486-496). */
data class PullRequestLinkedThread(
    val id: String,
    val projectId: String,
    val title: String,
    val archivedAt: String? = null,
    val settled: Boolean = false,
)
