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
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ApprovalPresentation
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedActivityOutcome
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient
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
    val inlineDiffByItemId: Map<String, FileChangeInlineDiffState> = emptyMap(),
    val lazyDetailByItemId: Map<String, TurnItemLazyDetailState> = emptyMap(),
    val deferredTurnItemsByRunId: Map<String, List<ThreadFeedItem>> = emptyMap(),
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
    private val inlineDiffCache = FileChangeInlineDiffCache()
    private val inlineDiffInFlightLock = Any()
    private val inlineDiffInFlight = HashSet<String>()
    private val lazyDetailInFlightLock = Any()
    private val lazyDetailInFlight = HashSet<String>()
    private val deferredWorkInFlightLock = Any()
    private val deferredWorkInFlight = HashSet<String>()
    private val controlCoordinator = ThreadControlCoordinator(
        threadKey = threadId,
        environmentId = HostScopedThreadId.parse(threadId).environmentId,
        coreClient = coreClient,
        scope = scope,
        onFeedback = { message -> bump { it.copy(errorMessage = message) } },
    )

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
        val mergedSnapshot = DeferredWorkPageHelper.mergeDeferredTurnItemsIntoSnapshot(
            snapshot = capSnapshotHistory(snapshot),
            deferredByRunId = state.deferredTurnItemsByRunId,
        )
        val resolvedSource = ThreadFeedSourceResolver.resolve(mergedSnapshot)
        val source = if (resolvedSource.entries.size > MAX_THREAD_HISTORY_ITEMS) {
            resolvedSource.copy(entries = resolvedSource.entries.takeLast(MAX_THREAD_HISTORY_ITEMS))
        } else {
            resolvedSource
        }
        feedState.observeLatestRun(source.latestRun)
        val rows = attachLazyTurnItemDetails(
            attachInlineDiffStates(feedState.rows(source), state.inlineDiffByItemId),
            state.lazyDetailByItemId,
        )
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
        val wasExpanded = fold?.expanded == true
        val hasDeferredError = DeferredFoldStatusStore.errorFor(runId) != null
        if (wasExpanded && hasDeferredError && fold?.fold?.deferredWork == true) {
            loadDeferredTurnWork(runId)
            return
        }
        feedState.toggleRunFold(runId)
        bump()
        if (fold != null && !wasExpanded && fold.fold.deferredWork) loadDeferredTurnWork(runId)
    }

    fun toggleWorkGroup(groupId: String) = bump { feedState.toggleWorkGroup(groupId); it }

    fun toggleWorkRow(rowId: String, standInGroupId: String?) {
        val targetRow = uiState.value.rows
            .filterIsInstance<ThreadFeedRow.WorkRow>()
            .firstOrNull { it.activity.id == rowId }
        bump {
            feedState.toggleWorkRow(rowId, standInGroupId)
            it
        }
        val activity = targetRow?.activity ?: return
        if (!feedState.isWorkRowExpanded(rowId)) return
        if (needsLazyInlineDiffFetch(activity)) {
            ensureFileChangeInlineDiffLoaded(activity, forceRefresh = false)
        } else if (needsLazyTurnItemDetailFetch(activity)) {
            ensureTurnItemDetailLoaded(activity, forceRefresh = false)
        }
    }

    fun retryTurnItemDetail(rowId: String) {
        val activity = uiState.value.rows
            .filterIsInstance<ThreadFeedRow.WorkRow>()
            .firstOrNull { it.activity.id == rowId }
            ?.activity
            ?: return
        if (needsLazyTurnItemDetailFetch(activity)) {
            ensureTurnItemDetailLoaded(activity, forceRefresh = true)
        }
    }

    fun retryFileChangeDiff(rowId: String) {
        val activity = uiState.value.rows
            .filterIsInstance<ThreadFeedRow.WorkRow>()
            .firstOrNull { it.activity.id == rowId }
            ?.activity
            ?: return
        if (needsLazyInlineDiffFetch(activity)) {
            ensureFileChangeInlineDiffLoaded(activity, forceRefresh = true)
        }
    }

    private fun needsLazyInlineDiffFetch(activity: ThreadFeedActivity): Boolean =
        activity.kind == ThreadFeedItemKind.FILE_CHANGE &&
            activity.outcome != ThreadFeedActivityOutcome.FAILURE &&
            activity.patchOmitted &&
            activity.inlineDiff.isNullOrBlank()

    private fun needsLazyTurnItemDetailFetch(activity: ThreadFeedActivity): Boolean =
        activity.kind != ThreadFeedItemKind.FILE_CHANGE &&
            TurnItemRichMetadataStore.needsLazyFetch(activity.resolvedTurnItemId)

    private fun attachLazyTurnItemDetails(
        rows: List<ThreadFeedRow>,
        byItemId: Map<String, TurnItemLazyDetailState>,
    ): List<ThreadFeedRow> {
        if (byItemId.isEmpty()) return rows
        var changed = false
        val enriched = rows.map { row ->
            if (row !is ThreadFeedRow.WorkRow || !row.expanded) return@map row
            if (row.activity.kind == ThreadFeedItemKind.FILE_CHANGE) return@map row
            val itemId = row.activity.resolvedTurnItemId
            val detailState = byItemId[itemId] ?: TurnItemLazyDetailStore.get(itemId) ?: return@map row
            val updatedActivity = when (detailState) {
                TurnItemLazyDetailState.Loading -> row.activity.copy(
                    detail = row.activity.detail?.takeIf { it.isNotBlank() } ?: "Loading output…",
                )
                is TurnItemLazyDetailState.Loaded -> row.activity.copy(
                    callText = detailState.callText ?: row.activity.callText,
                    detail = detailState.outputText ?: row.activity.detail,
                    exitCode = detailState.exitCode ?: row.activity.exitCode,
                )
                is TurnItemLazyDetailState.Empty -> row.activity.copy(
                    detail = row.activity.detail?.takeIf { it.isNotBlank() } ?: detailState.note,
                )
                is TurnItemLazyDetailState.Error -> row.activity.copy(
                    detail = "Couldn't load output: ${detailState.message}",
                )
            }
            changed = true
            row.copy(activity = updatedActivity)
        }
        return if (changed) enriched else rows
    }

    private fun ensureTurnItemDetailLoaded(activity: ThreadFeedActivity, forceRefresh: Boolean) {
        val itemId = activity.resolvedTurnItemId
        if (itemId.isBlank()) return
        if (!forceRefresh) {
            val cached = TurnItemLazyDetailStore.get(itemId)
            if (cached is TurnItemLazyDetailState.Loaded || cached is TurnItemLazyDetailState.Empty) {
                if (local.value.lazyDetailByItemId[itemId] != cached) {
                    bump { it.copy(lazyDetailByItemId = putBoundedLazyState(it.lazyDetailByItemId, itemId, cached)) }
                }
                return
            }
        } else {
            TurnItemLazyDetailStore.remove(itemId)
        }
        val acquired = synchronized(lazyDetailInFlightLock) { lazyDetailInFlight.add(itemId) }
        if (!acquired) return
        TurnItemLazyDetailStore.put(itemId, TurnItemLazyDetailState.Loading)
        bump { it.copy(lazyDetailByItemId = putBoundedLazyState(it.lazyDetailByItemId, itemId, TurnItemLazyDetailState.Loading)) }
        controlCoordinator.fetchTurnItem(
            itemId = itemId,
            runId = activity.runId,
            onError = { message ->
                val err = TurnItemLazyDetailState.Error(message.ifBlank { "Could not load output." })
                TurnItemLazyDetailStore.put(itemId, err)
                bump { it.copy(lazyDetailByItemId = putBoundedLazyState(it.lazyDetailByItemId, itemId, err)) }
            },
            onFinally = {
                synchronized(lazyDetailInFlightLock) { lazyDetailInFlight.remove(itemId) }
            },
            onLoaded = { payload ->
                val parsed = TurnItemLazyDetailExtractor.extractFromTurnItemResponse(payload)
                TurnItemLazyDetailStore.put(itemId, parsed)
                bump { it.copy(lazyDetailByItemId = putBoundedLazyState(it.lazyDetailByItemId, itemId, parsed)) }
            },
        )
    }

    private fun loadDeferredTurnWork(runId: String) {
        val snapshot = coreClient.observeThread(threadId).value
        val range = DeferredWorkPageHelper.resolveRangeForRun(snapshot, runId)
        val rpc = coreClient as? LiveViewHostRpc
        if (range == null || rpc == null) {
            // Legacy/preview snapshots without seq bounds or LiveViewHostRpc fall back to older history paging.
            loadOlderHistory()
            return
        }
        val acquired = synchronized(deferredWorkInFlightLock) { deferredWorkInFlight.add(runId) }
        if (!acquired) return
        DeferredFoldStatusStore.setLoading(runId, true)
        bump()
        val scoped = HostScopedThreadId.parse(threadId)
        val (transportEnv, machineRef) = DeferredWorkPageHelper.resolveTransportAndMachine(
            coreClient,
            scoped.environmentId.ifBlank { null },
        )
        scope.launch {
            try {
                val collected = ArrayList<ThreadFeedItem>()
                var cursorBefore = if (range.toSeq < MAX_SAFE_WIRE_INTEGER) range.toSeq + 1L else MAX_SAFE_WIRE_INTEGER
                var pages = 0
                var failedMessage: String? = null
                while (pages < DEFERRED_WORK_MAX_PAGES && cursorBefore > range.fromSeq) {
                    val remaining = (cursorBefore - range.fromSeq).coerceIn(1L, DEFERRED_WORK_PAGE_LIMIT.toLong()).toInt()
                    val params = JSONObject().apply {
                        put("threadId", scoped.threadId)
                        put("before", cursorBefore)
                        put("limit", remaining)
                        machineRef?.let { put("machine", it) }
                    }
                    when (val res = rpc.performLiveViewRpc(transportEnv, "read_page", params, null)) {
                        is CoreValueResult.Failure -> {
                            failedMessage = res.message.ifBlank { "Couldn't load work." }
                            break
                        }
                        is CoreValueResult.Success -> {
                            val page = LiveGoatCoreClientFeedParser.parseThreadPage(res.value)
                            for (item in page.items.asReversed()) {
                                val s = item.seq
                                if (item.runId == runId || (s != null && s in range.fromSeq..range.toSeq)) {
                                    collected.add(item)
                                }
                            }
                            val oldest = page.oldestSeq ?: page.minSeq.takeIf { it > 0L }
                            if (oldest == null || oldest >= cursorBefore || oldest <= range.fromSeq || !page.hasMore) break
                            cursorBefore = oldest
                        }
                    }
                    pages += 1
                }
                if (failedMessage != null && collected.isEmpty()) {
                    DeferredFoldStatusStore.setError(runId, failedMessage)
                    bump()
                } else {
                    DeferredFoldStatusStore.setError(runId, null)
                    val ordered = collected
                        .distinctBy { it.id }
                        .sortedWith(
                            compareBy<ThreadFeedItem> { it.seq ?: Long.MAX_VALUE }
                                .thenBy { it.createdAtEpochMs ?: Long.MAX_VALUE },
                        )
                    bump { state ->
                        val next = LinkedHashMap(state.deferredTurnItemsByRunId)
                        next[runId] = ordered
                        state.copy(deferredTurnItemsByRunId = next)
                    }
                }
            } catch (cancelled: CancellationException) {
                DeferredFoldStatusStore.setLoading(runId, false)
                throw cancelled
            } catch (_: Throwable) {
                DeferredFoldStatusStore.setError(runId, "Couldn't load work. Tap to retry.")
                bump()
            } finally {
                synchronized(deferredWorkInFlightLock) { deferredWorkInFlight.remove(runId) }
            }
        }
    }

    private fun putBoundedLazyState(
        current: Map<String, TurnItemLazyDetailState>,
        itemId: String,
        state: TurnItemLazyDetailState,
    ): Map<String, TurnItemLazyDetailState> {
        val next = LinkedHashMap<String, TurnItemLazyDetailState>(current.size + 1)
        next.putAll(current)
        next.remove(itemId)
        next[itemId] = state
        while (next.size > MAX_INLINE_DIFF_UI_ENTRIES) {
            val eldest = next.keys.firstOrNull() ?: break
            next.remove(eldest)
        }
        return next
    }

    private fun attachInlineDiffStates(
        rows: List<ThreadFeedRow>,
        byItemId: Map<String, FileChangeInlineDiffState>,
    ): List<ThreadFeedRow> {
        var changed = false
        val enriched = rows.map { row ->
            if (row !is ThreadFeedRow.WorkRow || !row.expanded) return@map row
            val activity = row.activity
            if (activity.kind != ThreadFeedItemKind.FILE_CHANGE || activity.outcome == ThreadFeedActivityOutcome.FAILURE) {
                return@map row
            }
            val diffState = resolveInlineDiffStateForExpandedActivity(activity, byItemId) ?: return@map row
            changed = true
            row.copy(inlineDiffState = diffState)
        }
        return if (changed) enriched else rows
    }

    private fun resolveInlineDiffStateForExpandedActivity(
        activity: ThreadFeedActivity,
        byItemId: Map<String, FileChangeInlineDiffState>,
    ): FileChangeInlineDiffState? {
        val inline = activity.inlineDiff?.takeIf { it.isNotBlank() }
        if (inline != null) {
            val cacheKey = "inline:${activity.resolvedTurnItemId}:${inline.length}:${inline.hashCode()}"
            return inlineDiffCache.get(cacheKey) ?: FileChangeInlineDiffExtractor.buildLoadedState(
                rawPatch = inline,
                targetPaths = activity.changedFiles.ifEmpty { listOf(activity.label) },
                fallbackDisplayPath = activity.label,
            ).also { inlineDiffCache.put(cacheKey, it) }
        }
        if (!activity.patchOmitted) return null
        val itemId = activity.resolvedTurnItemId
        return byItemId[itemId] ?: inlineDiffCache.get(itemId)
    }

    private fun ensureFileChangeInlineDiffLoaded(
        activity: ThreadFeedActivity,
        forceRefresh: Boolean,
    ) {
        val itemId = activity.resolvedTurnItemId
        if (itemId.isBlank()) return
        if (!forceRefresh) {
            val cached = inlineDiffCache.get(itemId)
            if (cached != null) {
                if (local.value.inlineDiffByItemId[itemId] != cached) {
                    bump { it.copy(inlineDiffByItemId = putBoundedDiffState(it.inlineDiffByItemId, itemId, cached)) }
                }
                return
            }
        } else {
            inlineDiffCache.remove(itemId)
        }
        val acquired = synchronized(inlineDiffInFlightLock) { inlineDiffInFlight.add(itemId) }
        if (!acquired) return

        val ops = resolveThreadControlOperationsClient(coreClient)
        if (ops == null) {
            synchronized(inlineDiffInFlightLock) { inlineDiffInFlight.remove(itemId) }
            bump {
                it.copy(
                    inlineDiffByItemId = putBoundedDiffState(
                        it.inlineDiffByItemId,
                        itemId,
                        FileChangeInlineDiffState.Error("Diff lookup unavailable."),
                    ),
                )
            }
            return
        }

        bump {
            it.copy(
                inlineDiffByItemId = putBoundedDiffState(
                    it.inlineDiffByItemId,
                    itemId,
                    FileChangeInlineDiffState.Loading,
                ),
            )
        }
        val targetPaths = activity.changedFiles.ifEmpty { listOf(activity.label) }
        scope.launch {
            try {
                val nextState = when (val res = ops.getTurnItem(threadId, itemId, activity.runId)) {
                    is CoreValueResult.Success -> FileChangeInlineDiffExtractor.extractFromTurnItemResponse(
                        root = res.value,
                        targetPaths = targetPaths,
                        fallbackDisplayPath = activity.label,
                    ).also { inlineDiffCache.put(itemId, it) }
                    is CoreValueResult.Failure -> FileChangeInlineDiffState.Error(
                        res.message.ifBlank { "Could not load diff." },
                    )
                }
                bump { it.copy(inlineDiffByItemId = putBoundedDiffState(it.inlineDiffByItemId, itemId, nextState)) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "Error"
                bump {
                    it.copy(
                        inlineDiffByItemId = putBoundedDiffState(
                            it.inlineDiffByItemId,
                            itemId,
                            FileChangeInlineDiffState.Error("Could not load diff ($category)."),
                        ),
                    )
                }
            } finally {
                synchronized(inlineDiffInFlightLock) { inlineDiffInFlight.remove(itemId) }
            }
        }
    }

    private fun putBoundedDiffState(
        current: Map<String, FileChangeInlineDiffState>,
        itemId: String,
        state: FileChangeInlineDiffState,
    ): Map<String, FileChangeInlineDiffState> {
        val next = LinkedHashMap<String, FileChangeInlineDiffState>(current.size + 1)
        next.putAll(current)
        next.remove(itemId)
        next[itemId] = state
        while (next.size > MAX_INLINE_DIFF_UI_ENTRIES) {
            val eldest = next.keys.firstOrNull() ?: break
            next.remove(eldest)
        }
        return next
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
private const val MAX_INLINE_DIFF_UI_ENTRIES: Int = 128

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
