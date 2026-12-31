package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.SettingsToolCallVisibility
import si.goat.mobile.features.threads.ApprovalPresentation
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadWorkspaceStrategy
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient
import si.goat.mobile.features.threads.openQuestions
import si.goat.mobile.features.threads.openApprovals
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.attach.ComposerAttachText
import si.goat.mobile.features.threads.attach.providerAttachmentLimitError

private data class FeedLocalState(
    val revision: Long = 0,
    val approvalIndex: Int = 0,
    val questionIndex: Int = 0,
    val secretIndex: Int = 0,
    val handoffIndex: Int = 0,
    /** The last collapse toggle; it applies only to the request it was made on (`ThreadDetailScreen.tsx:939-991`). */
    val collapsedQuestionId: String? = null,
    val respondingRequestId: String? = null,
    /** First reply wins (`PendingApprovalCard.tsx:161-170`): requests the machine said are no longer open. */
    val closedRequestIds: Set<String> = emptySet(),
    val handoffHumanById: Map<String, ThreadHandoffHumanDetails> = emptyMap(),
    val openedHandoffIds: Set<String> = emptySet(),
    val dismissedUsageLimitKeys: Set<String> = emptySet(),
    val usageSnoozedByRun: Map<String, Boolean> = emptyMap(),
    val errorMessage: String? = null,
    val inlineDiffByItemId: Map<String, FileChangeInlineDiffState> = emptyMap(),
    val lazyDetailByItemId: Map<String, TurnItemLazyDetailState> = emptyMap(),
    val deferredTurnItemsByRunId: Map<String, List<ThreadFeedItem>> = emptyMap(),
    val olderHistory: ThreadOlderHistory = ThreadOlderHistory.IDLE,
    val olderLoads: Int = 0,
)

/**
 * Feed and pending-request state for one thread screen. Fold and row disclosure lives as long as the screen
 * (RN `ThreadFeed.tsx:226-232`); rows are recomputed per snapshot or disclosure change, never per streamed token
 * (tokens flow through `observeStreamingDelta` into the streaming reply's leaf).
 */
class ThreadFeedController(
    internal val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val resolveComposerText: (ComposerAttachText) -> String = { "Attachment limit exceeded." },
    private val projectionDispatcher: CoroutineDispatcher? = null,
) {
    val feedState = ThreadFeedState()
    internal val childApprovals = ThreadChildApprovalsController(threadId, coreClient, scope)
    internal val extras = ThreadFeedExtrasController(threadId, coreClient, scope, dispatch = { method, params -> dispatchLiveRpcAction(method, params) }, onError = ::report)
    internal val workLocally = ThreadWorkLocally(threadId, coreClient, scope, onProblem = ::report)
    private val requestsLock = Any()
    private val forkingRuns: MutableSet<String> = ConcurrentHashMap.newKeySet()
    private val requests = ThreadPendingRequestsState()
    /** Every open hand-off of the thread. The feed state has only the one whose card shows. */
    internal val openHandoffs = MutableStateFlow<List<ThreadPendingHandoffRequest>>(emptyList())
    private val local = MutableStateFlow(FeedLocalState())
    private val hasLiveInboxClient: Boolean = coreClient is InboxQueueClient
    private val worktreeLock = Any()
    private var preparingStartedAtMs: Long? = null
    private var heldWorktreeSetup: WorktreeSetupSnapshot? = null
    private val inlineDiffLoader = inlineDiffLoaderOf(threadId)
    /** Rows a fork inherited read their details from the thread they ran in. */
    private val sourceDiffLoaders = java.util.concurrent.ConcurrentHashMap<String, FileChangeInlineDiffLoader>()
    private val sourceDetailLoaders = java.util.concurrent.ConcurrentHashMap<String, ThreadFeedLazyDetailLoader>()

    private fun inlineDiffLoaderOf(threadId: String) = FileChangeInlineDiffLoader(
        threadId = threadId,
        coreClient = coreClient,
        scope = scope,
        currentStates = { local.value.inlineDiffByItemId },
        updateStates = { transform -> bump { it.copy(inlineDiffByItemId = transform(it.inlineDiffByItemId)) } },
    )
    private val lazyDetailLoader = lazyDetailLoaderOf(threadId)

    private fun diffLoaderFor(activity: ThreadFeedActivity): FileChangeInlineDiffLoader {
        val key = extras.threadKeyOfItem(activity.resolvedTurnItemId)
        return if (key == threadId) inlineDiffLoader else sourceDiffLoaders.getOrPut(key) { inlineDiffLoaderOf(key) }
    }

    private fun detailLoaderFor(activity: ThreadFeedActivity): ThreadFeedLazyDetailLoader {
        val key = extras.threadKeyOfItem(activity.resolvedTurnItemId)
        return if (key == threadId) lazyDetailLoader else sourceDetailLoaders.getOrPut(key) { lazyDetailLoaderOf(key) }
    }

    private fun lazyDetailLoaderOf(threadId: String) = ThreadFeedLazyDetailLoader(
        threadId = threadId,
        coreClient = coreClient,
        scope = scope,
        controlCoordinator = ThreadControlCoordinator(threadId, HostScopedThreadId.parse(threadId).environmentId, coreClient, scope) { message ->
            bump { it.copy(errorMessage = message) }
        },
        currentLazyStates = { local.value.lazyDetailByItemId },
        updateLazyStates = { transform -> bump { it.copy(lazyDetailByItemId = transform(it.lazyDetailByItemId)) } },
        onDeferredTurnItemsLoaded = { runId, items ->
            bump { state ->
                val next = LinkedHashMap(state.deferredTurnItemsByRunId)
                next[runId] = items
                state.copy(deferredTurnItemsByRunId = next)
            }
        },
        onFallbackLoadOlderHistory = { loadOlderHistory() },
        onBump = { bump() },
    )

    private val environmentId = HostScopedThreadId.parse(threadId).environmentId
    private val threadFlow = coreClient.observeThread(threadId)

    private val inboxQueueFlow: StateFlow<InboxQueueSnapshot> =
        (coreClient as? InboxQueueClient)?.inboxQueue ?: MutableStateFlow(InboxQueueSnapshot())
    internal val listedRequests = ThreadListedRequests(threadId, coreClient as? InboxQueueClient, inboxQueueFlow, scope)

    val uiState: StateFlow<ThreadFeedUiState> = combine(
        threadFlow,
        threadOpenSignals(threadId, threadFlow, coreClient.workspace, observeSlowLink(coreClient, environmentId)),
        inboxQueueFlow,
        local,
        combine(
            ThreadPreferencesStore.of(coreClient).preferences, ThreadLogFactsStore.version, extras.changes, ThreadWorktreePreparations.observe(threadId),
        ) { saved, _, _, _ -> saved.toolCalls },
    ) { snapshot, signals, inboxSnap, state, toolCalls ->
        project(snapshot, signals, inboxSnap, state, toolCalls)
    }.let { if (projectionDispatcher != null) it.flowOn(projectionDispatcher) else it }
        .stateIn(scope, SharingStarted.Eagerly, ThreadFeedUiState())

    private val olderHistory = ThreadOlderHistoryLoading(threadId, coreClient, scope, threadFlow, extras, uiState) { state, isOver ->
        bump { it.copy(olderHistory = state, olderLoads = if (isOver) it.olderLoads + 1 else it.olderLoads) }
    }

    init {
        // What failed without a connection starts again with it.
        scope.launch {
            uiState.map { it.isOffline }.distinctUntilChanged().collect { isOffline ->
                if (!isOffline && local.value.olderHistory == ThreadOlderHistory.FAILED) bump { it.copy(olderHistory = ThreadOlderHistory.IDLE) }
            }
        }
    }

    private fun project(
        snapshot: ThreadDetailSnapshot?,
        signals: ThreadOpenSignals,
        inboxSnap: InboxQueueSnapshot,
        state: FeedLocalState,
        toolCalls: SettingsToolCallVisibility,
    ): ThreadFeedUiState {
        val presentation = projectThreadContentPresentation(
            snapshot.hasContent(), snapshot?.loadError, signals, threadLinkPresentation(environmentId, snapshot, signals),
            isOutdated = snapshot?.outdated != null,
        )
        if (snapshot == null) return ThreadFeedUiState(presentation = presentation, errorMessage = state.errorMessage)
        val branches = ThreadLogFactsStore.branchesFor(HostScopedThreadId.parse(threadId).threadId)
        val branchSnapshot = extras.settlePreparations(if (branches.hasBranches) snapshot.copy(items = snapshot.items.filter(branches::isVisible)) else snapshot)
        val merged = extras.withInherited(DeferredWorkPageHelper.mergeDeferredTurnItemsIntoSnapshot(
            snapshot = branchSnapshot,
            deferredByRunId = state.deferredTurnItemsByRunId,
        ))
        val mergedSnapshot = merged.copy(items = ThreadLogFactsStore.arrangeSteers(
            HostScopedThreadId.parse(threadId).threadId, merged.items, merged.runBoundaries.lastOrNull { it.finishedAtEpochMs == null }?.runId,
        ))
        val everything = extras.decorate(ThreadFeedSourceResolver.resolve(mergedSnapshot))
        val source = ThreadToolCallVisibility.apply(everything, toolCalls)
        extras.noteMessages(source)
        feedState.observeLatestRun(source.latestRun)
        val rows = lazyDetailLoader.attachStates(
            inlineDiffLoader.attachStates(withMediaGenRows(withStartingRow(feedState.rows(source), snapshot, threadId), source), state.inlineDiffByItemId),
            state.lazyDetailByItemId,
        )
        val approvals = snapshot.openApprovals()
        val approvalIndex = state.approvalIndex.coerceIn(0, (approvals.size - 1).coerceAtLeast(0))
        val approval = approvals.getOrNull(approvalIndex)
        val questions = snapshot.openQuestions()
        val questionIndex = state.questionIndex.coerceIn(0, (questions.size - 1).coerceAtLeast(0))
        val question = questions.getOrNull(questionIndex)?.also { synchronized(requestsLock) { requests.adopt(it) } }
        val scoped = HostScopedThreadId.parse(threadId)
        val envId = scoped.environmentId
        val rawTid = scoped.threadId
        val threadInbox = inboxSnap.items.filter { ThreadRequestWireParser.matchesThread(it, rawTid, envId) }
        val inboxSecrets = threadInbox.mapNotNull(ThreadRequestWireParser::fromInboxSecret)
            .filterNot { it.requestId in state.closedRequestIds }
        // Live InboxQueueClient is authoritative for open secret/handoff requests; snapshot fallback
        // only runs on clients without InboxQueueClient so historical resolved items never resurrect.
        val secrets = if (hasLiveInboxClient) {
            inboxSecrets
        } else {
            inboxSecrets + ThreadRequestWireParser.fallbackSecretsFromSnapshot(
                snapshot = branchSnapshot,
                environmentId = envId,
                rawThreadId = rawTid,
                existingIds = inboxSecrets.mapTo(HashSet()) { it.requestId },
                dismissedIds = state.closedRequestIds,
            )
        }
        val secretIndex = state.secretIndex.coerceIn(0, (secrets.size - 1).coerceAtLeast(0))
        val secretRequest = secrets.getOrNull(secretIndex)
        val inboxHandoffs = threadInbox.mapNotNull(ThreadRequestWireParser::fromInboxHandoff)
            .filterNot { it.requestId in state.closedRequestIds }
        val baseHandoffs = if (hasLiveInboxClient) {
            inboxHandoffs
        } else {
            inboxHandoffs + ThreadRequestWireParser.fallbackHandoffsFromSnapshot(
                snapshot = branchSnapshot,
                environmentId = envId,
                rawThreadId = rawTid,
                existingIds = inboxHandoffs.mapTo(HashSet()) { it.requestId },
                dismissedIds = state.closedRequestIds,
            )
        }
        val handoffs = baseHandoffs.map { req ->
            val human = state.handoffHumanById[req.requestId]
            val isOpened = req.opened || req.requestId in state.openedHandoffIds || human != null
            if (isOpened != req.opened || human != req.humanDetails) req.copy(opened = isOpened, humanDetails = human) else req
        }
        openHandoffs.value = handoffs
        val handoffIndex = state.handoffIndex.coerceIn(0, (handoffs.size - 1).coerceAtLeast(0))
        val handoffRequest = handoffs.getOrNull(handoffIndex)
        val baseUsageLimit = ThreadRequestWireParser.extractUsageLimitRecovery(
            snapshot = branchSnapshot,
            environmentId = envId,
            rawThreadId = rawTid,
            dismissedKeys = state.dismissedUsageLimitKeys,
        )
        val usageLimitRecovery = baseUsageLimit?.let { rec ->
            val runKey = rec.runId ?: rec.requestId.orEmpty()
            rec.copy(
                snoozed = state.usageSnoozedByRun[runKey] == true,
            )
        }
        val latestRunStatus = source.latestRun?.status
        val turnStarted = rows.any { it is ThreadFeedRow.Working || it is ThreadFeedRow.Thinking || it is ThreadFeedRow.RunFold }
        val followUpSent = branchSnapshot.items.count { it.kind == ThreadMessageKind.USER } > 1
        val worktreeSetup = synchronized(worktreeLock) {
            if (latestRunStatus == ThreadFeedRunStatus.PREPARING) {
                if (preparingStartedAtMs == null) preparingStartedAtMs = System.currentTimeMillis()
            } else {
                preparingStartedAtMs = null
            }
            if (heldWorktreeSetup?.phase == WorktreeSetupPhase.FAILED && !extras.showsFailedSetup()) heldWorktreeSetup = null
            val derived = deriveWorktreeSetupFromItems(
                threadId = rawTid,
                items = if (extras.state.value.preparation?.isBusy == true) emptyList() else branchSnapshot.items,
                latestRunStatus = latestRunStatus,
                preparingStartedAtMs = preparingStartedAtMs,
            )
            val resolved = resolveWorktreeSetupSnapshot(rawTid, derived, heldWorktreeSetup)
            val visible = resolveVisibleWorktreeSetup(
                live = resolved,
                recorded = heldWorktreeSetup,
                turnStarted = turnStarted,
                followUpSent = followUpSent,
            )
            heldWorktreeSetup = visible
            // A setup under way now says more than one that failed before it.
            ThreadWorktreePreparations.of(threadId)?.takeUnless { turnStarted || visible?.phase == WorktreeSetupPhase.RUNNING }
                ?.let { ThreadWorktreePreparations.snapshot(rawTid, it) } ?: visible
        }
        val pendingResends = snapshot.pendingResends.filterNot { it.requestId in state.closedRequestIds }
        val heldTurnId = ThreadRequestWireParser.extractHeldTurnId(branchSnapshot.items, scopedThreadId = threadId)
        val checkpointTurnByRunId = ThreadRequestWireParser.resolveCheckpointTurnsByRunId(branchSnapshot, atHistoryCap = false)
        val latestCheckpointTurn = branchSnapshot.runBoundaries
            .lastOrNull { it.runId in checkpointTurnByRunId }
            ?.let { checkpointTurnByRunId[it.runId] }
            ?: checkpointTurnByRunId.values.maxOrNull()
        return ThreadFeedUiState(
            rows = rows,
            hidesRows = source.entries.size < everything.entries.size,
            hasMoreHistory = snapshot.hasMoreHistory || extras.hasMoreInherited,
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
            questionAnswers = question?.takeUnless { it.isItemOnly }?.let { synchronized(requestsLock) { requests.answersOrNull(it) } },
            secretRequest = secretRequest,
            secretIndex = secretIndex,
            secretCount = secrets.size,
            handoffRequest = handoffRequest, handoffIndex = handoffIndex, handoffCount = handoffs.size,
            pendingResend = pendingResends.firstOrNull(), pendingResendCount = pendingResends.size,
            usageLimitRecovery = usageLimitRecovery, worktreeSetup = worktreeSetup, heldTurnId = heldTurnId,
            checkpointTurnByRunId = checkpointTurnByRunId, latestCheckpointTurn = latestCheckpointTurn,
            latestRunStatus = latestRunStatus, isOffline = signals.link != ThreadLink.UP,
            respondingRequestId = state.respondingRequestId, draftRevision = state.revision, errorMessage = state.errorMessage,
            olderHistory = state.olderHistory, olderLoads = state.olderLoads, historyStart = historyStart(snapshot, extras.inheritedHistory),
        )
    }

    private fun bump(change: (FeedLocalState) -> FeedLocalState = { it }) =
        local.update { change(it).copy(revision = it.revision + 1) }

    fun toggleRunFold(runId: String) {
        val fold = uiState.value.rows.filterIsInstance<ThreadFeedRow.RunFold>().find { it.fold.runId == runId }
        val wasExpanded = fold?.expanded == true
        val hasDeferredError = DeferredFoldStatusStore.errorFor(runId) != null
        if (wasExpanded && hasDeferredError && fold?.fold?.deferredWork == true) {
            lazyDetailLoader.loadDeferredTurnWork(runId)
            return
        }
        feedState.toggleRunFold(runId)
        bump()
        if (fold != null && !wasExpanded && fold.fold.deferredWork) lazyDetailLoader.loadDeferredTurnWork(runId)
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
        if (inlineDiffLoader.needsLazyFetch(activity)) {
            diffLoaderFor(activity).ensureLoaded(activity, forceRefresh = false)
        } else if (lazyDetailLoader.needsLazyDetailFetch(activity)) {
            detailLoaderFor(activity).ensureDetailLoaded(activity, forceRefresh = false)
        }
    }

    fun retryTurnItemDetail(rowId: String) {
        val activity = uiState.value.rows
            .filterIsInstance<ThreadFeedRow.WorkRow>()
            .firstOrNull { it.activity.id == rowId }
            ?.activity
            ?: return
        if (lazyDetailLoader.needsLazyDetailFetch(activity)) {
            detailLoaderFor(activity).ensureDetailLoaded(activity, forceRefresh = true)
        }
    }

    fun retryFileChangeDiff(rowId: String) {
        val activity = uiState.value.rows
            .filterIsInstance<ThreadFeedRow.WorkRow>()
            .firstOrNull { it.activity.id == rowId }
            ?.activity
            ?: return
        if (inlineDiffLoader.needsLazyFetch(activity)) {
            diffLoaderFor(activity).ensureLoaded(activity, forceRefresh = true)
        }
    }

    fun selectedValues(requestId: String, questionId: String): List<String> =
        synchronized(requestsLock) { requests.selectedValues(requestId, questionId) }

    fun customAnswer(requestId: String, questionId: String, initialAnswer: String? = null): String =
        synchronized(requestsLock) { requests.customAnswer(requestId, questionId, initialAnswer) }

    /** An option tap only edits the draft (RN `use-selected-thread-requests.ts:300-314`). */
    fun selectUserInputOption(requestId: String, question: UserInputQuestion, value: String) = bump {
        synchronized(requestsLock) { requests.selectUserInputOption(requestId, question, value) }
        it
    }

    fun changeUserInputCustomAnswer(requestId: String, questionId: String, text: String) = bump {
        synchronized(requestsLock) { requests.changeUserInputCustomAnswer(requestId, questionId, text) }
        it
    }

    fun questionAttachments(requestId: String, questionId: String): List<ComposerAttachment> =
        synchronized(requestsLock) { requests.attachments(requestId, questionId) }

    fun otherQuestionAttachmentCount(requestId: String, questionId: String): Int {
        val request = coreClient.observeThread(threadId).value?.openQuestions()?.firstOrNull { it.requestId == requestId } ?: return 0
        return synchronized(requestsLock) { requests.attachmentsFor(request) }.filterKeys { it != questionId }.values.sumOf { it.size }
    }

    fun addQuestionAttachments(requestId: String, questionId: String, added: List<ComposerAttachment>): Int {
        val snapshot = coreClient.observeThread(threadId).value ?: return added.size
        val request = snapshot.openQuestions().firstOrNull { it.requestId == requestId } ?: return added.size
        if (!snapshot.canOperateThread || request.responseCapability != si.goat.mobile.features.threads.RequestResponseCapability.LIVE) return added.size
        val rejected = synchronized(requestsLock) { requests.addAttachments(request, questionId, added) }
        bump()
        return rejected
    }

    fun removeQuestionAttachment(requestId: String, questionId: String, attachmentId: String) {
        val removed = synchronized(requestsLock) { requests.attachments(requestId, questionId) }.firstOrNull { it.id == attachmentId }
        bump {
            synchronized(requestsLock) { requests.removeAttachment(requestId, questionId, attachmentId) }
            it
        }
        if (removed != null) {
            val envId = HostScopedThreadId.parse(threadId).environmentId.ifBlank { null }
            scope.launch {
                ThreadRequestWireParser.deleteAttachmentUploadBestEffort(coreClient, envId, removed)
            }
        }
    }

    fun selectApproval(offset: Int) = bump { it.copy(approvalIndex = (it.approvalIndex + offset).coerceAtLeast(0)) }

    fun selectQuestion(offset: Int) = bump { it.copy(questionIndex = (it.questionIndex + offset).coerceAtLeast(0)) }

    fun selectSecret(offset: Int) = bump { it.copy(secretIndex = (it.secretIndex + offset).coerceAtLeast(0)) }

    fun selectHandoff(offset: Int) = bump { it.copy(handoffIndex = (it.handoffIndex + offset).coerceAtLeast(0)) }

    fun markSecretOpened(requestId: String) {
        val req = uiState.value.secretRequest?.takeIf { it.requestId == requestId } ?: return
        val inboxClient = coreClient as? InboxQueueClient ?: return
        val ref = req.inboxItem?.requestRef() ?: return
        scope.launch { runCatching { inboxClient.openInboxSecret(ref) } }
    }

    /** [send] carries the answer over the connection the card checked. Without it the current connection is looked up here. */
    fun submitSecret(requestId: String, reply: InboxSecretReply, send: (suspend () -> CoreActionResult)? = null) {
        val req = uiState.value.secretRequest?.takeIf { it.requestId == requestId } ?: return
        if (!req.isNamed || !isSecretReplyValid(req.kind, reply) || local.value.respondingRequestId != null) return
        respond(requestId, onAccepted = { bump { it.copy(closedRequestIds = it.closedRequestIds + requestId) } }) {
            val inboxClient = coreClient as? InboxQueueClient
            val ref = req.inboxItem?.requestRef()
            if (send != null) {
                send()
            } else if (inboxClient != null && ref != null) {
                inboxClient.answerInboxSecret(ref, reply)
            } else {
                dispatchLiveRpcAction(
                    method = "answer_secret_request",
                    params = JSONObject()
                        .put("threadId", req.threadId)
                        .put("requestId", req.requestId)
                        .put("answer", encodeSecretAnswerJson(reply)),
                )
            }
        }
    }

    fun declineSecret(requestId: String) = submitSecret(requestId, InboxSecretReply.Decline())

    /** The result once the computer answered, or null when nothing was sent. */
    fun reviewHandoff(requestId: String): Deferred<CoreActionResult>? {
        val req = openHandoffs.value.firstOrNull { it.requestId == requestId } ?: return null
        if (!req.isNamed || local.value.respondingRequestId != null) return null
        return respond(requestId) {
            val rpc = coreClient as? LiveViewHostRpc
            val inboxClient = coreClient as? InboxQueueClient
            val ref = req.inboxItem?.requestRef()
            // Prefer LiveViewHostRpc for non-sign-in handoffs so `handoffTakeOver.human` details
            // (URL, verification code, fingerprint, command) are preserved instead of discarded.
            if (!req.isSignIn && rpc != null) {
                val scoped = HostScopedThreadId.parse(threadId)
                val (transportEnv, machineRef) = ThreadRequestWireParser.resolveFleetTransportAndMachine(
                    coreClient,
                    scoped.environmentId.ifBlank { req.environmentId },
                )
                val params = JSONObject()
                    .put("threadId", req.threadId.ifBlank { scoped.threadId })
                    .put("requestId", req.requestId)
                    .apply { machineRef?.let { put("machine", it) } }
                when (val res = rpc.performLiveViewRpc(transportEnv, "handoff_take_over", params, "crq-${UUID.randomUUID()}")) {
                    is CoreValueResult.Success -> {
                        val details = ThreadRequestWireParser.parseHandoffTakeOverHuman(res.value, req.location)
                        bump { s ->
                            s.copy(
                                openedHandoffIds = s.openedHandoffIds + requestId,
                                handoffHumanById = if (details != null) s.handoffHumanById + (requestId to details) else s.handoffHumanById,
                            )
                        }
                        CoreActionResult.Accepted
                    }
                    is CoreValueResult.Failure -> if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message)
                }
            } else if (inboxClient != null && ref != null) {
                val res = inboxClient.respondInboxHandoff(ref, InboxHandoffAction.OPENED)
                if (res == CoreActionResult.Accepted) {
                    bump { it.copy(openedHandoffIds = it.openedHandoffIds + requestId) }
                }
                res
            } else if (req.isSignIn) {
                bump { it.copy(openedHandoffIds = it.openedHandoffIds + requestId) }
                CoreActionResult.Accepted
            } else {
                CoreActionResult.Unavailable("Handoff takeover requires a connected host.")
            }
        }
    }

    fun respondHandoff(requestId: String, action: InboxHandoffAction): Deferred<CoreActionResult>? {
        val req = openHandoffs.value.firstOrNull { it.requestId == requestId } ?: return null
        if (!req.isNamed || local.value.respondingRequestId != null) return null
        return respond(requestId, onAccepted = {
            bump { s ->
                s.copy(
                    closedRequestIds = s.closedRequestIds + requestId,
                    handoffHumanById = s.handoffHumanById - requestId,
                )
            }
        }) {
            val inboxClient = coreClient as? InboxQueueClient
            val ref = req.inboxItem?.requestRef()
            if (inboxClient != null && ref != null) {
                inboxClient.respondInboxHandoff(ref, action)
            } else {
                val outcome = when (action) {
                    InboxHandoffAction.COMPLETED, InboxHandoffAction.OPENED -> "accept"
                    InboxHandoffAction.ALLOW_SESSION -> "acceptForSession"
                    InboxHandoffAction.ALLOW_ALWAYS -> "acceptAlways"
                    InboxHandoffAction.DECLINED -> if (req.isSignIn) "decline" else "cancel"
                    InboxHandoffAction.CANCELLED -> "cancel"
                }
                dispatchLiveRpcAction(
                    method = "resolve_request",
                    params = JSONObject()
                        .put("threadId", req.threadId.ifBlank { HostScopedThreadId.parse(threadId).threadId })
                        .put("requestId", req.requestId)
                        .put("outcome", outcome),
                )
            }
        }
    }

    fun retryUsageLimit(runId: String) {
        if (runId.isBlank() || local.value.respondingRequestId != null) return
        val key = "usage-retry:$runId"
        respond(key, onAccepted = {
            val rec = uiState.value.usageLimitRecovery
            val dismissKey = rec?.requestId ?: runId
            bump { it.copy(dismissedUsageLimitKeys = it.dismissedUsageLimitKeys + dismissKey) }
        }) {
            dispatchLiveRpcAction(
                method = "retry_thread",
                params = JSONObject()
                    .put("threadId", HostScopedThreadId.parse(threadId).threadId)
                    .put("expectedRunId", runId),
            )
        }
    }

    fun dismissUsageLimit(requestId: String?, runId: String?) {
        val dismissKey = requestId ?: runId ?: return
        if (requestId == null) {
            bump { it.copy(dismissedUsageLimitKeys = it.dismissedUsageLimitKeys + dismissKey) }
            return
        }
        if (local.value.respondingRequestId != null) return
        respond(requestId, onAccepted = {
            bump { it.copy(dismissedUsageLimitKeys = it.dismissedUsageLimitKeys + dismissKey) }
        }) {
            dispatchLiveRpcAction(
                method = "resolve_request",
                params = JSONObject()
                    .put("threadId", HostScopedThreadId.parse(threadId).threadId)
                    .put("requestId", requestId)
                    .put("outcome", "cancel"),
            )
        }
    }

    fun toggleUsageLimitSnooze() {
        val rec = uiState.value.usageLimitRecovery ?: return
        if (!rec.canSchedule || local.value.respondingRequestId != null) return
        val runKey = rec.runId ?: rec.requestId ?: return
        val nextSnoozed = !rec.snoozed
        val resetAt = rec.resetAt?.trim()?.takeIf { it.isNotEmpty() }
        if (nextSnoozed) {
            if (resetAt == null) return
            val resetMs = LiveGoatCoreClientProjections.parseRfc3339Ms(resetAt)
            if (resetMs != null && resetMs <= System.currentTimeMillis()) {
                bump { it.copy(errorMessage = "The reset time has passed. Retry the thread manually.") }
                return
            }
        }
        respond("usage-snooze:$runKey", onAccepted = {
            bump { it.copy(usageSnoozedByRun = it.usageSnoozedByRun + (runKey to nextSnoozed)) }
        }) {
            val rawTid = HostScopedThreadId.parse(threadId).threadId
            if (nextSnoozed) {
                dispatchLiveRpcAction(
                    method = "snooze_thread",
                    params = JSONObject().put("threadId", rawTid).put("snoozedUntil", resetAt!!),
                )
            } else {
                dispatchLiveRpcAction(
                    method = "unsnooze_thread",
                    params = JSONObject().put("threadId", rawTid),
                )
            }
        }
    }

    /** Sends a ProposedPlan approve/revise turn directly without clobbering the composer draft or attachments. */
    suspend fun sendPlanDecision(prompt: String, selection: ComposerSelection): CoreActionResult {
        val clean = prompt.trim()
        if (clean.isEmpty()) return CoreActionResult.Rejected("Plan decision prompt cannot be empty.")
        return coreClient.sendMessageWithOptions(threadId, clean, selection, emptyList())
    }

    fun cancelWorktreeSetup() {
        val scoped = HostScopedThreadId.parse(threadId)
        scope.launch {
            report(cancelWorktreeSetupRpc(coreClient, scoped.environmentId.ifBlank { null }, scoped.threadId))
        }
    }

    internal fun canWorkLocally(): Boolean = workLocally.waiting(threadFlow.value) != null

    private suspend fun dispatchLiveRpcAction(
        method: String,
        params: JSONObject,
        includeMachine: Boolean = true,
    ): CoreActionResult {
        val rpc = coreClient as? LiveViewHostRpc
            ?: return CoreActionResult.Unavailable("This action requires a connected host.")
        val scoped = HostScopedThreadId.parse(threadId)
        val (transportEnv, machineRef) = ThreadRequestWireParser.resolveFleetTransportAndMachine(
            coreClient,
            scoped.environmentId.ifBlank { null },
        )
        val wireParams = if (includeMachine && machineRef != null && !params.has("machine")) {
            JSONObject(params.toString()).put("machine", machineRef)
        } else {
            params
        }
        return when (val res = rpc.performLiveViewRpc(transportEnv, method, wireParams, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message)
        }
    }

    fun toggleQuestionCollapsed() = bump { state ->
        val current = uiState.value.question?.requestId ?: return@bump state
        state.copy(collapsedQuestionId = if (state.collapsedQuestionId == current) null else current)
    }

    fun dismissError(only: String? = null) = bump { if (only == null || it.errorMessage == only) it.copy(errorMessage = null) else it }

    fun respondToResend(requestId: String, resend: Boolean, onResolved: () -> Unit = {}) {
        if (uiState.value.pendingResend?.requestId != requestId || local.value.respondingRequestId != null || !uiState.value.presentation.confirmsRequests) return
        val opKey = "$requestId:${if (resend) "resend" else "dropped"}"
        respond(opKey, onAccepted = { bump { it.copy(closedRequestIds = it.closedRequestIds + requestId, errorMessage = null) }; onResolved() }) {
            ThreadHeldInputsParser.resolveResendRequestRpc(coreClient, threadId, requestId, resend)
        }
    }

    /** False when the whole text could not be read. */
    suspend fun loadWholeApproval(requestId: String): Boolean = coreClient.loadWholeApproval(threadId, requestId) == CoreActionResult.Accepted

    /** Sends one decision for a request still pending; a "no longer open" refusal closes the card. */
    fun respondToApproval(requestId: String, decision: ProviderApprovalDecision) {
        val ui = uiState.value
        if (ui.approval?.requestId != requestId || !ui.presentation.confirmsRequests) return
        val snapshot = coreClient.observeThread(threadId).value ?: return
        val approval = snapshot.openApprovals().firstOrNull { it.requestId == requestId } ?: return
        if (approval != ui.approval || resolveApprovalPresentation(approval).options.none { it.decision == decision }) return
        if (!canRespondToApproval(approval, snapshot.canOperateThread, local.value.respondingRequestId != null,
                ui.approvalClosed, setOf(requestId))) return
        respond(requestId) { coreClient.respondToApproval(threadId, requestId, decision) }
    }

    /**
     * Sends [feedback] as the reason for declining the open approval (`resolve_request` with `text`). False when there is
     * no approval to answer, so the text is an ordinary message.
     */
    fun declineWithFeedback(feedback: String, onAccepted: () -> Unit): Boolean {
        val ui = uiState.value
        val approval = ui.approval?.takeUnless { ui.approvalClosed || !ui.canOperateThread || !ui.presentation.confirmsRequests } ?: return false
        if (resolveApprovalPresentation(approval).options.none { it.decision == ProviderApprovalDecision.DECLINE }) return false
        if (local.value.respondingRequestId != null) return true
        respond(approval.requestId, onAccepted) {
            dispatchLiveRpcAction("resolve_request", JSONObject()
                .put("threadId", HostScopedThreadId.parse(threadId).threadId).put("requestId", approval.requestId)
                .put("outcome", "decline").put("text", feedback.trim()))
        }
        return true
    }

    /** "Submit answers" sends every answered question at once (RN `PendingUserInputCard.tsx:230-236`). */
    fun submitUserInput() {
        val ui = uiState.value
        val selectedId = ui.question?.requestId ?: return
        val snapshot = coreClient.observeThread(threadId).value ?: return
        val request = snapshot.openQuestions().firstOrNull { it.requestId == selectedId } ?: return
        if (request != ui.question) return
        val (answers, attachments, version) = synchronized(requestsLock) {
            Triple(
                requests.answersOrNull(request)?.takeIf { ui.presentation.confirmsRequests },
                requests.attachmentsFor(request),
                requests.version(request.requestId),
            )
        }
        if (answers == null) return
        if (!canRespondToUserInput(request, snapshot.canOperateThread, local.value.respondingRequestId != null, false, setOf(selectedId))) return
        val error = providerAttachmentLimitError(attachments.values.flatten())
        if (error != null) { bump { it.copy(errorMessage = resolveComposerText(error)) }; return }
        respond(request.requestId, onAccepted = { synchronized(requestsLock) { requests.clearIfUnchanged(request.requestId, version) } }) {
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
        if (!snapshot.canOperateThread || local.value.respondingRequestId != null || !ui.presentation.confirmsRequests) return
        val version = synchronized(requestsLock) { requests.version(request.requestId) }
        respond(request.requestId, onAccepted = { synchronized(requestsLock) { requests.clearIfUnchanged(request.requestId, version) } }) { coreClient.dismissUserInput(threadId, request.requestId) }
    }

    fun fork(runId: String, onForked: (String) -> Unit) {
        if (!forkingRuns.add(runId)) return
        scope.launch {
            val (result, newThreadId) = coreClient.forkThreadFromMessage(extras.threadKeyOfRun(runId), runId)
            if (result == CoreActionResult.Accepted && newThreadId != null) onForked(newThreadId) else report(result)
        }.invokeOnCompletion { forkingRuns.remove(runId) }
    }

    /** [isWanted] says whether the person still waits at the old end, after several pages without a row to show. */
    fun loadOlderHistory(isWanted: () -> Boolean = { false }) = olderHistory.load(isWanted)

    private fun respond(requestId: String, onAccepted: () -> Unit = {}, call: suspend () -> CoreActionResult): Deferred<CoreActionResult> {
        bump { it.copy(respondingRequestId = requestId, errorMessage = null) }
        val clearIfActive = {
            if (local.value.respondingRequestId == requestId) {
                bump { s -> if (s.respondingRequestId == requestId) s.copy(respondingRequestId = null) else s }
            }
        }
        val job = scope.async {
            try {
                val result = try { call() } catch (c: CancellationException) { throw c } catch (e: Throwable) {
                    CoreActionResult.Rejected("Could not send the response (${e::class.simpleName}).")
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
                result
            } finally { clearIfActive() }
        }
        job.invokeOnCompletion { cause -> if (cause != null) clearIfActive() }
        return job
    }

    private fun report(result: CoreActionResult) {
        errorText(result)?.let { message -> bump { it.copy(errorMessage = message) } }
    }
}

internal fun errorText(result: CoreActionResult): String? = when (result) {
    is CoreActionResult.Rejected -> result.message
    is CoreActionResult.Unavailable -> result.reason
    else -> null
}
