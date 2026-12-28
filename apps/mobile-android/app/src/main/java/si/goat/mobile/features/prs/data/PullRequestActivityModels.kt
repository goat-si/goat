package si.goat.mobile.features.prs.data

/** Activity, diff, review and guide shapes from packages/contracts/src/pullRequest.ts and pullRequestReviewGuide.ts. */

enum class PullRequestReactionContent(val wire: String, val emoji: String) {
    THUMBS_UP("thumbs-up", "\uD83D\uDC4D"),
    THUMBS_DOWN("thumbs-down", "\uD83D\uDC4E"),
    LAUGH("laugh", "\uD83D\uDE04"),
    HOORAY("hooray", "\uD83C\uDF89"),
    CONFUSED("confused", "\uD83D\uDE15"),
    HEART("heart", "\u2764\uFE0F"),
    ROCKET("rocket", "\uD83D\uDE80"),
    EYES("eyes", "\uD83D\uDC40"),
}

/** PullRequestReaction (pullRequest.ts:136-142). [actors] excludes the viewer when [viewerHasReacted]. */
data class PullRequestReaction(
    val content: PullRequestReactionContent,
    val count: Int,
    val actors: List<String>,
    val viewerHasReacted: Boolean,
)

enum class PullRequestCommentKind(val wire: String) {
    ISSUE_COMMENT("issue-comment"),
    REVIEW_COMMENT("review-comment"),
    REVIEW("review"),
}

/** PullRequestComment (pullRequest.ts:152-164). */
data class PullRequestComment(
    val id: String,
    val kind: PullRequestCommentKind,
    val author: PullRequestActor?,
    val body: String,
    val createdAt: String,
    val url: String?,
    val path: String?,
    val reviewState: String?,
    val editedAt: String? = null,
    val reactions: List<PullRequestReaction> = emptyList(),
    val canEdit: Boolean? = null,
)

enum class PullRequestDiffSide(val wire: String) { LEFT("left"), RIGHT("right") }

/** PullRequestThreadComment (pullRequest.ts:173-187). */
data class PullRequestThreadComment(
    val id: String,
    val author: PullRequestActor?,
    val body: String,
    val createdAt: String,
    val url: String?,
    val editedAt: String? = null,
    val reviewUrl: String? = null,
    val reactions: List<PullRequestReaction> = emptyList(),
    val canEdit: Boolean? = null,
    val diffHunk: String? = null,
    val originalStartLine: Int? = null,
    val originalLine: Int? = null,
)

/**
 * PullRequestReviewThread and PullRequestOverviewThread (pullRequest.ts:190-211). An overview thread (a thread
 * on the change request as a whole) has a null [path] and [line].
 */
data class PullRequestReviewThread(
    val id: String,
    val path: String?,
    val line: Int?,
    val side: PullRequestDiffSide,
    val isResolved: Boolean,
    val isOutdated: Boolean,
    val comments: List<PullRequestThreadComment>,
    val commentCount: Int? = null,
    val nextCommentsCursor: String? = null,
    val canResolve: Boolean? = null,
)

data class PullRequestCommit(
    val oid: String,
    val messageHeadline: String,
    val committedDate: String,
    val additions: Int? = null,
    val deletions: Int? = null,
    val authors: List<PullRequestActor> = emptyList(),
)

/** PullRequestActivity (pullRequest.ts:779-791). Conversation threads are [reviewThreads] then [overviewThreads], each once. */
data class PullRequestActivity(
    val comments: List<PullRequestComment>,
    val commentCount: Int,
    val commentsTruncated: Boolean,
    val reviewThreads: List<PullRequestReviewThread>,
    val commits: List<PullRequestCommit>,
    val overviewThreads: List<PullRequestReviewThread> = emptyList(),
    val reviewThreadsTruncated: Boolean = false,
    val reactions: List<PullRequestReaction> = emptyList(),
    val author: PullRequestActor? = null,
    val reviewers: List<PullRequestActor>? = null,
) {
    val conversationThreads: List<PullRequestReviewThread> get() = (reviewThreads + overviewThreads).distinctBy { it.id }
}

data class PullRequestThreadCommentsResult(
    val comments: List<PullRequestThreadComment>,
    val nextCursor: String?,
    val hiddenCount: Int = 0,
)

data class PullRequestDiffRevision(val baseSha: String?, val headSha: String)

/** PullRequestDiffInput (pullRequest.ts:801-807). */
data class PullRequestDiffInput(
    val ref: PullRequestRef,
    val cursor: String? = null,
    val commit: String? = null,
    val path: String? = null,
)

data class PullRequestOmittedFileStat(val path: String, val additions: Int, val deletions: Int)

/** PullRequestDiffResult (pullRequest.ts:813-820): a unified patch page. */
data class PullRequestDiffResult(
    val patch: String,
    val truncated: Boolean,
    val nextCursor: String?,
    val omittedFileStats: List<PullRequestOmittedFileStat> = emptyList(),
    val revision: PullRequestDiffRevision? = null,
)

enum class PullRequestFileViewedState(val wire: String) { UNVIEWED("unviewed"), VIEWED("viewed"), DISMISSED("dismissed") }

data class PullRequestFileViewed(val path: String, val state: PullRequestFileViewedState)

/** Only files the host reported; a file missing from [files] is unviewed. */
data class PullRequestFilesViewedResult(val files: List<PullRequestFileViewed>, val truncated: Boolean)

data class PullRequestFileViewedChange(val path: String, val viewed: Boolean, val revision: String? = null)

/** PullRequestReviewPosition (pullRequest.ts:925-940). */
sealed interface PullRequestReviewPosition {
    data class Added(val newLine: Int) : PullRequestReviewPosition
    data class Deleted(val oldLine: Int) : PullRequestReviewPosition
    data class Context(val oldLine: Int, val newLine: Int, val side: PullRequestDiffSide) : PullRequestReviewPosition
}

/** PullRequestReviewCommentDraft (pullRequest.ts:941-949). */
data class PullRequestReviewCommentDraft(
    val path: String,
    val position: PullRequestReviewPosition,
    val body: String,
    val oldPath: String? = null,
    val startPosition: PullRequestReviewPosition? = null,
)

/** PullRequestSubmitReviewInput (pullRequest.ts:950-958). */
data class PullRequestSubmitReviewInput(
    val ref: PullRequestRef,
    val verdict: PullRequestReviewVerdict,
    val body: String,
    val comments: List<PullRequestReviewCommentDraft>,
    val expectedHeadSha: String? = null,
)

enum class PullRequestEditableCommentKind(val wire: String) { ISSUE_COMMENT("issue-comment"), REVIEW_COMMENT("review-comment") }

/** PullRequestReactionInput (pullRequest.ts): a null [subjectId] reacts to the pull request itself. */
data class PullRequestReactionInput(
    val ref: PullRequestRef,
    val content: PullRequestReactionContent,
    val reacted: Boolean,
    val subjectId: String? = null,
)

data class PullRequestLineCount(val additions: Int, val deletions: Int)

/** PullRequestChangeBreakdown (pullRequest.ts:858-871); null when the host gives no per-file counts. */
data class PullRequestChangeBreakdown(
    val code: PullRequestLineCount,
    val tests: PullRequestLineCount,
    val mocks: PullRequestLineCount,
    val generated: PullRequestLineCount,
    val docs: PullRequestLineCount,
)

enum class PullRequestReviewGuideAttentionKind(val wire: String) {
    TRADEOFF("tradeoff"),
    CONTRACT("contract"),
    PRODUCT("product"),
    RISK("risk"),
    ACCESSIBILITY("accessibility"),
}

data class PullRequestReviewGuideExcerpt(
    val path: String,
    val side: String,
    val start: Int,
    val end: Int,
    val caption: String,
)

data class PullRequestReviewGuideNote(val path: String, val line: Int, val title: String, val body: String)

data class PullRequestReviewGuideFile(val path: String, val note: String? = null)

/** PullRequestReviewGuideStop (pullRequestReviewGuide.ts:30-42). */
data class PullRequestReviewGuideStop(
    val title: String,
    val summary: String,
    val attention: Attention?,
    val excerpts: List<PullRequestReviewGuideExcerpt>,
    val files: List<PullRequestReviewGuideFile>,
    val notes: List<PullRequestReviewGuideNote>,
    val questions: List<String>,
) {
    data class Attention(val kind: PullRequestReviewGuideAttentionKind, val note: String)
}

data class PullRequestReviewGuide(
    val headSha: String,
    val generatedAt: String,
    val modelLabel: String,
    val stops: List<PullRequestReviewGuideStop>,
)

/** PullRequestReviewGuideRun (pullRequestReviewGuide.ts:53-63). */
sealed interface PullRequestReviewGuideRun {
    val headSha: String
    data class Running(override val headSha: String, val startedAt: String) : PullRequestReviewGuideRun
    data class Failed(override val headSha: String, val failedAt: String, val detail: String) : PullRequestReviewGuideRun
}

data class PullRequestReviewGuideResult(
    val guide: PullRequestReviewGuide?,
    val run: PullRequestReviewGuideRun?,
    val currentHeadSha: String?,
)
