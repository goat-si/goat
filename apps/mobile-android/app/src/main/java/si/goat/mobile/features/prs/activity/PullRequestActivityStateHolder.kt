package si.goat.mobile.features.prs.activity

import java.util.Locale
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.hostCallNotAttached
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestForgeAction
import si.goat.mobile.features.prs.data.PullRequestPermissions
import si.goat.mobile.features.prs.data.PullRequestReaction
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestReactionInput
import si.goat.mobile.features.prs.data.PullRequestRefreshSignals
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.detail.PullRequestForgeActionStrings
import si.goat.mobile.features.prs.detail.changeRequestHost
import si.goat.mobile.features.prs.detail.pullRequestForgeCallsFor

private const val MAX_DISMISS_REASON = 1024

data class PullRequestActivityUiState(
    val pending: Boolean = true,
    val activity: PullRequestActivity? = null,
    val filter: ActivityFilter = DEFAULT_ACTIVITY_FILTER,
    val rows: List<TimelineRowItem> = emptyList(),
    val hiddenCount: Int = 0,
    val error: String? = null,
    val unavailable: String? = null,
    val pendingReactions: Map<String, PendingReactionOverlay> = emptyMap(),
    val reactionErrorTitle: String? = null,
    val reactionErrorDetail: String? = null,
    val dismissingReviewId: String? = null,
) {
    val showsStatus: Boolean get() = pending || error != null || unavailable != null
}

/**
 * State holder for the PR Activity tab (RN usePullRequestActivityRows.tsx + PullRequestReactions.tsx
 * + usePullRequestActivityFilter.ts).
 */
class PullRequestActivityStateHolder(
    private val target: PullRequestTarget,
    detail: PullRequestDetail,
    environment: PullRequestEnvironment?,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
    private val visibilityStore: ActivityVisibilityPreferenceStore = ActivityVisibilityPreferenceStore.Shared,
) {
    private var currentDetail: PullRequestDetail = detail
    private var currentEnvironment: PullRequestEnvironment? = environment

    val permissions: PullRequestPermissions
        get() = PullRequestPermissions.of(currentEnvironment, currentDetail)

    private val _uiState = MutableStateFlow(
        PullRequestActivityUiState(
            filter = initialFilter(),
        ),
    )
    val uiState: StateFlow<PullRequestActivityUiState> = _uiState.asStateFlow()

    private fun initialFilter(): ActivityFilter {
        val saved = visibilityStore.read()
        return DEFAULT_ACTIVITY_FILTER.copy(bots = saved.bots, resolved = saved.resolved)
    }

    fun updateContext(detail: PullRequestDetail, environment: PullRequestEnvironment?) {
        currentDetail = detail
        currentEnvironment = environment
    }

    // Reads are numbered; only the newest one applies, so a slow read started before a write cannot replace the
    // read the write triggered.
    private val reads = AtomicLong(0)

    fun load() {
        val read = reads.incrementAndGet()
        scope.launch(dispatcher) {
            _uiState.update { state ->
                state.copy(
                    pending = state.activity == null && state.unavailable == null,
                    error = null,
                )
            }
            val result = coreClient.loadPullRequestActivity(target.ref)
            if (read != reads.get()) return@launch
            when (result) {
                is CoreValueResult.Success -> {
                    _uiState.update { state ->
                        val activity = result.value
                        val filtered = filterPullRequestActivity(activity, state.filter)
                        state.copy(
                            pending = false,
                            activity = activity,
                            rows = buildTimelineRows(activity, state.filter),
                            hiddenCount = filtered.hiddenCount,
                            error = null,
                            unavailable = null,
                            pendingReactions = pruneSyncedOverlays(state.pendingReactions, activity),
                        )
                    }
                }
                is CoreValueResult.Failure -> {
                    _uiState.update { state ->
                        if (result.isUnavailable) {
                            state.copy(
                                pending = false,
                                unavailable = "Activity isn't available on this host.",
                                error = null,
                            )
                        } else {
                            state.copy(
                                pending = false,
                                error = result.message,
                                unavailable = null,
                            )
                        }
                    }
                }
            }
        }
    }

    /** The row of a comment a link names, or -1. A filter that hides it is lifted for now; the saved choice stays. */
    fun showComment(commentId: String): Int {
        val key = "comment:$commentId"
        _uiState.update { state ->
            val activity = state.activity
            if (activity == null || state.rows.any { it.key == key }) return@update state
            val open = state.filter.copy(kind = ActivityFilterKind.ALL, bots = true, resolved = true)
            state.copy(filter = open, rows = buildTimelineRows(activity, open), hiddenCount = filterPullRequestActivity(activity, open).hiddenCount)
        }
        return _uiState.value.rows.indexOfFirst { it.key == key }
    }

    fun setFilter(next: ActivityFilter) {
        val previous = _uiState.value.filter
        if (next.bots != previous.bots || next.resolved != previous.resolved) {
            visibilityStore.update { saved ->
                ActivityVisibilityPreference(
                    bots = if (next.bots == previous.bots) saved.bots else next.bots,
                    resolved = if (next.resolved == previous.resolved) saved.resolved else next.resolved,
                )
            }
        }
        _uiState.update { state ->
            val activity = state.activity
            if (activity == null) {
                state.copy(filter = next)
            } else {
                val filtered = filterPullRequestActivity(activity, next)
                state.copy(
                    filter = next,
                    rows = buildTimelineRows(activity, next),
                    hiddenCount = filtered.hiddenCount,
                )
            }
        }
    }

    fun displayedReactions(subjectId: String?, base: List<PullRequestReaction>): List<PullRequestReaction> {
        val key = subjectKey(subjectId)
        val overlay = _uiState.value.pendingReactions[key] ?: return base
        val signature = pullRequestReactionsSignature(base)
        if (overlay.signature != signature) return base
        return applyPendingPullRequestReactions(base, overlay.values)
    }

    fun toggleReaction(
        subjectId: String?,
        content: PullRequestReactionContent,
        reacted: Boolean,
    ) {
        val base = findReactionsForSubject(_uiState.value.activity, subjectId)
        val signature = pullRequestReactionsSignature(base)
        val key = subjectKey(subjectId)
        val entry = PendingPullRequestReaction(reacted)

        _uiState.update { state ->
            val existing = state.pendingReactions[key]
            val currentMap = if (existing != null && existing.signature == signature) {
                existing.values
            } else {
                emptyMap()
            }
            val updated = PendingReactionOverlay(signature, currentMap + (content to entry))
            state.copy(pendingReactions = state.pendingReactions + (key to updated))
        }

        scope.launch(dispatcher) {
            val result = coreClient.setPullRequestReaction(
                PullRequestReactionInput(
                    ref = target.ref,
                    content = content,
                    reacted = reacted,
                    subjectId = subjectId,
                ),
            )
            when (result) {
                is CoreValueResult.Success -> load()
                is CoreValueResult.Failure -> {
                    _uiState.update { state ->
                        val current = state.pendingReactions[key]
                        val nextMap = if (current != null && current.values[content] === entry) {
                            val remaining = current.values - content
                            if (remaining.isEmpty()) {
                                state.pendingReactions - key
                            } else {
                                state.pendingReactions + (key to current.copy(values = remaining))
                            }
                        } else {
                            state.pendingReactions
                        }
                        state.copy(
                            pendingReactions = nextMap,
                            reactionErrorTitle = "Couldn't save the reaction",
                            reactionErrorDetail = "Try again in a moment.",
                        )
                    }
                }
            }
        }
    }

    /** Withdraws a verdict; the forge shows [reason] with it. Reloads also after a failure, because the review may be gone. */
    fun dismissReview(reviewId: String, reason: String, locale: Locale = Locale.getDefault()) {
        val message = reason.trim().take(MAX_DISMISS_REASON)
        if (message.isEmpty() || _uiState.value.dismissingReviewId != null) return
        _uiState.update { it.copy(dismissingReviewId = reviewId) }
        scope.launch(dispatcher) {
            try {
                val ref = target.ref.let { it.copy(host = it.host ?: changeRequestHost(currentDetail.url)) }
                val result = pullRequestForgeCallsFor(coreClient)?.runAction(ref, PullRequestForgeAction.DismissReview(reviewId, message))
                    ?: hostCallNotAttached()
                if (result is CoreValueResult.Failure) _uiState.update {
                    it.copy(
                        reactionErrorTitle = PullRequestForgeActionStrings.dismissFailed(locale),
                        reactionErrorDetail = result.message.ifBlank { PullRequestForgeActionStrings.tryAgain(locale) },
                    )
                }
                coreClient.invalidatePullRequests(target.environmentId, ref)
                load()
                PullRequestRefreshSignals.changed(target)
            } finally {
                _uiState.update { it.copy(dismissingReviewId = null) }
            }
        }
    }

    fun dismissReactionError() {
        _uiState.update { it.copy(reactionErrorTitle = null, reactionErrorDetail = null) }
    }

    private fun subjectKey(subjectId: String?): String = subjectId ?: "__pr__"

    private fun findReactionsForSubject(
        activity: PullRequestActivity?,
        subjectId: String?,
    ): List<PullRequestReaction> {
        if (activity == null) return emptyList()
        if (subjectId == null) return activity.reactions
        activity.comments.firstOrNull { it.id == subjectId }?.let { return it.reactions }
        activity.conversationThreads.forEach { thread ->
            thread.comments.firstOrNull { it.id == subjectId }?.let { return it.reactions }
        }
        return emptyList()
    }

    private fun pruneSyncedOverlays(
        overlays: Map<String, PendingReactionOverlay>,
        activity: PullRequestActivity,
    ): Map<String, PendingReactionOverlay> {
        if (overlays.isEmpty()) return overlays
        return overlays.filter { (key, overlay) ->
            val subjectId = if (key == "__pr__") null else key
            val sig = pullRequestReactionsSignature(findReactionsForSubject(activity, subjectId))
            overlay.signature == sig
        }
    }
}
