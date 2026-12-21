package si.goat.mobile.features.threads.detail

import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.EmptyCoroutineContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.agents.ComposerTriggerAction
import si.goat.mobile.features.threads.agents.SubagentPillSegment
import si.goat.mobile.features.threads.attach.ComposerAttachText
import si.goat.mobile.features.threads.attach.providerAttachmentLimitError

class ThreadViewModel(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    draftStore: ThreadDraftStore? = null,
    private val resolveComposerText: (ComposerAttachText) -> String = { text ->
        when (text) {
            is ComposerAttachText.Raw -> text.text
            is ComposerAttachText.Res -> error(
                "ThreadViewModel requires resolveComposerText to format resource ${text.id}",
            )
            is ComposerAttachText.Joined -> error(
                "ThreadViewModel requires resolveComposerText to format joined resource text",
            )
        }
    },
    private val includeLegacyPresentationRows: Boolean = true,
    private val stopUnresponsiveDelayMs: Long = DEFAULT_STOP_UNRESPONSIVE_DELAY_MS,
) {
    private val store: ThreadDraftStore = draftStore ?: ThreadDraftStore()

    private data class CacheInvalidation(val seq: Long, val reason: String)

    private data class LegacyPresentationKey(
        val items: List<ThreadFeedItem>,
        val runBoundaries: List<ThreadRunBoundary>,
        val isStreaming: Boolean,
        val expandedRunFoldIds: Set<String>,
        val expandedWorkGroupIds: Set<String>,
        val expandedSubagentGroupIds: Set<String>,
        val expandedToolCallIds: Set<String>,
    )

    /**
     * Reactive cache-invalidation signal. Retained snapshot state lives outside any observed
     * `MutableStateFlow` so incoming snapshots never self-mutate a combined flow and double-fire.
     */
    private val invalidation = MutableStateFlow<CacheInvalidation?>(null)
    private val invalidationSeq = AtomicLong(0L)

    @Volatile
    private var retainedSnapshot: ThreadDetailSnapshot? = null
    @Volatile
    private var cacheInvalidated: Boolean = false
    private var lastProcessedInvalidationSeq: Long = 0L
    private var cacheInvalidationReason: String? = null

    private var cachedPresentationKey: LegacyPresentationKey? = null
    private var cachedPresentationRows: List<ThreadFeedPresentationRow> = emptyList()
    private var cachedSubagentItems: List<ThreadFeedItem>? = null
    private var cachedSubagentPill: SubagentPillSegment? = null

    internal var combineEvalCountForTests: Int = 0
        private set
    internal var presentationProjectionCountForTests: Int = 0
        private set

    private data class EphemeralChromeState(
        val showModelPickerSheet: Boolean = false,
        val showAttachPickerSheet: Boolean = false,
        val showStatusSheet: Boolean = false,
        val statusUsageSummary: String? = null,
        val followUpBehavior: ComposerDispatchMode = ComposerDispatchMode.STEER,
        val runStopPhase: ThreadRunStopPhase = ThreadRunStopPhase.NONE,
        val isForceStopping: Boolean = false,
        val feedbackMessage: String? = null,
        val isRetryingLoad: Boolean = false,
        val loadErrorMessage: String? = null,
        val dismissedPopoverTrigger: ActiveTriggerQuery? = null,
        val hasBoard: Boolean = false,
        val liveMentionSuggestions: List<ComposerSuggestion> = emptyList(),
    )

    private val chrome = MutableStateFlow(EphemeralChromeState())
    private var mentionSearchJob: Job? = null
    private var stopEscalationJob: Job? = null
    @Volatile private var wasStreaming: Boolean = false
    @Volatile private var lastStreamingRunId: String? = null
    @Volatile private var streamingTurnEpoch: Long = 0L
    @Volatile private var stopPhaseTurnEpoch: Long = 0L

    val streamingDelta: StateFlow<String> = coreClient.observeStreamingDelta(threadId)

    private val connectionStateFlow = coreClient.workspace
        .map { it.connectionState }
        .distinctUntilChanged()

    val uiState: StateFlow<ThreadUiState> = combine(
        coreClient.observeThread(threadId),
        invalidation,
        connectionStateFlow,
        store.observe(threadId),
        chrome,
    ) { liveSnapshot, invalidationEvent, connectionState, draft, chromeState ->
        combineEvalCountForTests += 1
        if (invalidationEvent != null && invalidationEvent.seq != lastProcessedInvalidationSeq) {
            lastProcessedInvalidationSeq = invalidationEvent.seq
            retainedSnapshot = null
            cacheInvalidated = true
            cacheInvalidationReason = invalidationEvent.reason
        }
        val effectiveSnapshot = when {
            liveSnapshot != null -> {
                retainedSnapshot = liveSnapshot
                cacheInvalidated = false
                cacheInvalidationReason = null
                liveSnapshot
            }
            cacheInvalidated -> null
            else -> retainedSnapshot
        }
        val trigger = detectActiveComposerTrigger(draft.draftText)
        val popoverActive = trigger != null && trigger != chromeState.dismissedPopoverTrigger
        val mergedSuggestions = if (popoverActive) {
            mergeLiveComposerSuggestions(
                threadId = threadId,
                snapshotSuggestions = effectiveSnapshot?.suggestions.orEmpty(),
                liveSuggestions = chromeState.liveMentionSuggestions,
                workspaceThreads = coreClient.workspace.value.threads,
                availableModels = effectiveSnapshot?.availableModels.orEmpty(),
            )
        } else {
            emptyList()
        }
        val suggestions = if (popoverActive) filterComposerSuggestions(mergedSuggestions, trigger) else emptyList()
        val popoverState = if (popoverActive) {
            buildComposerPopoverState(
                activeTrigger = trigger,
                suggestions = mergedSuggestions,
                hasBoard = chromeState.hasBoard,
                offersSideChat = true,
                offersClear = true,
                offersFork = true,
                offersPlanMode = effectiveSnapshot?.availableModels?.any { model ->
                    model.modes.any { it.equals("plan", ignoreCase = true) }
                } == true,
            )
        } else {
            null
        }
        val items = effectiveSnapshot?.items.orEmpty()
        val runBoundaries = effectiveSnapshot?.runBoundaries.orEmpty()
        val isStreaming = liveSnapshot?.isStreaming ?: false
        val activeRunId = runBoundaries.lastOrNull()?.runId ?: items.firstOrNull { !it.runId.isNullOrBlank() }?.runId
        if (isStreaming && (!wasStreaming || (activeRunId != null && lastStreamingRunId != null && activeRunId != lastStreamingRunId))) {
            streamingTurnEpoch += 1L
            stopEscalationJob?.cancel()
        } else if (!isStreaming && wasStreaming) {
            stopEscalationJob?.cancel()
        }
        wasStreaming = isStreaming
        lastStreamingRunId = if (isStreaming) activeRunId else null
        val activeStopPhase = if (isStreaming && stopPhaseTurnEpoch == streamingTurnEpoch) {
            chromeState.runStopPhase
        } else {
            ThreadRunStopPhase.NONE
        }
        val presentationRows = projectPresentationRows(items, runBoundaries, isStreaming, draft)
        val subagentPill = if (cachedSubagentItems === items || cachedSubagentItems == items) {
            cachedSubagentPill
        } else {
            deriveThreadSubagentPill(items).also {
                cachedSubagentItems = items
                cachedSubagentPill = it
            }
        }
        val feedLoadState = resolveThreadFeedLoadState(
            effectiveSnapshot = effectiveSnapshot,
            cacheInvalidationReason = if (cacheInvalidated) cacheInvalidationReason else null,
            connectionState = connectionState,
            isRetryingLoad = chromeState.isRetryingLoad,
            explicitLoadError = chromeState.loadErrorMessage,
        )

        assembleThreadUiState(
            threadId = threadId, liveSnapshot = liveSnapshot, effectiveSnapshot = effectiveSnapshot,
            draft = draft, trigger = trigger, suggestions = suggestions, popoverState = popoverState,
            items = items, runBoundaries = runBoundaries, presentationRows = presentationRows,
            subagentPill = subagentPill, feedLoadState = feedLoadState,
            showModelPickerSheet = chromeState.showModelPickerSheet,
            showAttachPickerSheet = chromeState.showAttachPickerSheet,
            showStatusSheet = chromeState.showStatusSheet, statusUsageSummary = chromeState.statusUsageSummary,
            hasBoard = chromeState.hasBoard, followUpBehavior = chromeState.followUpBehavior,
            runStopPhase = activeStopPhase, isForceStopping = chromeState.isForceStopping,
            feedbackMessage = chromeState.feedbackMessage,
        )
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = run {
            val initialDraft = store.get(threadId)
            ThreadUiState(
                threadId = threadId,
                isSending = initialDraft.isSending,
                draftText = initialDraft.draftText,
                attachments = initialDraft.attachments,
                expandedToolCallIds = initialDraft.expandedToolCallIds,
                expandedRunFoldIds = initialDraft.expandedRunFoldIds,
                expandedWorkGroupIds = initialDraft.expandedWorkGroupIds,
                expandedSubagentGroupIds = initialDraft.expandedSubagentGroupIds,
                inFlightActionIds = initialDraft.inFlightActionIds,
                actionErrors = initialDraft.actionErrors,
                feedLoadState = resolveThreadFeedLoadState(
                    effectiveSnapshot = null,
                    cacheInvalidationReason = null,
                    connectionState = coreClient.workspace.value.connectionState,
                    isRetryingLoad = false,
                    explicitLoadError = null,
                ),
            )
        },
    )

    private fun projectPresentationRows(
        items: List<ThreadFeedItem>,
        runBoundaries: List<ThreadRunBoundary>,
        isStreaming: Boolean,
        draft: ThreadDraftEntry,
    ): List<ThreadFeedPresentationRow> {
        if (!includeLegacyPresentationRows) return emptyList()
        val key = LegacyPresentationKey(
            items = items,
            runBoundaries = runBoundaries,
            isStreaming = isStreaming,
            expandedRunFoldIds = draft.expandedRunFoldIds,
            expandedWorkGroupIds = draft.expandedWorkGroupIds,
            expandedSubagentGroupIds = draft.expandedSubagentGroupIds,
            expandedToolCallIds = draft.expandedToolCallIds,
        )
        if (key == cachedPresentationKey) return cachedPresentationRows
        presentationProjectionCountForTests += 1
        return buildThreadFeedPresentation(
            itemsNewestFirst = items,
            runBoundaries = runBoundaries,
            isStreaming = isStreaming,
            expandedRunFoldIds = draft.expandedRunFoldIds,
            expandedWorkGroupIds = draft.expandedWorkGroupIds,
            expandedSubagentGroupIds = draft.expandedSubagentGroupIds,
            expandedToolCallIds = draft.expandedToolCallIds,
        ).also {
            cachedPresentationKey = key
            cachedPresentationRows = it
        }
    }

    /**
     * Reactively clears the retained snapshot (for confirmed thread deletion or host switch) and
     * transitions [uiState] immediately when the live stream is absent.
     */
    fun invalidateCachedSnapshot(reason: String = "Thread is no longer available.") {
        invalidation.value = CacheInvalidation(seq = invalidationSeq.incrementAndGet(), reason = reason)
    }

    /** Transitions an unresolved initial load from Loading into an explicit retryable Error state. */
    fun markInitialLoadFailed(reason: String = "Timed out waiting for thread snapshot.") {
        if (uiState.value.hasSnapshot) return
        chrome.update { it.copy(isRetryingLoad = false, loadErrorMessage = reason) }
    }

    fun updateDraftText(value: String) {
        chrome.update { it.copy(feedbackMessage = null, dismissedPopoverTrigger = null) }
        store.mutate(threadId) { it.copy(draftText = value, draftRevision = it.draftRevision + 1L) }
        refreshLiveMentionSuggestions(detectActiveComposerTrigger(value))
    }

    private fun refreshLiveMentionSuggestions(trigger: ActiveTriggerQuery?) {
        mentionSearchJob?.cancel(); mentionSearchJob = null
        val query = trigger?.takeIf { it.trigger == SuggestionTrigger.MENTION }?.query?.removePrefix("file:")?.trim().orEmpty()
        if (query.isEmpty()) {
            if (chrome.value.liveMentionSuggestions.isNotEmpty()) chrome.update { it.copy(liveMentionSuggestions = emptyList()) }
            return
        }
        mentionSearchJob = scope.launch {
            val res = runCatching { coreClient.searchFiles(threadId, query, limit = 15) }.getOrNull()
            if (res is CoreValueResult.Success) {
                val mapped = res.value.map { match ->
                    ComposerSuggestion("file:${match.path}", SuggestionTrigger.MENTION, "@file:${match.path} ", match.path.substringAfterLast('/').ifBlank { match.path }, match.path)
                }
                chrome.update { it.copy(liveMentionSuggestions = mapped) }
            }
        }
    }

    fun dismissPopover() { uiState.value.activeTrigger?.let { t -> chrome.update { it.copy(dismissedPopoverTrigger = t) } } }

    fun selectPopoverRow(row: ComposerPopoverRow, onOpenBoard: (() -> Unit)? = null, onOpenThread: ((String) -> Unit)? = null) {
        chrome.update { it.copy(feedbackMessage = null, dismissedPopoverTrigger = null) }
        if (row.action != null) { replaceActiveTrigger(""); handlePopoverAction(row.action, onOpenBoard, onOpenThread); return }
        replaceActiveTrigger(row.insertText)
    }

    private fun replaceActiveTrigger(replacement: String) {
        store.mutate(threadId) { current ->
            val trigger = detectActiveComposerTrigger(current.draftText)
            val nextDraft = if (trigger != null) current.draftText.substring(0, trigger.startIndex) + replacement else current.draftText + replacement
            current.copy(draftText = nextDraft, draftRevision = current.draftRevision + 1L)
        }
    }

    private fun handlePopoverAction(
        action: ComposerTriggerAction,
        onOpenBoard: (() -> Unit)?,
        onOpenThread: ((String) -> Unit)?,
    ) {
        when (action) {
            ComposerTriggerAction.OPEN_MODEL_PICKER -> openModelPicker()
            ComposerTriggerAction.OPEN_STATUS -> openStatusSheet()
            ComposerTriggerAction.OPEN_BOARD -> onOpenBoard?.invoke()
            ComposerTriggerAction.SET_PLAN_MODE ->
                updateComposerSelection(uiState.value.composerSelection.copy(mode = "Plan"))
            ComposerTriggerAction.SET_DEFAULT_MODE -> {
                val sel = uiState.value.composerSelection
                val defaultMode = si.goat.mobile.features.threads.ComposerModelOption.resolve(
                    models = uiState.value.availableModels,
                    modelId = sel.modelId,
                    providerInstanceId = sel.providerInstanceId,
                )?.modes?.firstOrNull() ?: "Code"
                updateComposerSelection(sel.copy(mode = defaultMode))
            }
            ComposerTriggerAction.FORK -> runForkAction(onOpenThread)
            ComposerTriggerAction.CLEAR -> runClearAction(clearAttachments = true)
        }
    }

    private fun runForkAction(onOpenThread: ((String) -> Unit)?) = launchGuarded("Could not fork thread.") {
        val (res, newThreadId) = executeThreadForkRpc(coreClient, threadId, uiState.value.items)
        handleActionResult(res)
        if (res == CoreActionResult.Accepted && !newThreadId.isNullOrBlank()) onOpenThread?.invoke(newThreadId)
    }

    private fun runClearAction(clearAttachments: Boolean) {
        store.mutate(threadId) {
            it.copy(draftText = "", attachments = if (clearAttachments) emptyList() else it.attachments, draftRevision = it.draftRevision + 1L)
        }
        launchGuarded("Could not clear session.") {
            val (res, message) = executeThreadClearRpc(coreClient, threadId)
            if (message != null) showFeedback(message) else if (res != null) handleActionResult(res)
        }
    }

    fun openStatusSheet(usageSummaryText: String? = null) = chrome.update {
        it.copy(showStatusSheet = true, statusUsageSummary = usageSummaryText ?: it.statusUsageSummary, feedbackMessage = null)
    }

    fun dismissStatusSheet() = chrome.update { it.copy(showStatusSheet = false) }

    fun setFollowUpBehavior(mode: ComposerDispatchMode) {
        val next = if (mode == ComposerDispatchMode.QUEUE) ComposerDispatchMode.QUEUE else ComposerDispatchMode.STEER
        chrome.update { it.copy(followUpBehavior = next) }
    }

    fun toggleFollowUpBehavior() = chrome.update { it.copy(followUpBehavior = alternateComposerDispatchMode(it.followUpBehavior)) }

    fun prepareSideChat(onOpenThread: ((String) -> Unit)? = null) {
        chrome.update { it.copy(feedbackMessage = null, dismissedPopoverTrigger = null) }
        val ext = coreClient as? ThreadExtendedActionsClient
        if (ext != null && onOpenThread != null) {
            val currentDraft = store.get(threadId).draftText.trim()
            launchGuarded("Could not open side chat.") {
                val (res, createdId) = ext.createSideChat(threadId, currentDraft.ifEmpty { null })
                if (res == CoreActionResult.Accepted && !createdId.isNullOrBlank()) {
                    if (currentDraft.isNotEmpty()) {
                        store.mutate(threadId) { it.copy(draftText = "", draftRevision = it.draftRevision + 1L) }
                    }
                    onOpenThread(createdId)
                } else {
                    handleActionResult(res)
                }
            }
            return
        }
        store.mutate(threadId) { current ->
            val existing = current.draftText.trimStart()
            val next = when {
                existing.startsWith("/side ") || existing.startsWith("/btw ") -> current.draftText
                existing.isEmpty() -> "/side "
                else -> "/side $existing"
            }
            current.copy(draftText = next, draftRevision = current.draftRevision + 1L)
        }
    }

    fun showFeedback(message: String) = chrome.update { it.copy(feedbackMessage = message) }
    fun setHasBoard(available: Boolean) = chrome.update { if (it.hasBoard == available) it else it.copy(hasBoard = available) }
    fun applySuggestion(suggestion: ComposerSuggestion) { chrome.update { it.copy(feedbackMessage = null) }; replaceActiveTrigger(suggestion.insertText) }
    fun openModelPicker() { if (uiState.value.hasSnapshot && uiState.value.availableModels.isNotEmpty()) chrome.update { it.copy(showModelPickerSheet = true) } }
    fun dismissModelPicker() = chrome.update { it.copy(showModelPickerSheet = false) }
    fun openAttachPicker() { if (uiState.value.hasSnapshot) chrome.update { it.copy(showAttachPickerSheet = true) } }
    fun dismissAttachPicker() = chrome.update { it.copy(showAttachPickerSheet = false) }
    fun addAttachment(name: String, kind: AttachmentKind, sizeLabel: String) {
        if (!uiState.value.hasSnapshot) return
        chrome.update { it.copy(showAttachPickerSheet = false) }
        addAttachments(listOf(ComposerAttachment("", name, kind, sizeLabel)))
    }
    /** Appends validated real attachments up to the 100-item contract cap; returns rejected overflow count. */
    fun addAttachments(newAttachments: List<ComposerAttachment>): Int {
        if (!uiState.value.hasSnapshot || newAttachments.isEmpty()) return 0
        var rejected = 0
        store.mutate(threadId) { current ->
            val accepted = newAttachments.take((MAX_COMPOSER_ATTACHMENTS - current.attachments.size).coerceAtLeast(0))
            rejected = (newAttachments.size - accepted.size).coerceAtLeast(0)
            if (accepted.isEmpty()) current else current.appendDraftFiles(accepted)
        }
        return rejected
    }
    fun removeAttachment(attachmentId: String) {
        var removed: ComposerAttachment? = null
        store.mutate(threadId) { current ->
            removed = current.attachments.firstOrNull { it.id == attachmentId }
            current.copy(
                attachments = current.attachments.filterNot { it.id == attachmentId },
                draftRevision = current.draftRevision + 1L,
            )
        }
        val target = removed ?: return
        val envId = si.goat.mobile.core.models.HostScopedThreadId.parse(threadId).environmentId.ifBlank { null }
        scope.launch { ThreadRequestWireParser.deleteAttachmentUploadBestEffort(coreClient, envId, target) }
    }
    private fun toggleDraftId(id: String, read: (ThreadDraftEntry) -> Set<String>, write: (ThreadDraftEntry, Set<String>) -> ThreadDraftEntry) {
        store.mutate(threadId) { current -> val cur = read(current); write(current, if (id in cur) cur - id else cur + id) }
    }
    fun toggleToolCallExpanded(itemId: String) = toggleDraftId(itemId, { it.expandedToolCallIds }) { d, s -> d.copy(expandedToolCallIds = s) }
    fun toggleRunFold(foldId: String) = toggleDraftId(foldId, { it.expandedRunFoldIds }) { d, s -> d.copy(expandedRunFoldIds = s) }
    fun toggleWorkGroup(groupId: String) = toggleDraftId(groupId, { it.expandedWorkGroupIds }) { d, s -> d.copy(expandedWorkGroupIds = s) }
    fun toggleSubagentGroup(groupId: String) = toggleDraftId(groupId, { it.expandedSubagentGroupIds }) { d, s -> d.copy(expandedSubagentGroupIds = s) }

    /**
     * Expands the enclosing [ThreadFeedPresentationRow.RunFold] (if folded) and the latest turn's
     * [ThreadFeedPresentationRow.SubagentGroup] in one atomic state update so tapping the floating
     * subagents capsule reveals the subagents immediately. Returns the target subagent group's
     * `stableKey` so the caller can scroll to it.
     */
    fun revealLatestSubagents(): String? {
        val state = uiState.value
        val target = resolveLatestSubagentRevealTarget(state.items, state.presentationRows) ?: return null
        store.mutate(threadId) { current ->
            current.copy(
                expandedRunFoldIds = if (target.foldToExpand != null) current.expandedRunFoldIds + target.foldToExpand else current.expandedRunFoldIds,
                expandedSubagentGroupIds = current.expandedSubagentGroupIds + target.groupId,
            )
        }
        return target.stableKey
    }

    fun retryLoad() = runReservedAction(
        actionId = RETRY_LOAD_ACTION_ID,
        onBeforeLaunch = { chrome.update { it.copy(isRetryingLoad = true, loadErrorMessage = null, feedbackMessage = null) } },
        onAbort = { chrome.update { it.copy(isRetryingLoad = false) } },
    ) {
        var loadError: String? = null
        try {
            loadError = when (val result = coreClient.refreshWorkspace()) {
                CoreActionResult.Accepted -> if (coreClient.observeThread(threadId).value == null && retainedSnapshot.takeUnless { cacheInvalidated } == null) "Thread snapshot is unavailable." else null
                else -> actionResultFeedback(result)
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            loadError = "Could not load thread (${error::class.simpleName ?: "LoadError"})."
        } finally {
            chrome.update { it.copy(isRetryingLoad = false, loadErrorMessage = loadError, feedbackMessage = loadError ?: it.feedbackMessage) }
        }
        null
    }

    fun clearActionError(actionId: String) = store.setActionError(threadId, actionId, null)

    /** Zero-arg overload preserved for function references (`viewModel::sendMessage`). */
    fun sendMessage() = sendMessage(dispatchMode = null)

    /**
     * Intercepts local GOAT slash commands (`/status`, `/board`, `/fork`, `/clear`, `/usage`,
     * `/feedback`) before reserving a send slot, then dispatches with explicit mid-run
     * [dispatchMode] (`steer` vs `queue`).
     */
    fun sendMessage(
        dispatchMode: ComposerDispatchMode? = null,
        onOpenBoard: (() -> Unit)? = null,
        onOpenThread: ((String) -> Unit)? = null,
        onOpenUsage: (() -> Unit)? = null,
        onSubmitFeedback: ((String?) -> Unit)? = null,
    ) {
        if (!scope.isActive) return
        val currentState = uiState.value
        val draftNow = store.get(threadId)
        val isCodex = isCodexSelection(currentState)
        val intercept = resolveComposerSendIntercept(
            text = draftNow.draftText,
            attachmentCount = draftNow.attachments.size,
            usageLimitsOffered = true,
            inThread = true,
            boardOffered = chrome.value.hasBoard,
            feedbackOffered = isCodex,
        )
        if (intercept != null) {
            if (intercept is ComposerSendIntercept.Feedback && currentState.isOffline) {
                showFeedback("Connect to a host before submitting feedback.")
                return
            }
            clearDraftTextPreservingAttachments()
            when (intercept) {
                ComposerSendIntercept.Status -> openStatusSheet()
                ComposerSendIntercept.Board -> if (onOpenBoard != null) onOpenBoard() else showFeedback("Thread board opened.")
                ComposerSendIntercept.Fork -> runForkAction(onOpenThread)
                ComposerSendIntercept.Clear -> runClearAction(clearAttachments = false)
                ComposerSendIntercept.Usage -> if (onOpenUsage != null) {
                    onOpenUsage()
                } else {
                    openStatusSheet()
                    launchGuarded("Could not load usage summary.") {
                        loadCompactUsageSummaryForStatus(coreClient)?.let { summary ->
                            chrome.update { it.copy(statusUsageSummary = summary) }
                        }
                    }
                }
                is ComposerSendIntercept.Feedback -> if (onSubmitFeedback != null) {
                    onSubmitFeedback(intercept.reason)
                } else {
                    launchGuarded("Could not send feedback.") {
                        showFeedback(dispatchCodexFeedbackCommand(coreClient, threadId, intercept.reason, isCodex))
                    }
                }
            }
            return
        }
        // The contract rejects the turn otherwise (chatAttachment.ts:208-225); the draft and attachments stay.
        providerAttachmentLimitError(currentState.attachments)?.let { limitError ->
            chrome.update { it.copy(feedbackMessage = resolveComposerText(limitError)) }
            return
        }
        val reservation = store.tryReserveSend(threadId) ?: return
        val selection = currentState.composerSelection
        val resolvedDispatch = dispatchMode ?: currentState.sendPresentation.action
        chrome.update { it.copy(feedbackMessage = null) }

        val job = scope.launch {
            var shouldClearDraft = false
            try {
                val dispatchCtx = resolvedDispatch?.let(::ComposerDispatchModeContext) ?: EmptyCoroutineContext
                val result = withContext(dispatchCtx) {
                    coreClient.sendMessageWithOptions(
                        threadId = threadId,
                        text = reservation.draftText,
                        selection = selection,
                        attachments = reservation.attachments,
                    )
                }
                shouldClearDraft = result == CoreActionResult.Accepted || result is CoreActionResult.QueuedOffline
                chrome.update { it.copy(feedbackMessage = actionResultFeedback(result)) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "SendError"
                chrome.update { it.copy(feedbackMessage = "Could not send message ($category). Draft preserved.") }
            } finally {
                store.finishSend(threadId, reservation, clearDraftIfUnchanged = shouldClearDraft)
            }
        }
        job.invokeOnCompletion { cause ->
            if (cause != null) store.finishSend(threadId, reservation, clearDraftIfUnchanged = false)
        }
    }

    private fun clearDraftTextPreservingAttachments() {
        chrome.update { it.copy(dismissedPopoverTrigger = null, feedbackMessage = null) }
        store.mutate(threadId) { it.copy(draftText = "", draftRevision = it.draftRevision + 1L) }
    }

    fun updateComposerSelection(selection: ComposerSelection) {
        launchGuarded("Could not update model selection.") {
            val result = coreClient.updateComposerSelection(threadId, selection)
            chrome.update { it.copy(showModelPickerSheet = false) }
            handleActionResult(result)
        }
    }

    fun stopRun() {
        val state = uiState.value
        if (state.isStreaming) {
            val epoch = streamingTurnEpoch
            val priorPhase = state.runStopPhase
            stopPhaseTurnEpoch = epoch
            val nextPhase = if (priorPhase == ThreadRunStopPhase.NONE) ThreadRunStopPhase.STOPPING else ThreadRunStopPhase.UNRESPONSIVE
            chrome.update {
                it.copy(
                    runStopPhase = nextPhase,
                    feedbackMessage = if (nextPhase == ThreadRunStopPhase.UNRESPONSIVE) {
                        "Run is not responding to Stop. Tap Force stop to terminate."
                    } else {
                        it.feedbackMessage
                    },
                )
            }
            if (priorPhase == ThreadRunStopPhase.NONE) {
                stopEscalationJob?.cancel()
                stopEscalationJob = scope.launch {
                    if (stopUnresponsiveDelayMs > 0L) delay(stopUnresponsiveDelayMs)
                    if (uiState.value.isStreaming && streamingTurnEpoch == epoch && chrome.value.runStopPhase == ThreadRunStopPhase.STOPPING) {
                        chrome.update {
                            it.copy(
                                runStopPhase = ThreadRunStopPhase.UNRESPONSIVE,
                                feedbackMessage = "Run is not responding to Stop. Tap Force stop to terminate.",
                            )
                        }
                    }
                }
            } else {
                stopEscalationJob?.cancel()
            }
        }
        launchGuarded("Could not stop active run.") {
            actionResultFeedback(coreClient.stopThreadRun(threadId))?.let(::showFeedback)
        }
    }

    /** Hard-stops an unresponsive run via `orchestration_change` `force_stop` (`P1-D2`). */
    fun forceStopRun(runId: String? = null, reason: String? = null) {
        runReservedAction(
            actionId = FORCE_STOP_ACTION_ID,
            onBeforeLaunch = {
                stopEscalationJob?.cancel()
                chrome.update { it.copy(isForceStopping = true, feedbackMessage = null) }
            },
            onAbort = { chrome.update { it.copy(isForceStopping = false) } },
        ) {
            val targetRunId = runId ?: uiState.value.runBoundaries.lastOrNull()?.runId
                ?: uiState.value.items.firstOrNull { !it.runId.isNullOrBlank() }?.runId
            try {
                val result = dispatchThreadForceStop(coreClient, threadId, targetRunId, reason)
                if (result == CoreActionResult.Accepted) {
                    chrome.update {
                        it.copy(
                            isForceStopping = false,
                            runStopPhase = ThreadRunStopPhase.NONE,
                            feedbackMessage = "Force stop requested.",
                        )
                    }
                } else {
                    chrome.update { it.copy(isForceStopping = false) }
                    handleActionResult(result)
                }
                actionResultError(result)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val msg = "Could not force stop run (${error::class.simpleName ?: "ActionError"})."
                chrome.update { it.copy(isForceStopping = false, feedbackMessage = msg) }
                msg
            }
        }
    }

    fun retryOutbox(outboxId: String) = runReservedAction(actionId = outboxId) {
        try {
            val result = coreClient.retryOutboxItem(threadId, outboxId)
            handleActionResult(result)
            actionResultError(result)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            val msg = "Could not retry queued message (${error::class.simpleName ?: "ActionError"})"
            chrome.update { it.copy(feedbackMessage = msg) }
            msg
        }
    }

    fun cancelOutbox(outboxId: String) = runReservedAction(actionId = outboxId) {
        try {
            handleActionResult(coreClient.cancelOutboxItem(threadId, outboxId))
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            chrome.update { it.copy(feedbackMessage = "Could not cancel queued message (${error::class.simpleName ?: "ActionError"})") }
        }
        null
    }

    fun editPending(outboxId: String) {
        val item = uiState.value.outbox.firstOrNull { it.id == outboxId } ?: return
        if (item.status == OutboxStatus.SENDING || item.isCreation) return
        runReservedAction(actionId = outboxId) {
            var removed = false
            var before: ThreadDraftEntry? = null
            var tooManyAttachments = false
            val merged = store.mutate(threadId) { current ->
                before = current
                mergePendingEditDraft(current, item, MAX_COMPOSER_ATTACHMENTS) ?: run { tooManyAttachments = true; current }
            }
            if (tooManyAttachments) {
                chrome.update { it.copy(feedbackMessage = "Remove attachments from the composer before editing this message.") }
                return@runReservedAction null
            }
            try {
                val result = withContext(NonCancellable) {
                    coreClient.cancelOutboxItem(threadId, outboxId).also { removed = it == CoreActionResult.Accepted }
                }
                handleActionResult(result)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                chrome.update { it.copy(feedbackMessage = "Could not edit queued message (${error::class.simpleName ?: "ActionError"})") }
            } finally {
                if (!removed) {
                    store.mutate(threadId) { current ->
                        if (current.draftRevision == merged.draftRevision) {
                            current.copy(draftText = before!!.draftText, attachments = before!!.attachments, draftRevision = current.draftRevision + 1)
                        } else current
                    }
                }
            }
            null
        }
    }

    fun markScrolledToBottom() {
        if (uiState.value.unreadBelowCount > 0) launchGuarded("Could not clear unread count.") { coreClient.clearThreadUnreadBelow(threadId) }
    }
    fun dismissFeedback() = chrome.update { it.copy(feedbackMessage = null) }

    fun clearResendSwitchFeedback() {
        chrome.update { current ->
            if (ThreadHeldInputsParser.isResendSwitchBlockerMessage(current.feedbackMessage)) {
                current.copy(feedbackMessage = null)
            } else {
                current
            }
        }
    }
    private fun runReservedAction(
        actionId: String,
        onBeforeLaunch: () -> Unit = {},
        onAbort: () -> Unit = {},
        block: suspend () -> String?,
    ) {
        if (!scope.isActive) return
        val reservation = store.tryReserveAction(threadId, actionId) ?: return
        onBeforeLaunch()
        val job = scope.launch {
            var actionError: String? = null
            try { actionError = block() } finally { store.finishAction(threadId, reservation, actionError) }
        }
        job.invokeOnCompletion { cause ->
            if (cause != null) { onAbort(); store.releaseInFlightAction(threadId, reservation.actionId, reservation.token) }
        }
    }
    private fun launchGuarded(fallbackMessage: String, block: suspend () -> Unit) {
        scope.launch {
            try { block() } catch (cancelled: CancellationException) { throw cancelled } catch (error: Throwable) {
                chrome.update { it.copy(feedbackMessage = "$fallbackMessage (${error::class.simpleName ?: "ActionError"})") }
            }
        }
    }
    private fun handleActionResult(result: CoreActionResult) = chrome.update { it.copy(feedbackMessage = actionResultFeedback(result)) }

    private companion object {
        const val RETRY_LOAD_ACTION_ID = "__thread_retry_load__"
        const val FORCE_STOP_ACTION_ID = "__thread_force_stop__"
        const val DEFAULT_STOP_UNRESPONSIVE_DELAY_MS = 5_000L
        const val MAX_COMPOSER_ATTACHMENTS = 100
    }
}
