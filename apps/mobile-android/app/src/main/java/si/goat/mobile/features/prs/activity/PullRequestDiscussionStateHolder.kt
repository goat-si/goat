package si.goat.mobile.features.prs.activity

import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.designsystem.components.UnsentText
import si.goat.mobile.features.prs.data.PullRequestRefreshSignals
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
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestPermissions
import si.goat.mobile.features.prs.data.PullRequestReaction
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestReactionInput
import si.goat.mobile.features.prs.data.PullRequestReviewThread
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestThreadComment
import si.goat.mobile.features.prs.data.PullRequestTime

data class PullRequestDiscussionUiState(
    val activityLoading: Boolean = true,
    val detail: PullRequestDetail? = null,
    val environment: PullRequestEnvironment? = null,
    val thread: PullRequestReviewThread? = null,
    val comments: List<PullRequestThreadComment> = emptyList(),
    val nextCursor: String? = null,
    val replyBody: String = "",
    val busy: Boolean = false,
    val error: String? = null,
    val activityError: String? = null,
    val activityUnavailable: String? = null,
    val notice: String? = null,
    val pendingReactions: Map<String, PendingReactionOverlay> = emptyMap(),
    val reactionErrorTitle: String? = null,
    val reactionErrorDetail: String? = null,
) {
    val permissions: PullRequestPermissions
        get() = PullRequestPermissions.of(environment, detail)

    val canReply: Boolean
        get() = permissions.canReply && thread != null

    val canResolve: Boolean
        get() = permissions.canResolve && thread != null
}

/**
 * State holder for PullRequestDiscussionScreen (RN PullRequestDiscussionScreen.tsx:50-165).
 *
 * Manages thread comments, page-by-page loading via loadPullRequestThreadComments, replies,
 * resolve/unresolve, optimistic reactions, and dropping paged replies after an edited extra reply.
 */
class PullRequestDiscussionStateHolder(
    private val target: PullRequestTarget,
    private val discussionId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
) {
    private val replyKey = "pull-request:${target.environmentId}:${target.projectId}:${target.host}/${target.repository}#${target.number}:$discussionId"
    private val _uiState = MutableStateFlow(PullRequestDiscussionUiState(replyBody = UnsentText[replyKey]))
    val uiState: StateFlow<PullRequestDiscussionUiState> = _uiState.asStateFlow()

    private var extraComments: List<PullRequestThreadComment> = emptyList()
    private var cursorOverrideSet: Boolean = false
    private var cursorOverride: String? = null
    private var extraEdited: Boolean = false
    private var operationInFlight: Boolean = false

    fun load() {
        scope.launch(dispatcher) {
            _uiState.update { it.copy(activityLoading = true) }
            val envResult = coreClient.loadPullRequestEnvironments()
            val env = (envResult as? CoreValueResult.Success)?.value?.firstOrNull { it.id == target.environmentId }
            val detailResult = coreClient.loadPullRequestDetail(target.ref)
            val detail = (detailResult as? CoreValueResult.Success)?.value
            _uiState.update { state ->
                state.copy(
                    environment = env ?: state.environment,
                    detail = detail ?: state.detail,
                )
            }
            refreshActivityInternal()
        }
    }

    fun refreshActivity() {
        scope.launch(dispatcher) {
            refreshActivityInternal()
        }
    }

    // Reads are numbered; only the newest one applies (a reply's re-read must not lose to an older read).
    private val activityReads = AtomicLong(0)

    private suspend fun refreshActivityInternal() {
        val read = activityReads.incrementAndGet()
        _uiState.update { it.copy(activityLoading = true) }
        val result = coreClient.loadPullRequestActivity(target.ref)
        if (read != activityReads.get()) return
        when (result) {
            is CoreValueResult.Success -> {
                applyActivity(result.value)
            }
            is CoreValueResult.Failure -> {
                _uiState.update { state ->
                    if (result.isUnavailable) {
                        state.copy(
                            activityLoading = false,
                            activityUnavailable = "Activity isn't available on this host.",
                            activityError = null,
                        )
                    } else {
                        state.copy(
                            activityLoading = false,
                            activityUnavailable = null,
                            activityError = result.message,
                        )
                    }
                }
            }
        }
    }

    private fun applyActivity(activity: PullRequestActivity) {
        val thread = activity.conversationThreads.firstOrNull { it.id == discussionId }
        val merged = mergeComments(extraComments, thread?.comments.orEmpty())
        val nextCursor = if (cursorOverrideSet) cursorOverride else thread?.nextCommentsCursor
        _uiState.update { state ->
            state.copy(
                activityLoading = false,
                thread = thread,
                comments = merged,
                nextCursor = nextCursor,
                activityUnavailable = null,
                activityError = null,
                pendingReactions = pruneSyncedOverlays(state.pendingReactions, merged),
            )
        }
    }

    private fun mergeComments(
        extra: List<PullRequestThreadComment>,
        base: List<PullRequestThreadComment>,
    ): List<PullRequestThreadComment> {
        val byId = LinkedHashMap<String, PullRequestThreadComment>()
        extra.forEach { byId[it.id] = it }
        base.forEach { byId[it.id] = it }
        return byId.values.sortedBy { PullRequestTime.epochMillis(it.createdAt) }
    }

    fun updateReplyBody(text: String) {
        _uiState.update { it.copy(replyBody = text.take(65536)) }
        UnsentText[replyKey] = _uiState.value.replyBody
    }

    fun markExtraEditedIfNeeded(commentId: String) {
        if (extraComments.any { it.id == commentId }) {
            extraEdited = true
        }
    }

    /** RN PullRequestDiscussionScreen.tsx:90-98: drop paged extra replies if one was edited. */
    fun onReturnFromEdit() {
        if (extraEdited) {
            extraEdited = false
            extraComments = emptyList()
            cursorOverrideSet = false
            cursorOverride = null
        }
        refreshActivity()
    }

    fun postReply() {
        val state = _uiState.value
        val thread = state.thread ?: return
        val submitted = state.replyBody
        if (!state.permissions.canReply || submitted.isBlank()) return
        runOperation {
            UnsentText[replyKey] = ""
            val result = coreClient.replyToPullRequestThread(target.ref, thread.id, submitted)
            if (result is CoreValueResult.Success) {
                _uiState.update { current ->
                    current.copy(
                        replyBody = if (current.replyBody == submitted) "" else current.replyBody,
                        notice = "Reply posted.",
                    )
                }
                PullRequestRefreshSignals.changed(target)
                refreshActivityInternal()
            }
            if (result is CoreValueResult.Failure) UnsentText.giveBack(replyKey, submitted)
            result
        }
    }

    fun toggleResolved() {
        val state = _uiState.value
        val thread = state.thread ?: return
        if (!state.permissions.canResolve) return
        runOperation {
            val result = coreClient.setPullRequestThreadResolution(
                ref = target.ref,
                threadId = thread.id,
                resolved = !thread.isResolved,
            )
            if (result is CoreValueResult.Success) {
                PullRequestRefreshSignals.changed(target)
                refreshActivityInternal()
            }
            result
        }
    }

    fun loadMoreReplies() {
        val state = _uiState.value
        val thread = state.thread ?: return
        val cursor = state.nextCursor ?: return
        runOperation {
            val result = coreClient.loadPullRequestThreadComments(target.ref, thread.id, cursor)
            if (result is CoreValueResult.Success) {
                extraComments = extraComments + result.value.comments
                cursorOverrideSet = true
                cursorOverride = result.value.nextCursor
                val merged = mergeComments(extraComments, _uiState.value.thread?.comments.orEmpty())
                _uiState.update { current ->
                    current.copy(
                        comments = merged,
                        nextCursor = result.value.nextCursor,
                    )
                }
            }
            result
        }
    }

    fun displayedReactions(commentId: String, base: List<PullRequestReaction>): List<PullRequestReaction> {
        val overlay = _uiState.value.pendingReactions[commentId] ?: return base
        val signature = pullRequestReactionsSignature(base)
        if (overlay.signature != signature) return base
        return applyPendingPullRequestReactions(base, overlay.values)
    }

    fun toggleReaction(commentId: String, content: PullRequestReactionContent, reacted: Boolean) {
        val base = _uiState.value.comments.firstOrNull { it.id == commentId }?.reactions.orEmpty()
        val signature = pullRequestReactionsSignature(base)
        val entry = PendingPullRequestReaction(reacted)

        _uiState.update { state ->
            val existing = state.pendingReactions[commentId]
            val currentMap = if (existing != null && existing.signature == signature) existing.values else emptyMap()
            val updated = PendingReactionOverlay(signature, currentMap + (content to entry))
            state.copy(pendingReactions = state.pendingReactions + (commentId to updated))
        }

        scope.launch(dispatcher) {
            val result = coreClient.setPullRequestReaction(
                PullRequestReactionInput(
                    ref = target.ref,
                    content = content,
                    reacted = reacted,
                    subjectId = commentId,
                ),
            )
            when (result) {
                is CoreValueResult.Success -> refreshActivityInternal()
                is CoreValueResult.Failure -> {
                    _uiState.update { state ->
                        val current = state.pendingReactions[commentId]
                        val nextMap = if (current != null && current.values[content] === entry) {
                            val remaining = current.values - content
                            if (remaining.isEmpty()) {
                                state.pendingReactions - commentId
                            } else {
                                state.pendingReactions + (commentId to current.copy(values = remaining))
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

    fun dismissReactionError() {
        _uiState.update { it.copy(reactionErrorTitle = null, reactionErrorDetail = null) }
    }

    private fun runOperation(block: suspend () -> CoreValueResult<*>) {
        if (operationInFlight) return
        operationInFlight = true
        _uiState.update { it.copy(busy = true, error = null, notice = null) }
        scope.launch(dispatcher) {
            try {
                when (val result = block()) {
                    is CoreValueResult.Success -> Unit
                    is CoreValueResult.Failure -> {
                        val message = result.message.ifBlank { "The provider could not complete this action." }
                        _uiState.update { it.copy(error = message) }
                    }
                }
            } finally {
                operationInFlight = false
                _uiState.update { it.copy(busy = false) }
            }
        }
    }

    private fun pruneSyncedOverlays(
        overlays: Map<String, PendingReactionOverlay>,
        comments: List<PullRequestThreadComment>,
    ): Map<String, PendingReactionOverlay> {
        if (overlays.isEmpty()) return overlays
        return overlays.filter { (commentId, overlay) ->
            val reactions = comments.firstOrNull { it.id == commentId }?.reactions.orEmpty()
            overlay.signature == pullRequestReactionsSignature(reactions)
        }
    }
}
