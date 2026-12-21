package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.threads.ApprovalPresentation
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.features.threads.openQuestions
import si.goat.mobile.features.threads.openApprovals
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.attach.ComposerAttachText
import si.goat.mobile.features.threads.attach.providerAttachmentLimitError

/** What the feed and the pending cards draw (RN `ThreadFeed.tsx`, `ThreadDetailScreen.tsx:1785-1860`). */
data class ThreadFeedUiState(
    val rows: List<ThreadFeedRow> = emptyList(),
    val hasMoreHistory: Boolean = false,
    val presentation: ThreadContentPresentation = ThreadContentPresentation.Loading,
    val canOperateThread: Boolean = true,
    val approval: PendingApproval? = null,
    val approvalPresentation: ApprovalPresentation? = null,
    val approvalIndex: Int = 0,
    val approvalCount: Int = 0,
    val approvalClosed: Boolean = false,
    val question: PendingUserInput? = null,
    val questionIndex: Int = 0,
    val questionCount: Int = 0,
    val questionCollapsed: Boolean = false,
    val questionAnswers: Map<String, List<String>>? = null,
    val respondingRequestId: String? = null,
    val draftRevision: Long = 0,
    val errorMessage: String? = null,
)

private data class FeedLocalState(
    val revision: Long = 0,
    val approvalIndex: Int = 0,
    val questionIndex: Int = 0,
    /** The last collapse toggle; it applies only to the request it was made on (`ThreadDetailScreen.tsx:939-991`). */
    val collapsedQuestionId: String? = null,
    val respondingRequestId: String? = null,
    /** First reply wins (`PendingApprovalCard.tsx:161-170`): requests the machine said are no longer open. */
    val closedRequestIds: Set<String> = emptySet(),
    val errorMessage: String? = null,
)

/**
 * Feed and pending-request state for one thread screen. Fold and row disclosure lives as long as the screen
 * (RN `ThreadFeed.tsx:226-232`); rows are recomputed per snapshot or disclosure change, never per streamed token
 * (tokens flow through `observeStreamingDelta` into the streaming reply's leaf).
 */
class ThreadFeedController(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val resolveComposerText: (ComposerAttachText) -> String = { "Attachment limit exceeded." },
) {
    val feedState = ThreadFeedState()
    private val requests = ThreadPendingRequestsState()
    private val local = MutableStateFlow(FeedLocalState())
    private val olderHistoryInFlight = java.util.concurrent.atomic.AtomicBoolean(false)

    private val connectionStateFlow = coreClient.workspace
        .map { it.connectionState }
        .distinctUntilChanged()

    val uiState: StateFlow<ThreadFeedUiState> = combine(
        coreClient.observeThread(threadId),
        connectionStateFlow,
        local,
    ) { snapshot, connectionState, state ->
        project(snapshot, connectionState, state)
    }.stateIn(scope, SharingStarted.Eagerly, ThreadFeedUiState())

    private fun project(
        snapshot: ThreadDetailSnapshot?,
        connection: CoreConnectionState,
        state: FeedLocalState,
    ): ThreadFeedUiState {
        val presentation = projectThreadContentPresentation(
            hasDetail = snapshot != null,
            detailError = null,
            detailDeleted = false,
            connectionState = connection.toThreadConnectionPhase(),
        )
        if (snapshot == null) return ThreadFeedUiState(presentation = presentation, errorMessage = state.errorMessage)
        val atHistoryCap = isSnapshotAtHistoryCap(snapshot)
        val boundedSnapshot = capSnapshotHistory(snapshot)
        val resolvedSource = ThreadFeedSourceResolver.resolve(boundedSnapshot)
        val source = if (resolvedSource.entries.size > MAX_THREAD_HISTORY_ITEMS) {
            resolvedSource.copy(entries = resolvedSource.entries.takeLast(MAX_THREAD_HISTORY_ITEMS))
        } else {
            resolvedSource
        }
        feedState.observeLatestRun(source.latestRun)
        val rows = feedState.rows(source)
        val approvals = snapshot.openApprovals()
        val approvalIndex = state.approvalIndex.coerceIn(0, (approvals.size - 1).coerceAtLeast(0))
        val approval = approvals.getOrNull(approvalIndex)
        val questions = snapshot.openQuestions()
        val questionIndex = state.questionIndex.coerceIn(0, (questions.size - 1).coerceAtLeast(0))
        val question = questions.getOrNull(questionIndex)
        return ThreadFeedUiState(
            rows = rows,
            hasMoreHistory = snapshot.hasMoreHistory && !atHistoryCap,
            presentation = presentation,
            canOperateThread = snapshot.canOperateThread,
            approval = approval,
            approvalPresentation = approval?.let(::resolveApprovalPresentation),
            approvalIndex = approvalIndex,
            approvalCount = approvals.size,
            approvalClosed = approval != null && approval.requestId in state.closedRequestIds,
            question = question,
            questionIndex = questionIndex,
            questionCount = questions.size,
            questionCollapsed = question != null && state.collapsedQuestionId == question.requestId,
            questionAnswers = question?.let(requests::answersOrNull),
            respondingRequestId = state.respondingRequestId,
            draftRevision = state.revision,
            errorMessage = state.errorMessage,
        )
    }

    private fun bump(change: (FeedLocalState) -> FeedLocalState = { it }) =
        local.update { change(it).copy(revision = it.revision + 1) }

    fun toggleRunFold(runId: String) {
        val fold = uiState.value.rows.filterIsInstance<ThreadFeedRow.RunFold>().find { it.fold.runId == runId }
        feedState.toggleRunFold(runId)
        bump()
        if (fold != null && !fold.expanded && fold.fold.deferredWork) loadOlderHistory()
    }

    fun toggleWorkGroup(groupId: String) = bump { feedState.toggleWorkGroup(groupId); it }

    fun toggleWorkRow(rowId: String, standInGroupId: String?) = bump {
        feedState.toggleWorkRow(rowId, standInGroupId)
        it
    }

    fun selectedValues(requestId: String, questionId: String): List<String> =
        requests.selectedValues(requestId, questionId)

    fun customAnswer(requestId: String, questionId: String, initialAnswer: String? = null): String =
        requests.customAnswer(requestId, questionId, initialAnswer)

    /** An option tap only edits the draft (RN `use-selected-thread-requests.ts:300-314`). */
    fun selectUserInputOption(requestId: String, question: UserInputQuestion, value: String) = bump {
        requests.selectUserInputOption(requestId, question, value)
        it
    }

    fun changeUserInputCustomAnswer(requestId: String, questionId: String, text: String) = bump {
        requests.changeUserInputCustomAnswer(requestId, questionId, text)
        it
    }

    fun questionAttachments(requestId: String, questionId: String): List<ComposerAttachment> = requests.attachments(requestId, questionId)

    fun otherQuestionAttachmentCount(requestId: String, questionId: String): Int {
        val request = coreClient.observeThread(threadId).value?.openQuestions()?.firstOrNull { it.requestId == requestId } ?: return 0
        return requests.attachmentsFor(request).filterKeys { it != questionId }.values.sumOf { it.size }
    }

    fun addQuestionAttachments(requestId: String, questionId: String, added: List<ComposerAttachment>): Int {
        val snapshot = coreClient.observeThread(threadId).value ?: return added.size
        val request = snapshot.openQuestions().firstOrNull { it.requestId == requestId } ?: return added.size
        if (!snapshot.canOperateThread || request.responseCapability != si.goat.mobile.features.threads.RequestResponseCapability.LIVE) return added.size
        val rejected = requests.addAttachments(request, questionId, added)
        bump()
        return rejected
    }

    fun removeQuestionAttachment(requestId: String, questionId: String, attachmentId: String) = bump {
        requests.removeAttachment(requestId, questionId, attachmentId)
        it
    }

    fun selectApproval(offset: Int) = bump { it.copy(approvalIndex = (it.approvalIndex + offset).coerceAtLeast(0)) }

    fun selectQuestion(offset: Int) = bump { it.copy(questionIndex = (it.questionIndex + offset).coerceAtLeast(0)) }

    fun toggleQuestionCollapsed() = bump { state ->
        val current = uiState.value.question?.requestId ?: return@bump state
        state.copy(collapsedQuestionId = if (state.collapsedQuestionId == current) null else current)
    }

    fun dismissError() = bump { it.copy(errorMessage = null) }

    /** Sends one decision for a request still pending; a "no longer open" refusal closes the card. */
    fun respondToApproval(requestId: String, decision: ProviderApprovalDecision) {
        val ui = uiState.value
        if (ui.approval?.requestId != requestId) return
        val snapshot = coreClient.observeThread(threadId).value ?: return
        val approval = snapshot.openApprovals().firstOrNull { it.requestId == requestId } ?: return
        if (approval != ui.approval || resolveApprovalPresentation(approval).options.none { it.decision == decision }) return
        if (!canRespondToApproval(approval, snapshot.canOperateThread, local.value.respondingRequestId != null,
                ui.approvalClosed, setOf(requestId))) return
        respond(requestId) { coreClient.respondToApproval(threadId, requestId, decision) }
    }

    /** "Submit answers" sends every answered question at once (RN `PendingUserInputCard.tsx:230-236`). */
    fun submitUserInput() {
        val ui = uiState.value
        val selectedId = ui.question?.requestId ?: return
        val snapshot = coreClient.observeThread(threadId).value ?: return
        val request = snapshot.openQuestions().firstOrNull { it.requestId == selectedId } ?: return
        if (request != ui.question) return
        val answers = requests.answersOrNull(request) ?: return
        if (!canRespondToUserInput(request, snapshot.canOperateThread, local.value.respondingRequestId != null, false, setOf(selectedId))) return
        val attachments = requests.attachmentsFor(request)
        val error = providerAttachmentLimitError(attachments.values.flatten())
        if (error != null) { bump { it.copy(errorMessage = resolveComposerText(error)) }; return }
        val version = requests.version(request.requestId)
        respond(request.requestId, onAccepted = { requests.clearIfUnchanged(request.requestId, version) }) {
            if (attachments.isEmpty()) coreClient.submitUserInput(threadId, request.requestId, answers)
            else coreClient.submitUserInputWithAttachments(threadId, request.requestId, answers, attachments)
        }
    }

    /** "Dismiss without answering", only for dismissible requests (RN `PendingUserInputCard.tsx:237-244`). */
    fun dismissUserInput() {
        val ui = uiState.value
        val selectedId = ui.question?.requestId ?: return
        val snapshot = coreClient.observeThread(threadId).value ?: return
        val request = snapshot.openQuestions().firstOrNull { it.requestId == selectedId && it.dismissible } ?: return
        if (!snapshot.canOperateThread || local.value.respondingRequestId != null) return
        val version = requests.version(request.requestId)
        respond(request.requestId, onAccepted = { requests.clearIfUnchanged(request.requestId, version) }) { coreClient.dismissUserInput(threadId, request.requestId) }
    }

    fun fork(messageId: String, onForked: (String) -> Unit) {
        scope.launch {
            val (result, newThreadId) = coreClient.forkThreadFromMessage(threadId, messageId)
            if (result == CoreActionResult.Accepted && newThreadId != null) onForked(newThreadId) else report(result)
        }
    }

    fun loadOlderHistory() {
        val current = coreClient.observeThread(threadId).value
        if (current != null && isSnapshotAtHistoryCap(current)) return
        if (!olderHistoryInFlight.compareAndSet(false, true)) return
        scope.launch {
            try {
                report(coreClient.loadOlderThreadHistory(threadId))
            } finally {
                olderHistoryInFlight.set(false)
            }
        }
    }

    private fun respond(requestId: String, onAccepted: () -> Unit = {}, call: suspend () -> CoreActionResult) {
        bump { it.copy(respondingRequestId = requestId, errorMessage = null) }
        val job = scope.launch {
            try {
                val result = try {
                    call()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Throwable) {
                    CoreActionResult.Rejected("Could not send the response (${error::class.simpleName}).")
                }
                if (result == CoreActionResult.Accepted) onAccepted()
                bump { state ->
                    val closed = result is CoreActionResult.Rejected && result.reason == REQUEST_NOT_FOUND_REASON
                    state.copy(
                        respondingRequestId = if (state.respondingRequestId == requestId) null else state.respondingRequestId,
                        closedRequestIds = if (closed) state.closedRequestIds + requestId else state.closedRequestIds,
                        errorMessage = errorText(result).takeUnless { closed },
                    )
                }
            } finally {
                if (local.value.respondingRequestId == requestId) {
                    bump { state ->
                        if (state.respondingRequestId == requestId) state.copy(respondingRequestId = null) else state
                    }
                }
            }
        }
        job.invokeOnCompletion { cause ->
            if (cause != null && local.value.respondingRequestId == requestId) {
                bump { state ->
                    if (state.respondingRequestId == requestId) state.copy(respondingRequestId = null) else state
                }
            }
        }
    }

    private fun report(result: CoreActionResult) {
        errorText(result)?.let { message -> bump { it.copy(errorMessage = message) } }
    }
}

private fun errorText(result: CoreActionResult): String? = when (result) {
    is CoreActionResult.Rejected -> result.message
    is CoreActionResult.Unavailable -> result.reason
    else -> null
}

/**
 * Maximum newest history items/entries retained in the rendered feed window so long coordinator
 * threads and repeated pagination stay bounded for 120Hz scrolling and memory safety.
 */
internal const val MAX_THREAD_HISTORY_ITEMS: Int = 500

private fun isSnapshotAtHistoryCap(snapshot: ThreadDetailSnapshot): Boolean =
    snapshot.items.size >= MAX_THREAD_HISTORY_ITEMS ||
        (snapshot.feed?.entries?.size ?: 0) >= MAX_THREAD_HISTORY_ITEMS

private fun capSnapshotHistory(snapshot: ThreadDetailSnapshot): ThreadDetailSnapshot {
    val feed = snapshot.feed
    var droppedFeedMessageIds: Set<String> = emptySet()
    val cappedFeed = if (feed != null && feed.entries.size > MAX_THREAD_HISTORY_ITEMS) {
        val dropCount = feed.entries.size - MAX_THREAD_HISTORY_ITEMS
        val droppedIds = HashSet<String>()
        for (idx in 0 until dropCount) {
            val entry = feed.entries[idx]
            if (entry is si.goat.mobile.features.threads.ThreadFeedSourceEntry.Message) {
                droppedIds.add(entry.message.item.id)
            }
        }
        droppedFeedMessageIds = droppedIds
        feed.copy(entries = feed.entries.takeLast(MAX_THREAD_HISTORY_ITEMS))
    } else {
        feed
    }
    val filteredItems = if (droppedFeedMessageIds.isNotEmpty()) {
        snapshot.items.filterNot { it.id in droppedFeedMessageIds }
    } else {
        snapshot.items
    }
    val cappedItems = if (filteredItems.size > MAX_THREAD_HISTORY_ITEMS) {
        filteredItems.take(MAX_THREAD_HISTORY_ITEMS)
    } else {
        filteredItems
    }
    return if (cappedItems === snapshot.items && cappedFeed === feed) {
        snapshot
    } else {
        snapshot.copy(items = cappedItems, feed = cappedFeed)
    }
}

/** The host refusal reason for a request already settled elsewhere (RN `threadRequests.ts:43-60`). */
internal const val REQUEST_NOT_FOUND_REASON = "request_not_found"

internal fun CoreConnectionState.toThreadConnectionPhase(): ThreadConnectionPhase = when (this) {
    is CoreConnectionState.Connected -> ThreadConnectionPhase.CONNECTED
    is CoreConnectionState.Connecting -> ThreadConnectionPhase.CONNECTING
    is CoreConnectionState.Reconnecting -> ThreadConnectionPhase.RECONNECTING
    else -> ThreadConnectionPhase.DISCONNECTED
}
