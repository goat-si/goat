package si.goat.mobile.features.inbox

import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.shareIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.models.WorkspaceSnapshot

class InboxViewModel(
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val biometricAuthorizer: InboxBiometricAuthorizer = FailClosedInboxBiometricAuthorizer(),
    internal val computeDispatcher: CoroutineDispatcher = Dispatchers.Default,
    private val sharingStarted: SharingStarted = SharingStarted.WhileSubscribed(
        stopTimeoutMillis = 5_000,
        replayExpirationMillis = 0,
    ),
) {
    /** RN InboxTabScreen.tsx:329-342, 399-405 keeps the decision session across tab switches. */
    val queueViewModel: InboxQueueViewModel? by lazy {
        (coreClient as? InboxQueueClient)?.let { client ->
            val context = scope.coroutineContext.minusKey(Job)
            val queueScope = CoroutineScope(SupervisorJob() + if (context == kotlin.coroutines.EmptyCoroutineContext) Dispatchers.Main.immediate else context)
            InboxQueueViewModel(client, queueScope, biometricAuthorizer = biometricAuthorizer).also { queue ->
                scope.coroutineContext[Job]?.invokeOnCompletion { queue.close() }
            }
        }
    }

    fun queueViewModelFor(client: GoatCoreClient): InboxQueueViewModel? =
        if (coreClient === client) queueViewModel else null
    private data class LocalInboxState(
        val viewMode: InboxViewMode = InboxViewMode.GROUPED,
        val kindFilter: InboxKindFilter = InboxKindFilter.ALL,
        val selectedMachine: String? = null,
        val selectedBucketFilter: InboxBucket? = null,
        val expandedItemId: String? = null,
        val focusIndex: Int = 0,
        val inFlightItemIds: Set<String> = emptySet(),
        val isMarkingAllRead: Boolean = false,
        val draftAnswers: Map<String, String> = emptyMap(),
        val selectedOptions: Map<String, String> = emptyMap(),
        val feedbackMessage: String? = null,
    )

    private data class ApprovalScopeKey(
        val environmentId: String,
        val activeEnvironmentName: String?,
    )

    private val local = MutableStateFlow(LocalInboxState())
    private val inFlightLock = Any()
    private val activeCollectors = AtomicInteger(0)
    private val snapshotLock = Any()
    private var lastSnapshotWorkspace: WorkspaceSnapshot? = null
    private var lastSnapshotQueue: InboxQueueSnapshot? = null
    private var lastSnapshotLocal: LocalInboxState? = null
    private var lastSnapshotState: InboxUiState? = null

    private fun projectUiState(
        workspace: WorkspaceSnapshot,
        queueSnapshot: InboxQueueSnapshot?,
        localState: LocalInboxState,
    ): InboxUiState {
        // S3-02 + #6417: Exclude items from offline/connecting/auth-expired hosts and deduplicate fleet fan-in.
        val items = InboxFleetFanInDedup.deduplicateWorkspaceItems(
            inboxLiveWorkspaceItems(workspace.inboxItems, workspace.hosts),
        )
        val dedupedQueue = queueSnapshot?.let {
            InboxFleetFanInDedup.deduplicateQueueItems(inboxLiveQueueItems(it.items, workspace.hosts))
        }
        val hasOfflineHosts = workspace.hosts.any(::inboxHostIsOffline)
        val machineNames = (items.map { it.environmentName } + workspace.hosts.filterNot(::inboxHostIsOffline).map { it.name })
            .filter { it.isNotBlank() }
            .distinct()
        val effectiveMachine = localState.selectedMachine?.takeIf { it in machineNames }
        val machineScoped = if (effectiveMachine == null) {
            items
        } else {
            items.filter { it.environmentName == effectiveMachine }
        }
        val agentRoutedIds = dedupedQueue
            ?.asSequence()
            ?.filter { it.routedToAgent }
            ?.mapTo(HashSet()) { it.id }
            .orEmpty()
        val needsYouItems = machineScoped.filter {
            it.bucket == InboxBucket.NEEDS_YOU && it.id !in agentRoutedIds
        }
        val waiting = filterInboxWaitingItems(
            items = items,
            kindFilter = localState.kindFilter,
            selectedMachine = effectiveMachine,
        )
        val effectiveExpanded = localState.expandedItemId?.takeIf { id -> waiting.any { it.id == id } }
        val sections = buildInboxSections(items, localState.selectedBucketFilter)
        val threadTitles = workspace.threads.associate { it.id to it.title }
        val unifiedNeedsYouCount = when {
            effectiveMachine != null -> needsYouItems.size
            hasOfflineHosts -> needsYouItems.size
            coreClient is InboxQueueClient -> workspace.needsYouCount.coerceAtLeast(0)
            items.isEmpty() -> workspace.needsYouCount.coerceAtLeast(0)
            else -> needsYouItems.size
        }
        return InboxUiState(
            connectionState = workspace.connectionState,
            isLoading = workspace.isLoading,
            viewMode = localState.viewMode,
            kindFilter = localState.kindFilter,
            selectedMachine = effectiveMachine,
            selectedBucketFilter = localState.selectedBucketFilter,
            hosts = workspace.hosts,
            allItems = items,
            waitingItems = waiting,
            machineGroups = groupInboxItemsByMachine(waiting),
            sections = sections,
            expandedItemId = effectiveExpanded,
            focusIndex = localState.focusIndex,
            needsYouCount = unifiedNeedsYouCount,
            approvalCount = needsYouItems.count { it.kind == InboxItemKind.APPROVAL },
            questionCount = needsYouItems.count { it.kind == InboxItemKind.QUESTION },
            decisionCount = needsYouItems.count { it.kind == InboxItemKind.DECISION },
            runningCount = items.count { it.bucket == InboxBucket.RUNNING },
            unreadDoneCount = items.count { it.bucket == InboxBucket.UNREAD_DONE && !it.isRead },
            snoozedCount = machineScoped.count { it.bucket == InboxBucket.SNOOZED },
            threadTitlesById = threadTitles,
            inFlightItemIds = localState.inFlightItemIds,
            isMarkingAllRead = localState.isMarkingAllRead,
            draftAnswers = localState.draftAnswers,
            selectedOptions = localState.selectedOptions,
            feedbackMessage = localState.feedbackMessage,
        )
    }

    private fun snapshotNow(): InboxUiState {
        val workspace = coreClient.workspace.value
        val queueSnapshot = (coreClient as? InboxQueueClient)?.inboxQueue?.value
        val localState = local.value
        synchronized(snapshotLock) {
            val cached = lastSnapshotState
            if (cached != null &&
                lastSnapshotWorkspace === workspace &&
                lastSnapshotQueue === queueSnapshot &&
                lastSnapshotLocal === localState
            ) {
                return cached
            }
            return projectUiState(workspace, queueSnapshot, localState).also {
                lastSnapshotWorkspace = workspace
                lastSnapshotQueue = queueSnapshot
                lastSnapshotLocal = localState
                lastSnapshotState = it
            }
        }
    }

    private val sharedUiState: SharedFlow<InboxUiState> = (
        (coreClient as? InboxQueueClient)?.let { queueClient ->
            combine(
                coreClient.workspace,
                queueClient.inboxQueue,
                local,
            ) { workspace, queueSnapshot, localState ->
                projectUiState(workspace, queueSnapshot, localState)
            }
        } ?: combine(
            coreClient.workspace,
            local,
        ) { workspace, localState ->
            projectUiState(workspace, null, localState)
        }
    )
        .distinctUntilChanged()
        .flowOn(computeDispatcher)
        .shareIn(
            scope = scope,
            started = sharingStarted,
            replay = 1,
        )

    @OptIn(ExperimentalForInheritanceCoroutinesApi::class)
    val uiState: StateFlow<InboxUiState> = object : StateFlow<InboxUiState> {
        override val replayCache: List<InboxUiState> get() = listOf(value)
        override val value: InboxUiState
            get() = if (activeCollectors.get() > 0) {
                sharedUiState.replayCache.firstOrNull() ?: snapshotNow()
            } else {
                snapshotNow()
            }

        override suspend fun collect(collector: FlowCollector<InboxUiState>): Nothing {
            activeCollectors.incrementAndGet()
            try {
                var hasLast = false
                var lastEmitted: InboxUiState? = null
                if (sharedUiState.replayCache.isEmpty()) {
                    val initial = snapshotNow()
                    lastEmitted = initial
                    hasLast = true
                    collector.emit(initial)
                }
                sharedUiState.collect { next ->
                    if (!hasLast || next != lastEmitted) {
                        lastEmitted = next
                        hasLast = true
                        collector.emit(next)
                    }
                }
            } finally {
                activeCollectors.decrementAndGet()
            }
        }
    }

    fun setViewMode(mode: InboxViewMode) {
        local.update { it.copy(viewMode = mode) }
    }

    fun setKindFilter(filter: InboxKindFilter) {
        local.update { it.copy(kindFilter = filter, focusIndex = 0) }
    }

    fun selectMachine(machineName: String?) {
        local.update { it.copy(selectedMachine = machineName, focusIndex = 0) }
    }

    fun toggleExpandedItem(itemId: String) {
        local.update { current ->
            current.copy(
                expandedItemId = if (current.expandedItemId == itemId) null else itemId,
            )
        }
    }

    fun nextFocusItem() {
        local.update { current -> current.copy(focusIndex = current.focusIndex + 1) }
    }

    fun selectBucketFilter(bucket: InboxBucket?) {
        local.update { it.copy(selectedBucketFilter = bucket) }
    }

    fun selectAnswerOption(itemId: String, option: String) {
        local.update { current ->
            current.copy(
                selectedOptions = current.selectedOptions + (itemId to option),
                draftAnswers = current.draftAnswers - itemId,
                feedbackMessage = null,
            )
        }
    }

    fun updateDraftAnswer(itemId: String, text: String) {
        local.update { current ->
            current.copy(
                draftAnswers = current.draftAnswers + (itemId to text),
                selectedOptions = if (text.isNotBlank()) current.selectedOptions - itemId else current.selectedOptions,
            )
        }
    }

    /**
     * Resolves an approval/decision item using full [InboxItem] metadata.
     *
     * Security invariants (Audit-N1 P0-5 + C-Gate R1 P0/P1, mirroring iOS `InboxViewModel.swift:50-82`
     * and GOAT 1 `useDecisionInbox.ts`):
     * - Enforces an atomic `inFlightItemIds` double-tap guard per item.
     * - NEVER trusts caller-supplied metadata alone: verifies the live item in `workspace.inboxItems`
     *   matches [item], is actionable, and has a valid approval/decision kind BEFORE deciding auth.
     * - For `approve == true`, requires a settled, non-offline `Connected` scope both before and
     *   after biometric authorization (rejecting `AuthExpired`, `Error`, `Disconnected`, offline,
     *   loading, or active environment switches).
     * - Protected approvals (`livePre.requiresBiometricProtection()`) require verified biometric
     *   authorization via [biometricAuthorizer] (fail-closed by default) and live `refreshWorkspace()`
     *   + `inboxItems` equality revalidation before dispatch.
     */
    fun respondApproval(item: InboxItem, approve: Boolean) {
        performItemAction(item.id) {
            val preSnapshot = coreClient.workspace.value
            val livePre = preSnapshot.inboxItems.find { it.id == item.id }
            if (livePre == null || livePre != item || !livePre.requiresAction) {
                local.update {
                    it.copy(
                        feedbackMessage = "Decision ${item.id} changed or was already resolved before action started.",
                    )
                }
                return@performItemAction
            }
            if (livePre.kind != InboxItemKind.APPROVAL && livePre.kind != InboxItemKind.DECISION) {
                local.update {
                    it.copy(feedbackMessage = "Inbox item ${item.id} is not an approval or decision.")
                }
                return@performItemAction
            }

            if (approve) {
                val preScope = preSnapshot.settledConnectedApprovalScope()
                if (preScope == null) {
                    local.update {
                        it.copy(
                            feedbackMessage = "Cannot approve while disconnected, syncing, or session expired.",
                        )
                    }
                    return@performItemAction
                }

                if (livePre.requiresBiometricProtection()) {
                    val authOutcome = biometricAuthorizer.authorizeApproval(
                        reason = "Authenticate to approve: ${livePre.title}",
                    )
                    when (authOutcome) {
                        InboxBiometricOutcome.Authorized -> Unit
                        InboxBiometricOutcome.Cancelled -> {
                            local.update { it.copy(feedbackMessage = "Biometric approval cancelled.") }
                            return@performItemAction
                        }
                        is InboxBiometricOutcome.Denied -> {
                            local.update { it.copy(feedbackMessage = authOutcome.detail) }
                            return@performItemAction
                        }
                        is InboxBiometricOutcome.Unavailable -> {
                            local.update { it.copy(feedbackMessage = authOutcome.detail) }
                            return@performItemAction
                        }
                    }

                    // Revalidate live workspace snapshot, connected host scope, and item identity
                    // after biometric prompt so concurrent denial, mutation, AuthExpired, or host
                    // switch cannot be overwritten with Approved.
                    when (val refreshResult = coreClient.refreshWorkspace()) {
                        CoreActionResult.Accepted -> Unit
                        is CoreActionResult.QueuedOffline -> {
                            local.update {
                                it.copy(
                                    feedbackMessage = "Unable to verify live decision state before approval: ${refreshResult.message}",
                                )
                            }
                            return@performItemAction
                        }
                        is CoreActionResult.Unavailable -> {
                            local.update {
                                it.copy(
                                    feedbackMessage = "Unable to verify live decision state before approval: ${refreshResult.reason}",
                                )
                            }
                            return@performItemAction
                        }
                        is CoreActionResult.Rejected -> {
                            local.update {
                                it.copy(
                                    feedbackMessage = "Unable to verify live decision state before approval: ${refreshResult.message}",
                                )
                            }
                            return@performItemAction
                        }
                    }

                    val postSnapshot = coreClient.workspace.value
                    val postScope = postSnapshot.settledConnectedApprovalScope()
                    if (postScope == null || postScope != preScope) {
                        local.update {
                            it.copy(
                                feedbackMessage = "Connection or active environment changed before approval completed. Reconnect and retry.",
                            )
                        }
                        return@performItemAction
                    }

                    val latest = postSnapshot.inboxItems.find { it.id == livePre.id }
                    if (latest == null || latest != livePre || !latest.requiresAction) {
                        local.update {
                            it.copy(
                                feedbackMessage = "Decision ${livePre.id} changed or was already resolved before approval completed.",
                            )
                        }
                        return@performItemAction
                    }
                }
            }

            handleResult(coreClient.respondToInboxItem(livePre.id, approve))
        }
    }

    /**
     * Convenience overload that resolves the live [InboxItem] from [coreClient.workspace] and
     * delegates to [respondApproval] so bare-ID callers enforce the exact same live-metadata,
     * biometric, connected-scope, and snapshot revalidation invariants.
     */
    fun respondApproval(itemId: String, approve: Boolean) {
        val snapshotItem = coreClient.workspace.value.inboxItems.find { it.id == itemId }
        if (snapshotItem == null) {
            local.update { it.copy(feedbackMessage = "Inbox item not found.") }
            return
        }
        respondApproval(snapshotItem, approve)
    }

    fun submitAnswer(itemId: String, explicitAnswer: String? = null) {
        val draft = local.value.draftAnswers[itemId].orEmpty().trim()
        val chosenOption = local.value.selectedOptions[itemId].orEmpty().trim()
        val answer = (explicitAnswer?.trim() ?: draft.ifEmpty { chosenOption }).trim()
        if (answer.isEmpty()) {
            local.update { it.copy(feedbackMessage = "Enter or select an answer first.") }
            return
        }
        performItemAction(itemId) {
            val result = coreClient.answerInboxQuestion(itemId, answer)
            if (result is CoreActionResult.Accepted) {
                local.update { current ->
                    current.copy(
                        draftAnswers = current.draftAnswers - itemId,
                        selectedOptions = current.selectedOptions - itemId,
                        feedbackMessage = null,
                    )
                }
            } else {
                handleResult(result)
            }
        }
    }

    fun snooze(itemId: String, durationLabel: String = "1h") {
        performItemAction(itemId) {
            handleResult(coreClient.snoozeInboxItem(itemId, durationLabel))
        }
    }

    fun unsnooze(itemId: String) {
        performItemAction(itemId) {
            handleResult(coreClient.unsnoozeInboxItem(itemId))
        }
    }

    fun markRead(itemId: String) {
        performItemAction(itemId) {
            handleResult(coreClient.markInboxItemRead(itemId))
        }
    }

    fun markAllRead() {
        val acquired = synchronized(inFlightLock) {
            if (local.value.isMarkingAllRead) {
                false
            } else {
                local.update { it.copy(isMarkingAllRead = true, feedbackMessage = null) }
                true
            }
        }
        if (!acquired) return
        scope.launch {
            try {
                handleResult(coreClient.markAllInboxRead())
            } catch (ce: CancellationException) {
                throw ce
            } catch (t: Throwable) {
                local.update { it.copy(feedbackMessage = safeErrorMessage(t, "Unable to mark all items read.")) }
            } finally {
                synchronized(inFlightLock) {
                    local.update { it.copy(isMarkingAllRead = false) }
                }
            }
        }
    }

    fun refresh() {
        scope.launch {
            try {
                handleResult(coreClient.refreshWorkspace())
            } catch (ce: CancellationException) {
                throw ce
            } catch (t: Throwable) {
                local.update { it.copy(feedbackMessage = safeErrorMessage(t, "Unable to refresh inbox.")) }
            }
        }
    }

    fun dismissFeedback() {
        local.update { it.copy(feedbackMessage = null) }
    }

    private fun performItemAction(itemId: String, operation: suspend () -> Unit) {
        val acquired = synchronized(inFlightLock) {
            if (itemId in local.value.inFlightItemIds) {
                false
            } else {
                local.update { current ->
                    current.copy(
                        inFlightItemIds = current.inFlightItemIds + itemId,
                        feedbackMessage = null,
                    )
                }
                true
            }
        }
        if (!acquired) return

        scope.launch {
            try {
                operation()
            } catch (ce: CancellationException) {
                throw ce
            } catch (t: Throwable) {
                local.update {
                    it.copy(feedbackMessage = safeErrorMessage(t, "Action failed unexpectedly. Please retry."))
                }
            } finally {
                synchronized(inFlightLock) {
                    local.update { current ->
                        current.copy(inFlightItemIds = current.inFlightItemIds - itemId)
                    }
                }
            }
        }
    }

    private fun WorkspaceSnapshot.settledConnectedApprovalScope(): ApprovalScopeKey? {
        if (isOffline || isLoading) return null
        val connected = connectionState as? CoreConnectionState.Connected ?: return null
        return ApprovalScopeKey(
            environmentId = connected.environmentId,
            activeEnvironmentName = activeEnvironmentName,
        )
    }

    private fun safeErrorMessage(error: Throwable, fallback: String): String =
        error.message?.trim()?.takeIf { it.isNotEmpty() } ?: fallback

    private fun handleResult(result: CoreActionResult) {
        when (result) {
            CoreActionResult.Accepted -> local.update { it.copy(feedbackMessage = null) }
            is CoreActionResult.QueuedOffline -> local.update { it.copy(feedbackMessage = result.message) }
            is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
            is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
        }
    }
}
