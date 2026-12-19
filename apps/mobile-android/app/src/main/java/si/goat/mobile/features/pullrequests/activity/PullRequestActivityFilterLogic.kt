package si.goat.mobile.features.pullrequests.activity

import si.goat.mobile.features.pullrequests.data.PullRequestActivity
import si.goat.mobile.features.pullrequests.data.PullRequestActor
import si.goat.mobile.features.pullrequests.data.PullRequestComment
import si.goat.mobile.features.pullrequests.data.PullRequestCommit
import si.goat.mobile.features.pullrequests.data.PullRequestReviewThread
import si.goat.mobile.features.pullrequests.data.PullRequestStatus
import si.goat.mobile.features.pullrequests.data.PullRequestTime

/**
 * Activity timeline filter, collapsing, and row ordering.
 *
 * Ports:
 * - apps/mobile/src/features/pull-requests/pullRequestActivityFilter.ts:8-78
 * - apps/mobile/src/features/pull-requests/PullRequestTimeline.logic.ts:1-9
 * - apps/mobile/src/features/pull-requests/PullRequestTimeline.tsx:180-338
 * - apps/mobile/src/features/pull-requests/usePullRequestActivityRows.tsx:24-42
 * - apps/mobile/src/features/pull-requests/pullRequestDiffComments.ts:22-24
 */
enum class ActivityFilterKind(val id: String, val label: String) {
    ALL("all", "All activity"),
    COMMENTS("comments", "Comments"),
    COMMITS("commits", "Commits"),
}

data class ActivityFilter(
    val kind: ActivityFilterKind = ActivityFilterKind.ALL,
    val bots: Boolean = false,
    val resolved: Boolean = false,
    val newestFirst: Boolean = true,
)

val DEFAULT_ACTIVITY_FILTER = ActivityFilter()

data class ActivityVisibilityPreference(
    val bots: Boolean = false,
    val resolved: Boolean = false,
)

/**
 * Process-scoped store for the user's saved bot/resolved visibility toggles
 * (RN usePullRequestActivityFilter.ts:14-48).
 */
class ActivityVisibilityPreferenceStore(
    initial: ActivityVisibilityPreference = ActivityVisibilityPreference(),
) {
    @Volatile
    private var current: ActivityVisibilityPreference = initial

    fun read(): ActivityVisibilityPreference = current

    fun update(transform: (ActivityVisibilityPreference) -> ActivityVisibilityPreference) {
        current = transform(current)
    }

    companion object {
        val Shared = ActivityVisibilityPreferenceStore()
    }
}

data class FilteredActivityResult(
    val activity: PullRequestActivity,
    val hiddenCount: Int,
)

private fun isBot(actor: PullRequestActor?): Boolean = actor?.isBot == true

/** A bot's approval or change request is a verdict, not chatter (pullRequestActivityFilter.ts:26-30). */
private fun isVerdict(reviewState: String?): Boolean {
    val state = PullRequestStatus.normalizedReviewState(reviewState?.trim())
    return state == "APPROVED" || state == "CHANGES_REQUESTED"
}

private fun eventCount(activity: PullRequestActivity): Int {
    val threads = activity.conversationThreads
    val discussionIds = threads.flatMap { thread -> thread.comments.map { it.id } }.toSet()
    return activity.comments.count { it.id !in discussionIds } + threads.size + activity.commits.size
}

/** Filters pull request activity per RN pullRequestActivityFilter.ts:44-77. */
fun filterPullRequestActivity(
    activity: PullRequestActivity,
    filter: ActivityFilter,
): FilteredActivityResult {
    fun shown(thread: PullRequestReviewThread): Boolean =
        filter.kind != ActivityFilterKind.COMMITS &&
            (filter.resolved || !thread.isResolved) &&
            (filter.bots ||
                (thread.commentCount ?: 0) > thread.comments.size ||
                thread.nextCommentsCursor != null ||
                thread.comments.any { !isBot(it.author) })

    val reviewThreads = activity.reviewThreads.filter(::shown)
    val overviewThreads = activity.overviewThreads.filter(::shown)
    val allDiscussionIds = activity.conversationThreads
        .flatMap { thread -> thread.comments.map { it.id } }
        .toSet()

    val comments = if (filter.kind == ActivityFilterKind.COMMITS) {
        emptyList()
    } else {
        activity.comments.filter { comment ->
            comment.id !in allDiscussionIds &&
                (filter.bots || !isBot(comment.author) || isVerdict(comment.reviewState)) &&
                (filter.resolved || comment.reviewState?.trim()?.lowercase() != "dismissed")
        }
    }

    val filtered = activity.copy(
        comments = comments,
        reviewThreads = reviewThreads,
        overviewThreads = overviewThreads,
        commits = if (filter.kind == ActivityFilterKind.COMMENTS) emptyList() else activity.commits,
        commentsTruncated = filter.kind != ActivityFilterKind.COMMITS && activity.commentsTruncated,
        reviewThreadsTruncated = filter.kind != ActivityFilterKind.COMMITS && activity.reviewThreadsTruncated,
    )
    return FilteredActivityResult(
        activity = filtered,
        hiddenCount = eventCount(activity) - eventCount(filtered),
    )
}

/** Avoids cutting inside a UTF-16 surrogate pair at offset 1200 (PullRequestTimeline.logic.ts:1-9). */
fun collapsedTimelineCommentMarkdown(body: String): String {
    if (body.length <= 1200) return body
    val cut = if (Character.isHighSurrogate(body[1199]) && Character.isLowSurrogate(body[1200])) {
        1199
    } else {
        1200
    }
    return body.substring(0, cut)
}

/** RN PullRequestTimeline.tsx:86: `body.length > 450 || body.split("\n").length > 8`. */
fun isLongTimelineComment(body: String): Boolean =
    body.length > 450 || body.count { it == '\n' } >= 8

/** RN pullRequestDiffComments.ts:22-24. */
fun discussionCommentCountLabel(count: Int): String =
    "$count ${if (count == 1) "comment" else "comments"}"

sealed interface TimelineRowItem {
    val key: String
    val timestamp: String

    data class Comment(
        override val key: String,
        override val timestamp: String,
        val comment: PullRequestComment,
    ) : TimelineRowItem

    data class Discussion(
        override val key: String,
        override val timestamp: String,
        val thread: PullRequestReviewThread,
    ) : TimelineRowItem

    data class Commit(
        override val key: String,
        override val timestamp: String,
        val commit: PullRequestCommit,
    ) : TimelineRowItem

    data object Truncated : TimelineRowItem {
        override val key: String = "truncated"
        override val timestamp: String = ""
    }

    data object Empty : TimelineRowItem {
        override val key: String = "empty"
        override val timestamp: String = ""
    }
}

/**
 * Builds ordered timeline rows matching PullRequestTimeline.tsx:212-337 and
 * usePullRequestActivityRows.tsx:24-42.
 */
fun buildTimelineRows(
    activity: PullRequestActivity,
    filter: ActivityFilter,
): List<TimelineRowItem> {
    val filtered = filterPullRequestActivity(activity, filter).activity
    val threads = filtered.conversationThreads
    val discussionIds = threads.flatMap { thread -> thread.comments.map { it.id } }.toSet()

    val events = buildList<TimelineRowItem> {
        filtered.comments
            .filter { it.id !in discussionIds }
            .forEach { comment ->
                add(TimelineRowItem.Comment("comment:${comment.id}", comment.createdAt, comment))
            }
        threads.forEach { thread ->
            add(
                TimelineRowItem.Discussion(
                    key = "discussion:${thread.id}",
                    timestamp = thread.comments.firstOrNull()?.createdAt.orEmpty(),
                    thread = thread,
                ),
            )
        }
        filtered.commits.forEach { commit ->
            add(TimelineRowItem.Commit("commit:${commit.oid}", commit.committedDate, commit))
        }
    }.sortedWith(
        if (filter.newestFirst) {
            compareByDescending { PullRequestTime.epochMillis(it.timestamp) }
        } else {
            compareBy { PullRequestTime.epochMillis(it.timestamp) }
        },
    ).toMutableList()

    if (filtered.commentsTruncated || filtered.reviewThreadsTruncated) {
        events.add(TimelineRowItem.Truncated)
    }
    if (events.isEmpty()) {
        events.add(TimelineRowItem.Empty)
    }
    return events
}
