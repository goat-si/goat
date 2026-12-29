package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab
import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.EmptyCoroutineContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.OutboxCopy
import si.goat.mobile.core.rpc.PromptSuggestionFrameStore
import si.goat.mobile.core.rpc.quoteContext
import si.goat.mobile.features.secrets.ComposerSecretMessage
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadCardStateStore
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.agents.ComposerTriggerAction
import si.goat.mobile.features.threads.agents.SubagentPillSegment
import si.goat.mobile.features.threads.attach.ComposerAttachText
import si.goat.mobile.features.threads.attach.providerAttachmentLimitError
import si.goat.mobile.features.threads.openSideChat
import si.goat.mobile.features.usage.ProviderSlashCommandParser

class ThreadViewModel(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    draftStore: ThreadDraftStore? = null,
    private val resolveComposerText: (ComposerAttachText) -> String = ::composerTextWithoutResources,
    includeLegacyPresentationRows: Boolean = true,
    private val stopUnresponsiveDelayMs: Long = DEFAULT_STOP_UNRESPONSIVE_DELAY_MS,
    private val forceStopAdvertised: () -> Boolean = { threadForceStopAdvertised(coreClient, threadId) },
    clockMs: () -> Long = System::currentTimeMillis,
    private val projectionDispatcher: CoroutineDispatcher? = null,
) {
    private val store: ThreadDraftStore = draftStore ?: ThreadDraftStore()
    private val triggerCoordinator = ThreadComposerTriggerCoordinator(threadId, coreClient, scope, clockMs)

    private data class CacheInvalidation(val seq: Long, val reason: String)

    /** Reactive cache-invalidation signal; retained snapshot lives outside observed StateFlow. */
    private val invalidation = MutableStateFlow<CacheInvalidation?>(null)
    private val invalidationSeq = AtomicLong(0L)

    @Volatile
    private var retainedSnapshot: ThreadDetailSnapshot? = null
    @Volatile
    private var cacheInvalidated: Boolean = false
    private var lastProcessedInvalidationSeq: Long = 0L
    private var cacheInvalidationReason: String? = null

    private val legacyRows = ThreadLegacyPresentationRows(isIncluded = includeLegacyPresentationRows)
    private var cachedSubagentItems: List<ThreadFeedItem>? = null
    private var cachedSubagentRunBoundaries: List<ThreadRunBoundary>? = null
    private var cachedSubagentStreaming: Boolean = false
    private var cachedSubagentPill: SubagentPillSegment? = null

    internal var combineEvalCountForTests: Int = 0
        private set
    @Volatile
    internal var lastProjectionThreadForTests: Thread? = null
        private set
    internal val presentationProjectionCountForTests: Int get() = legacyRows.projectionCount

    private val chrome = MutableStateFlow(ThreadChromeUiState())
    internal val composerSends = ThreadComposerSends()

    init {
        refreshPreferences()
        scope.launch { ThreadPreferencesStore.of(coreClient).preferences.collect { saved -> chrome.update { it.copy(preferences = saved) } } }
        scope.launch { ThreadCardStateStore.observe(threadId).collect { card -> chrome.update { it.copy(card = card) } } }
        scope.launch { ThreadSyncStore.observe(threadId).collect { syncing -> chrome.update { it.copy(isSyncing = syncing) } } }
    }
    fun refreshPreferences() { scope.launch { ThreadPreferencesStore.of(coreClient).refresh() } }
    @Volatile private var stopEscalationJob: Job? = null
    private var queuedNoticeJob: Job? = null
    @Volatile private var wasStreaming: Boolean = false; @Volatile private var lastStreamingRunId: String? = null
    @Volatile private var streamingTurnEpoch: Long = 0L; @Volatile private var stopPhaseTurnEpoch: Long = 0L
    @Volatile private var snapshotCapturedAtMs: Long? = null; @Volatile private var lastConnectionPhase: ComposerConnectionPhase? = null
    @Volatile private var liveReconnectStartedAtMs: Long? = null

    val streamingDelta: StateFlow<String> = coreClient.observeStreamingDelta(threadId)

    private val connectionStateFlow = coreClient.workspace
        .map { it.connectionState }
        .distinctUntilChanged()

    private val sideChatMetaFlow = (coreClient as? ThreadsListClient)?.threadsListMetadata
        ?.map { triggerCoordinator.isSideChatThread() to triggerCoordinator.excludedSideChatThreadIds() }
        ?.distinctUntilChanged()
        ?: flowOf(false to emptySet())

    private val catalogSignalsFlow = combine(
        triggerCoordinator.liveData,
        ProviderSlashCommandParser.version,
        PromptSuggestionFrameStore.version,
        sideChatMetaFlow,
    ) { liveData, providersVer, suggestionVer, _ -> Triple(liveData, providersVer, suggestionVer) }

    private val coldSendFlow = coreClient.workspace.map { shell -> allowsColdSend(shell.threads.firstOrNull { it.id == threadId }) }.distinctUntilChanged()

    /** Asked for once: asking again tells the client that this thread is the one on screen. */
    private val threadFlow = coreClient.observeThread(threadId)
    val uiState: StateFlow<ThreadUiState> = combine(
        combine(threadFlow, invalidation, connectionStateFlow) { s, inv, conn -> Triple(s, inv, conn) }.combine(coldSendFlow, ::Pair),
        store.observe(threadId),
        chrome,
        catalogSignalsFlow,
    ) { (threadTuple, isColdSendAllowed), draft, chromeState, signalTuple ->
        val (liveSnapshot, invalidationEvent, connectionState) = threadTuple
        val liveTriggerData = signalTuple.first
        combineEvalCountForTests += 1
        lastProjectionThreadForTests = Thread.currentThread()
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
        val projection = triggerCoordinator.projectTriggerAndPopover(
            draftText = draft.draftText,
            cursorOffset = chromeState.cursorOffset,
            dismissedPopoverTrigger = chromeState.dismissedPopoverTrigger,
            effectiveSnapshot = effectiveSnapshot,
            liveTriggerData = liveTriggerData,
            hasBoard = chromeState.hasBoard,
        )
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
        val localStopPhase = if (isStreaming && stopPhaseTurnEpoch == streamingTurnEpoch) chromeState.runStopPhase else ThreadRunStopPhase.NONE
        val activeStopPhase = if (isStreaming) ThreadTurnControl.stopPhase(localStopPhase, chromeState.card, activeRunId) else localStopPhase
        val presentationRows = legacyRows.project(items, runBoundaries, isStreaming, draft)
        val subagentPill = if (
            (cachedSubagentItems === items || cachedSubagentItems == items) &&
            (cachedSubagentRunBoundaries === runBoundaries || cachedSubagentRunBoundaries == runBoundaries) &&
            cachedSubagentStreaming == isStreaming
        ) {
            cachedSubagentPill
        } else {
            deriveThreadSubagentPill(items, runBoundaries, isStreaming).also {
                cachedSubagentItems = items
                cachedSubagentRunBoundaries = runBoundaries
                cachedSubagentStreaming = isStreaming
                cachedSubagentPill = it
            }
        }
        val feedLoadState = resolveThreadFeedLoadState(
            effectiveSnapshot = effectiveSnapshot,
            cacheInvalidationReason = if (cacheInvalidated) cacheInvalidationReason else null,
            connectionState = connectionState,
            isRetryingLoad = chromeState.isRetryingLoad,
            explicitLoadError = chromeState.loadErrorMessage,
        ).let { if (it is ThreadFeedLoadState.Error) it.copy(message = plain(it.message)) else it }

        val nowMs = clockMs()
        val connPhase = connectionState.toComposerConnectionPhase(liveSnapshot?.isOffline == true)
        if (liveSnapshot != null && connPhase == ComposerConnectionPhase.CONNECTED) snapshotCapturedAtMs = nowMs
        else if (effectiveSnapshot != null && snapshotCapturedAtMs == null) snapshotCapturedAtMs = nowMs
        liveReconnectStartedAtMs = ComposerConnectionNotice.liveReconnectStart(lastConnectionPhase, connPhase, liveReconnectStartedAtMs, nowMs)
        lastConnectionPhase = connPhase
        assembleThreadUiState(
            threadId = threadId, liveSnapshot = liveSnapshot, effectiveSnapshot = effectiveSnapshot,
            draft = draft, trigger = projection.trigger, suggestions = projection.suggestions, popoverState = projection.popoverState,
            items = items, runBoundaries = runBoundaries, presentationRows = presentationRows,
            subagentPill = subagentPill, feedLoadState = feedLoadState,
            showModelPickerSheet = chromeState.showModelPickerSheet,
            showAttachPickerSheet = chromeState.showAttachPickerSheet,
            showStatusSheet = chromeState.showStatusSheet, statusUsageSummary = chromeState.statusUsageSummary,
            hasBoard = chromeState.hasBoard, followUpBehavior = chromeState.followUpBehavior,
            runStopPhase = activeStopPhase, isForceStopping = chromeState.isForceStopping,
            feedbackMessage = chromeState.feedbackMessage?.let(::plain),
            hostCanPromote = chromeState.card.canPromoteToSteer,
        ).copy(
            feedbackIsGoodNews = chromeState.feedbackMessage != null && chromeState.feedbackMessage == chromeState.goodNews,
            promptSuggestion = projection.promptSuggestion,
            promptSuggestionEnvironmentId = projection.resolvedEnvironmentId,
            promptSuggestionRawThreadId = projection.resolvedRawThreadId,
            isSideChat = projection.isSideChat,
            isPlanMode = projection.isPlanMode,
            connectionPhase = connPhase,
            snapshotCapturedAtMs = snapshotCapturedAtMs,
            liveReconnectStartedAtMs = liveReconnectStartedAtMs,
            enterBehavior = chromeState.preferences.returnKey,
            isSyncing = chromeState.isSyncing,
            canSendCold = isColdSendAllowed && effectiveSnapshot == null && !cacheInvalidated,
        )
    }.let { if (projectionDispatcher != null) it.flowOn(projectionDispatcher) else it }
        .stateIn(scope = scope, started = SharingStarted.Eagerly, initialValue = run {
        val initial = store.get(threadId)
        ThreadUiState(
            threadId = threadId, isSending = initial.isSending, draftText = initial.draftText, attachments = initial.attachments, quote = initial.quote,
            expandedToolCallIds = initial.expandedToolCallIds, expandedRunFoldIds = initial.expandedRunFoldIds,
            expandedWorkGroupIds = initial.expandedWorkGroupIds, expandedSubagentGroupIds = initial.expandedSubagentGroupIds,
            inFlightActionIds = initial.inFlightActionIds, actionErrors = initial.actionErrors,
            feedLoadState = resolveThreadFeedLoadState(null, null, coreClient.workspace.value.connectionState, false, null),
        )
    })

    /** Reactively clears the retained snapshot on confirmed thread deletion or host switch. */
    fun invalidateCachedSnapshot(reason: String = say(ThreadNotice.THREAD_GONE)) {
        invalidation.value = CacheInvalidation(seq = invalidationSeq.incrementAndGet(), reason = reason)
    }

    /** Transitions an unresolved initial load from Loading into an explicit retryable Error state. */
    fun markInitialLoadFailed(reason: String = say(ThreadNotice.LOAD_TIMEOUT)) {
        if (uiState.value.hasSnapshot) return
        chrome.update { it.copy(isRetryingLoad = false, loadErrorMessage = reason) }
    }

    /** Puts a quote on the message that is being written, or takes it off. The text stays as it is. */
    fun setQuote(quote: QuotedMessage?) { store.mutate(threadId) { it.copy(quote = quote) } }

    internal fun currentDraft(): ThreadDraftEntry = store.get(threadId)

    /** Typing goes on at the end of the text. The threads a message refers to come after it. */
    fun updateDraftText(value: String) = updateDraftText(value, cursor = ThreadMentionDraft.of(value).body.length)

    fun updateDraftText(value: String, cursor: Int) {
        val safeCursor = cursor.coerceIn(0, value.length)
        if (value.isNotEmpty()) {
            val (envId, rawTid) = triggerCoordinator.resolveEnvironmentAndRawThreadId()
            PromptSuggestionFrameStore.dismiss(envId, rawTid)
        }
        chrome.update { it.copy(feedbackMessage = null, dismissedPopoverTrigger = null, cursorOffset = safeCursor) }
        store.mutate(threadId) { it.copy(draftText = value, draftRevision = it.draftRevision + 1L) }
        triggerCoordinator.onActiveTriggerChanged(detectActiveComposerTrigger(value, safeCursor))
    }

    fun updateComposerCursor(cursor: Int) {
        val text = store.get(threadId).draftText
        val safeCursor = cursor.coerceIn(0, text.length)
        if (chrome.value.cursorOffset == safeCursor) return
        chrome.update { it.copy(cursorOffset = safeCursor, dismissedPopoverTrigger = null) }
        triggerCoordinator.onActiveTriggerChanged(detectActiveComposerTrigger(text, safeCursor))
    }

    internal val modelSwitchHold = ThreadModelSwitchHold(
        // Without a connection nobody knows whether the turn ended.
        scope, uiState.map { it.isStreaming || it.isOffline || !it.hasSnapshot }, ::applyComposerSelection,
    )

    fun dismissPromptSuggestion() {
        val (envId, rawTid) = triggerCoordinator.resolveEnvironmentAndRawThreadId()
        PromptSuggestionFrameStore.dismiss(envId, rawTid)
    }

    /** Fills the composer with the active prompt suggestion without auto-sending (RN fill-only contract). */
    fun applyPromptSuggestion() {
        val suggestion = uiState.value.promptSuggestion ?: return
        dismissPromptSuggestion()
        updateDraftText(suggestion.text, cursor = suggestion.text.length)
    }

    internal fun updateBrowserTabs(tabs: List<Wave11FBrowserTab>) = triggerCoordinator.updateBrowserTabs(tabs)

    fun dismissPopover() { uiState.value.activeTrigger?.let { t -> chrome.update { it.copy(dismissedPopoverTrigger = t) } } }

    fun selectPopoverRow(row: ComposerPopoverRow, onOpenBoard: (() -> Unit)? = null, onOpenThread: ((String) -> Unit)? = null) {
        if (row.inactive) return
        chrome.update { it.copy(feedbackMessage = null, dismissedPopoverTrigger = null) }
        triggerCoordinator.trackSelectedRow(row)
        if (row.action != null) {
            if (row.action != ComposerTriggerAction.CLEAR) replaceActiveTrigger("", trailingSpace = false)
            handlePopoverAction(row.action, onOpenBoard, onOpenThread); return
        }
        if (row.contextRecord is ComposerContextWireRecord.Thread) addThreadMention(row.insertText)
        else replaceActiveTrigger(row.insertText, trailingSpace = false)
    }

    /** The reference joins the chips above the text, and the typed trigger goes. */
    private fun addThreadMention(link: String) {
        replaceActiveTrigger("", trailingSpace = false)
        val draft = ThreadMentionDraft.of(store.get(threadId).draftText)
        val next = ThreadMentionDraft.compose(draft.body, draft.chips + ThreadMentionDraft.of(link).chips, draft.comments)
        updateDraftText(next, cursor = (chrome.value.cursorOffset ?: draft.body.length).coerceAtMost(draft.body.length))
    }

    private fun replaceActiveTrigger(replacement: String, trailingSpace: Boolean = false) {
        var nextCursor = 0
        val updated = store.mutate(threadId) { current ->
            val (nextDraft, newCursor) = replaceTriggerAtCursor(current.draftText, chrome.value.cursorOffset, replacement, trailingSpace)
            nextCursor = newCursor
            current.copy(draftText = nextDraft, draftRevision = current.draftRevision + 1L)
        }
        chrome.update { it.copy(cursorOffset = nextCursor) }
        triggerCoordinator.onActiveTriggerChanged(detectActiveComposerTrigger(updated.draftText, nextCursor))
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

    private fun runForkAction(onOpenThread: ((String) -> Unit)?) = launchGuarded(ThreadNotice.FORK_FAILED) {
        val (res, newThreadId) = executeThreadForkRpc(coreClient, threadId, uiState.value.items)
        handleActionResult(res)
        if (res == CoreActionResult.Accepted && !newThreadId.isNullOrBlank()) onOpenThread?.invoke(newThreadId)
    }

    private fun runClearAction(clearAttachments: Boolean) {
        if (triggerCoordinator.isRelayedThread()) return showFeedback(resolveComposerText(ComposerAttachText.Res(R.string.b25_clear_relayed)))
        launchGuarded(ThreadNotice.CLEAR_FAILED) {
            val (res, message) = executeThreadClearRpc(coreClient, threadId)
            if (res == null || res == CoreActionResult.Accepted) {
                store.mutate(threadId) {
                    it.copy(draftText = "", attachments = if (clearAttachments) emptyList() else it.attachments, draftRevision = it.draftRevision + 1L)
                }
            }
            if (message != null) showFeedback(message) else if (res != null) handleActionResult(res)
        }
    }

    fun openStatusSheet(usageSummaryText: String? = null) = chrome.update {
        it.copy(showStatusSheet = true, statusUsageSummary = usageSummaryText, feedbackMessage = null)
    }

    fun dismissStatusSheet() = chrome.update { it.copy(showStatusSheet = false) }

    fun setFollowUpBehavior(mode: ComposerDispatchMode) {
        val next = if (mode == ComposerDispatchMode.QUEUE) ComposerDispatchMode.QUEUE else ComposerDispatchMode.STEER
        chrome.update { it.copy(chosenFollowUp = next) }
    }

    fun toggleFollowUpBehavior() = chrome.update { it.copy(chosenFollowUp = alternateComposerDispatchMode(it.followUpBehavior)) }

    fun prepareSideChat(onOpenThread: ((String) -> Unit)? = null) {
        chrome.update { it.copy(feedbackMessage = null, dismissedPopoverTrigger = null) }
        if (coreClient is ThreadExtendedActionsClient && onOpenThread != null) {
            val currentDraft = store.get(threadId).draftText.trim()
            dispatchSideChatSend(currentDraft.ifEmpty { null }, onOpenThread, clearDraftOnSuccess = currentDraft.isNotEmpty())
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

    fun showFeedback(message: String) = chrome.update { it.copy(feedbackMessage = message, goodNews = null) }
    fun showGoodNews(message: String) = chrome.update { it.copy(feedbackMessage = message, goodNews = message) }
    internal fun showApprovalNeedsTap() = showFeedback(resolveComposerText(ComposerAttachText.Res(R.string.b24m_approval_needs_tap)))
    internal fun showApprovalIncomplete() = showFeedback(resolveComposerText(ComposerAttachText.Res(R.string.b34_approval_cut)))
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
     * Expands the enclosing [ThreadFeedPresentationRow.RunFold] and latest [ThreadFeedPresentationRow.SubagentGroup]
     * atomically and returns the target group's `stableKey`.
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
            loadError = ThreadSheetActionHelper.retryThreadLoad(coreClient, threadId, retainedSnapshot.takeUnless { cacheInvalidated } != null)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            loadError = say(ThreadNotice.LOAD_FAILED)
        } finally {
            chrome.update { it.copy(isRetryingLoad = false, loadErrorMessage = loadError, feedbackMessage = loadError ?: it.feedbackMessage) }
        }
        null
    }

    fun clearActionError(actionId: String) = store.setActionError(threadId, actionId, null)

    fun sendMessage() = sendMessage(dispatchMode = null)
    fun sendAlternateMessage(onOpenBoard: (() -> Unit)? = null, onOpenThread: ((String) -> Unit)? = null) = sendMessage(
        dispatchMode = if (uiState.value.sendPresentation.action == ComposerDispatchMode.STEER) ComposerDispatchMode.QUEUE else ComposerDispatchMode.STEER,
        onOpenBoard = onOpenBoard, onOpenThread = onOpenThread,
    )

    /** Intercepts local GOAT slash commands before reserving a send slot and dispatches with [dispatchMode]. */
    fun sendMessage(
        dispatchMode: ComposerDispatchMode? = null,
        onOpenBoard: (() -> Unit)? = null,
        onOpenThread: ((String) -> Unit)? = null,
        onOpenUsage: (() -> Unit)? = null,
    ) {
        if (!scope.isActive) return
        val currentState = uiState.value
        val draftNow = store.get(threadId)
        val isSideChat = triggerCoordinator.isSideChatThread()
        val sideChatCmd = ThreadComposerTriggerCoordinator.parseSideChatSendCommand(draftNow.draftText, isSideChat)
        if (sideChatCmd != null) {
            if (draftNow.attachments.isNotEmpty()) {
                showFeedback(say(ThreadNotice.SIDE_CHAT_FILES, sideChatCmd.alias))
                return
            }
            dispatchSideChatSend(sideChatCmd.prompt, onOpenThread)
            return
        }
        val intercept = resolveComposerSendIntercept(
            text = draftNow.draftText,
            attachmentCount = draftNow.attachments.size,
            usageLimitsOffered = true,
            inThread = !isSideChat,
            boardOffered = chrome.value.hasBoard,
        )
        if (intercept != null) {
            if (intercept !is ComposerSendIntercept.Clear) clearDraftTextPreservingAttachments()
            when (intercept) {
                ComposerSendIntercept.Status -> openStatusSheet()
                ComposerSendIntercept.Board -> if (onOpenBoard != null) onOpenBoard() else showFeedback(ThreadContextUsageCopy.boardUnavailable())
                ComposerSendIntercept.Fork -> runForkAction(onOpenThread)
                ComposerSendIntercept.Clear -> runClearAction(clearAttachments = false)
                ComposerSendIntercept.Usage -> if (onOpenUsage != null) {
                    onOpenUsage()
                } else {
                    openStatusSheet(ThreadContextUsageCopy.usageLoading())
                    launchGuarded(ThreadNotice.USAGE_FAILED) {
                        val summary = loadCompactUsageSummaryForStatus(coreClient) ?: ThreadContextUsageCopy.usageUnavailable()
                        chrome.update { it.copy(statusUsageSummary = summary) }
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
        composerSends.sending()
        val contextRecords = triggerCoordinator.collectContextRecordsForText(reservation.draftText)
        chrome.update { it.copy(feedbackMessage = null) }
        val secrets = ComposerSecretMessage.forThread(triggerCoordinator.resolveEnvironmentAndRawThreadId())
        // The person can write the next message from here on, so it must not name the keys of this one again.
        val onTaken = { triggerCoordinator.clearTrackedContextRecords(); secrets.accepted(reservation.draftText) }
        val handOver = ThreadDraftHandOver(store, threadId, reservation, onReleased = onTaken)
        val job = scope.launch {
            var shouldClearDraft = false
            try {
                val dispatchCtx = resolvedDispatch?.let(::ComposerDispatchModeContext) ?: EmptyCoroutineContext
                val contextCtx = if (contextRecords.isNotEmpty()) ComposerContextWireContext(contextRecords) else EmptyCoroutineContext
                val result = withContext(dispatchCtx + contextCtx + quoteContext(reservation.quote) + handOver) {
                    coreClient.sendMessageWithOptions(
                        threadId = threadId,
                        text = secrets.outgoing(reservation.draftText),
                        selection = selection,
                        attachments = reservation.attachments,
                    )
                }
                shouldClearDraft = result == CoreActionResult.Accepted || result is CoreActionResult.QueuedOffline
                if (shouldClearDraft && !handOver.isReleased) onTaken()
                // A bubble that says "Sending" explains a slow upload already.
                val isUploading = handOver.isReleased && result is CoreActionResult.QueuedOffline && !uiState.value.isOffline
                if (!isUploading) showSendResult(result, actionResultFeedback(result))
            } catch (cancelled: CancellationException) {
                shouldClearDraft = handOver.isAccepted
                if (shouldClearDraft && !handOver.isReleased) onTaken()
                throw cancelled
            } catch (error: Throwable) {
                showFeedback(say(ThreadNotice.SEND_FAILED))
            } finally {
                if (!shouldClearDraft) composerSends.forget()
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

    /** Answers the open approval with the typed word. The draft goes only when the computer took it; [otherwise] may still use it. */
    internal fun answerApproval(shown: PendingApproval, isStillOpen: () -> Boolean, otherwise: () -> Boolean) {
        val reservation = store.tryReserveSend(threadId) ?: return
        chrome.update { it.copy(feedbackMessage = null) }
        scope.launch {
            var answer: TypedApprovalAnswer = TypedApprovalAnswer.Refused("")
            try { answer = ThreadTypedApproval.answer(coreClient, threadId, reservation.draftText, shown, isStillOpen) }
            catch (cancelled: CancellationException) { throw cancelled } catch (_: Exception) { /* Refused, and said so below. */ }
            finally { store.finishSend(threadId, reservation, clearDraftIfUnchanged = answer == TypedApprovalAnswer.Sent) }
            when (val it = answer) {
                TypedApprovalAnswer.Sent -> Unit
                TypedApprovalAnswer.NeedsTap -> if (!otherwise()) showApprovalNeedsTap()
                TypedApprovalAnswer.CardChanged -> showFeedback(resolveComposerText(ComposerAttachText.Res(R.string.b24m_approval_changed)))
                is TypedApprovalAnswer.Refused -> showFeedback(it.message.ifBlank { say(ThreadNotice.GENERIC) })
            }
        }.invokeOnCompletion { cause -> if (cause != null) store.finishSend(threadId, reservation, clearDraftIfUnchanged = false) }
    }

    private fun dispatchSideChatSend(
        prompt: String?,
        onOpenThread: ((String) -> Unit)?,
        clearDraftOnSuccess: Boolean = true,
    ) {
        val ext = coreClient as? ThreadExtendedActionsClient ?: return showFeedback(say(ThreadNotice.SIDE_CHAT_UNSUPPORTED))
        val reservation = store.tryReserveSend(threadId) ?: return
        val records = prompt?.let(triggerCoordinator::collectContextRecordsForText).orEmpty()
        chrome.update { it.copy(dismissedPopoverTrigger = null, feedbackMessage = null) }
        val job = scope.launch {
            var shouldClearDraft = false
            try {
                val ctx = if (records.isNotEmpty()) ComposerContextWireContext(records) else EmptyCoroutineContext
                val (res, createdId) = withContext(ctx) { ext.openSideChat(threadId, prompt) }
                if (res == CoreActionResult.Accepted && !createdId.isNullOrBlank()) {
                    shouldClearDraft = clearDraftOnSuccess
                    if (clearDraftOnSuccess) triggerCoordinator.clearTrackedContextRecords()
                    onOpenThread?.invoke(createdId)
                } else {
                    handleActionResult(res)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                showFeedback(say(ThreadNotice.SIDE_CHAT_FAILED))
            } finally {
                store.finishSend(threadId, reservation, clearDraftIfUnchanged = shouldClearDraft)
            }
        }
        job.invokeOnCompletion { cause -> if (cause != null) store.finishSend(threadId, reservation, clearDraftIfUnchanged = false) }
    }

    /** Sends the pick, or holds it while the running turn belongs to another provider. */
    fun updateComposerSelection(selection: ComposerSelection) {
        val state = uiState.value
        if (modelSwitchHold.holds(selection, state.composerSelection, state.isStreaming)) return dismissModelPicker()
        applyComposerSelection(selection)
    }

    private fun applyComposerSelection(selection: ComposerSelection) {
        launchGuarded(ThreadNotice.MODEL_FAILED) {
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
                    feedbackMessage = if (nextPhase == ThreadRunStopPhase.UNRESPONSIVE) unresponsiveMessage() else it.feedbackMessage,
                )
            }
            stopEscalationJob?.cancel()
            if (priorPhase == ThreadRunStopPhase.NONE) {
                stopEscalationJob = scope.launch {
                    if (stopUnresponsiveDelayMs > 0L) delay(stopUnresponsiveDelayMs)
                    if (uiState.value.isStreaming && streamingTurnEpoch == epoch && chrome.value.runStopPhase == ThreadRunStopPhase.STOPPING) {
                        chrome.update { it.copy(runStopPhase = ThreadRunStopPhase.UNRESPONSIVE, feedbackMessage = unresponsiveMessage()) }
                    }
                }
            }
        }
        launchGuarded(ThreadNotice.STOP_FAILED) { ComposerCopy.formatActionError(coreClient.stopThreadRun(threadId))?.let(::showFeedback) }
    }

    /** Hard-stops an unresponsive run via `orchestration_change` `force_stop` (`P1-D2`). */
    fun forceStopRun(runId: String? = null, reason: String? = null) = runReservedAction(
        actionId = FORCE_STOP_ACTION_ID,
        onBeforeLaunch = { stopEscalationJob?.cancel(); chrome.update { it.copy(isForceStopping = true, feedbackMessage = null) } },
        onAbort = { chrome.update { it.copy(isForceStopping = false) } },
    ) {
        val targetRunId = runId ?: uiState.value.runBoundaries.lastOrNull()?.runId
            ?: uiState.value.items.firstOrNull { !it.runId.isNullOrBlank() }?.runId
        try {
            val result = dispatchThreadForceStop(coreClient, threadId, targetRunId, reason)
            if (result == CoreActionResult.Accepted) {
                chrome.update { it.copy(isForceStopping = false, runStopPhase = ThreadRunStopPhase.NONE, feedbackMessage = say(ThreadNotice.FORCE_STOP_REQUESTED)) }
            } else {
                chrome.update { it.copy(isForceStopping = false) }
                handleActionResult(result)
            }
            actionResultError(result)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            say(ThreadNotice.FORCE_STOP_FAILED)
                .also { msg -> chrome.update { it.copy(isForceStopping = false, feedbackMessage = msg) } }
        }
    }

    fun retryOutbox(outboxId: String) = runReservedAction(actionId = outboxId) {
        try {
            coreClient.retryOutboxItem(threadId, outboxId).also { showSendResult(it, ComposerCopy.formatActionError(it)) }.let(::actionResultError)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) { say(ThreadNotice.RETRY_FAILED).also(::showFeedback) }
    }

    fun cancelOutbox(outboxId: String) = runReservedAction(actionId = outboxId) {
        try {
            handleActionResult(coreClient.cancelOutboxItem(threadId, outboxId))
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) { showFeedback(say(ThreadNotice.CANCEL_FAILED)) }
        null
    }

    fun editPending(outboxId: String) {
        val item = uiState.value.outbox.firstOrNull { it.id == outboxId } ?: return
        if (item.status == OutboxStatus.SENDING || item.isCreation) return
        runReservedAction(actionId = outboxId) {
            var removed = false
            var before: ThreadDraftEntry? = null
            var refused: ThreadNotice? = null
            val merged = store.mutate(threadId) { current -> before = current; mergePendingEditDraft(current, item.copy(text = ComposerContextDisplay.forDraft(item.text)), MAX_COMPOSER_ATTACHMENTS) ?: run { refused = if (current.holdsAnotherQuote(item)) ThreadNotice.EDIT_QUOTE else ThreadNotice.EDIT_FILES; current } }
            refused?.let { showFeedback(say(it)); return@runReservedAction null }
            try { handleActionResult(withContext(NonCancellable) { coreClient.cancelOutboxItem(threadId, outboxId).also { removed = it == CoreActionResult.Accepted } }) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (error: Throwable) { showFeedback(say(ThreadNotice.EDIT_FAILED)) }
            finally { if (!removed) store.mutate(threadId) { c -> if (c.draftRevision == merged.draftRevision) c.copy(draftText = before!!.draftText, attachments = before!!.attachments, quote = before!!.quote, draftRevision = c.draftRevision + 1) else c } }
            null
        }
    }

    fun markScrolledToBottom() { if (uiState.value.unreadBelowCount > 0) launchGuarded(ThreadNotice.UNREAD_FAILED) { coreClient.clearThreadUnreadBelow(threadId) } }
    fun dismissFeedback() = chrome.update { it.copy(feedbackMessage = null) }
    fun clearResendSwitchFeedback() = chrome.update { c -> if (ThreadHeldInputsParser.isResendSwitchBlockerMessage(c.feedbackMessage)) c.copy(feedbackMessage = null) else c }
    private fun runReservedAction(actionId: String, onBeforeLaunch: () -> Unit = {}, onAbort: () -> Unit = {}, block: suspend () -> String?) {
        if (!scope.isActive) return
        val reservation = store.tryReserveAction(threadId, actionId) ?: return
        onBeforeLaunch()
        val job = scope.launch {
            var actionError: String? = null
            try { actionError = block()?.let(::plain) } finally { store.finishAction(threadId, reservation, actionError) }
        }
        job.invokeOnCompletion { cause ->
            if (cause != null) { onAbort(); store.releaseInFlightAction(threadId, reservation.actionId, reservation.token) }
        }
    }
    private fun launchGuarded(failure: ThreadNotice, block: suspend () -> Unit) {
        scope.launch {
            try { block() } catch (cancelled: CancellationException) { throw cancelled } catch (_: Throwable) { showFeedback(say(failure)) }
        }
    }
    private fun handleActionResult(result: CoreActionResult) = chrome.update { it.copy(feedbackMessage = ComposerCopy.formatActionError(result)) }
    private fun unresponsiveMessage() = say(if (forceStopAdvertised()) ThreadNotice.STOP_UNRESPONSIVE_FORCE else ThreadNotice.STOP_UNRESPONSIVE)
    private fun say(notice: ThreadNotice, vararg args: Any) = resolveComposerText(ComposerAttachText.Res(notice.id, args.toList()))
    private fun plain(message: String) = ThreadNoticeText.clean(message) { say(ThreadNotice.GENERIC) }

    /** Shows how a send went. A message that has to wait says so in its own row, so the notice is only for the time before that row is there. */
    private fun showSendResult(result: CoreActionResult, message: String?) {
        queuedNoticeJob?.cancel()
        val shown = when {
            result !is CoreActionResult.QueuedOffline -> message
            threadFlow.value.showsOutboxItem(result.outboxId) -> null
            else -> result.message.takeIf(OutboxCopy::saysSaved) ?: say(ThreadNotice.QUEUED)
        }
        chrome.update { it.copy(feedbackMessage = shown) }
        if (result is CoreActionResult.QueuedOffline && shown != null) queuedNoticeJob = scope.launch {
            threadFlow.first { it.showsOutboxItem(result.outboxId) }
            chrome.update { if (it.feedbackMessage == shown) it.copy(feedbackMessage = null) else it }
        }
    }

    private companion object {
        const val RETRY_LOAD_ACTION_ID = "__thread_retry_load__"
        const val FORCE_STOP_ACTION_ID = "__thread_force_stop__"
        const val DEFAULT_STOP_UNRESPONSIVE_DELAY_MS = 5_000L
        const val MAX_COMPOSER_ATTACHMENTS = 100
    }
}
