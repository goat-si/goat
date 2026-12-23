package si.goat.mobile.features.prs.data

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/**
 * Review drafts: pullRequestReviewDrafts.ts and usePullRequestReviewDraft.ts. One draft per pull request holds the
 * review summary, a conversation comment and the pending inline comments that go out with the next review.
 */
data class PendingReviewComment(
    val id: String,
    val path: String,
    val position: PullRequestReviewPosition,
    val body: String,
    val headSha: String,
    val code: String,
    val oldPath: String? = null,
    val startPosition: PullRequestReviewPosition? = null,
) {
    val draft: PullRequestReviewCommentDraft
        get() = PullRequestReviewCommentDraft(path, position, body, oldPath, startPosition)
}

data class ReviewDraft(
    val summary: String = "",
    val comment: String = "",
    val comments: List<PendingReviewComment> = emptyList(),
) {
    val isEmpty: Boolean get() = summary.isEmpty() && comment.isEmpty() && comments.isEmpty()

    companion object {
        val EMPTY = ReviewDraft()
    }
}

/** Saves drafts on this device (RN writes documents/pull-request-drafts/drafts.json). */
interface ReviewDraftPersistence {
    /** Null when the saved drafts could not be read. */
    fun load(): Map<String, ReviewDraft>?

    /** False when the drafts could not be saved. */
    fun save(drafts: Map<String, ReviewDraft>): Boolean
}

data class ReviewDraftState(
    val drafts: Map<String, ReviewDraft> = emptyMap(),
    val ready: Boolean = false,
    val error: String? = null,
)

class PullRequestReviewDraftStore(private val persistence: ReviewDraftPersistence? = null) {
    private val _state = MutableStateFlow(ReviewDraftState(ready = persistence == null))
    val state: StateFlow<ReviewDraftState> = _state.asStateFlow()

    /** Reads saved drafts once; a failed read can be retried by calling again. */
    fun load() {
        val store = persistence ?: return
        if (_state.value.ready) return
        val drafts = store.load()
        _state.value = if (drafts == null) {
            _state.value.copy(error = "Could not restore review drafts. Reopen this screen to retry.")
        } else {
            ReviewDraftState(drafts = drafts, ready = true)
        }
    }

    fun draft(target: PullRequestTarget): ReviewDraft = _state.value.drafts[key(target)] ?: ReviewDraft.EMPTY

    /** Ignored until drafts are loaded, as RN does, so a late load never overwrites an edit. */
    fun update(target: PullRequestTarget, transform: (ReviewDraft) -> ReviewDraft) {
        _state.update { current ->
            if (!current.ready) return@update current
            val key = key(target)
            current.copy(drafts = current.drafts + (key to transform(current.drafts[key] ?: ReviewDraft.EMPTY)))
        }
    }

    /** Writes non-empty drafts; RN does this 200 ms after an edit and when the app leaves the foreground. */
    fun flush(): Boolean = synchronized(flushLock) { flushLocked() }

    // One save at a time: saves from a closing screen and a newer one share the temp file.
    private val flushLock = Any()

    private fun flushLocked(): Boolean {
        val store = persistence ?: return true
        val current = _state.value
        if (!current.ready) return false
        val saved = store.save(current.drafts.filterValues { !it.isEmpty })
        _state.update {
            it.copy(error = if (saved) null else "Drafts are kept in this session, but could not be saved on this device.")
        }
        return saved
    }

    companion object {
        /**
         * pullRequestReviewKey (pullRequestReviewDrafts.ts). The place of the host stays empty: a link names it and a list may not, and
         * both have to find the one draft of the pull request, also the drafts saved before.
         */
        fun key(target: PullRequestTarget): String =
            listOf(target.environmentId, target.projectId, "", target.repository, target.number.toString())
                .joinToString("\u001F")

        /** clearSubmittedReview (pullRequestReviewDrafts.ts): keeps whatever changed while the review was sent. */
        fun clearSubmitted(current: ReviewDraft, submitted: ReviewDraft): ReviewDraft = current.copy(
            summary = if (current.summary == submitted.summary) "" else current.summary,
            comments = current.comments.filter { comment -> submitted.comments.none { it == comment } },
        )

        /** reviewDraftReplacement (pullRequestReviewDrafts.ts): the draft to replace when its head moved. */
        fun replacingDraftId(draft: ReviewDraft, headSha: String?, id: String?): String? {
            if (id == null || headSha == null) return null
            return id.takeIf { draft.comments.any { it.id == id && it.headSha != headSha } }
        }
    }
}
