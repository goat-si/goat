package si.goat.mobile.features.threads.detail

import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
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
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.openApprovals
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
) {
    private val store: ThreadDraftStore = draftStore ?: ThreadDraftStore()

    private data class CacheInvalidation(
        val seq: Long,
        val reason: String,
    )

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
        val feedbackMessage: String? = null,
        val isRetryingLoad: Boolean = false,
        val loadErrorMessage: String? = null,
        val dismissedPopoverTrigger: ActiveTriggerQuery? = null,
        val hasBoard: Boolean = false,
        val liveMentionSuggestions: List<ComposerSuggestion> = emptyList(),
    )

    private val chrome = MutableStateFlow(EphemeralChromeState())
    private var mentionSearchJob: Job? = null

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
                snapshotSuggestions = effectiveSnapshot?.suggestions.orEmpty(),
                liveSuggestions = chromeState.liveMentionSuggestions,
                workspaceThreads = coreClient.workspace.value.threads,
                availableModels = effectiveSnapshot?.availableModels.orEmpty(),
            )
        } else {
            emptyList()
        }
        val suggestions = if (popoverActive) {
            filterComposerSuggestions(
                suggestions = mergedSuggestions,
                activeTrigger = trigger,
            )
        } else {
            emptyList()
        }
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
        val presentationRows = if (!includeLegacyPresentationRows) {
            emptyList()
        } else {
            val key = LegacyPresentationKey(
                items = items,
                runBoundaries = runBoundaries,
                isStreaming = isStreaming,
                expandedRunFoldIds = draft.expandedRunFoldIds,
                expandedWorkGroupIds = draft.expandedWorkGroupIds,
                expandedSubagentGroupIds = draft.expandedSubagentGroupIds,
                expandedToolCallIds = draft.expandedToolCallIds,
            )
            if (key == cachedPresentationKey) {
                cachedPresentationRows
            } else {
                presentationProjectionCountForTests += 1
                buildThreadFeedPresentation(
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
        }
        val subagentPill = if (cachedSubagentItems === items || cachedSubagentItems == items) {
            cachedSubagentPill
        } else {
            deriveThreadSubagentPill(items).also {
                cachedSubagentItems = items
                cachedSubagentPill = it
            }
        }
        val feedLoadState = resolveFeedLoadState(
            effectiveSnapshot = effectiveSnapshot,
            cacheInvalidationReason = if (cacheInvalidated) cacheInvalidationReason else null,
            connectionState = connectionState,
            isRetryingLoad = chromeState.isRetryingLoad,
            explicitLoadError = chromeState.loadErrorMessage,
        )

        ThreadUiState(
            threadId = threadId,
            title = effectiveSnapshot?.title ?: "Thread",
            environmentName = effectiveSnapshot?.environmentName.orEmpty(),
            modelLabel = effectiveSnapshot?.modelLabel.orEmpty(),
            isStreaming = isStreaming,
            isOffline = liveSnapshot?.isOffline ?: (effectiveSnapshot != null),
            isSending = draft.isSending,
            items = items,
            unreadBelowCount = effectiveSnapshot?.unreadBelowCount ?: 0,
            outbox = effectiveSnapshot?.outbox.orEmpty(),
            draftText = draft.draftText,
            attachments = draft.attachments,
            composerSelection = effectiveSnapshot?.composerSelection ?: ComposerSelection(),
            availableModels = effectiveSnapshot?.availableModels.orEmpty(),
            activeTrigger = trigger,
            autocompleteSuggestions = suggestions,
            popoverState = popoverState,
            expandedToolCallIds = draft.expandedToolCallIds,
            expandedRunFoldIds = draft.expandedRunFoldIds,
            expandedWorkGroupIds = draft.expandedWorkGroupIds,
            expandedSubagentGroupIds = draft.expandedSubagentGroupIds,
            runBoundaries = runBoundaries,
            presentationRows = presentationRows,
            subagentPill = subagentPill,
            showModelPickerSheet = chromeState.showModelPickerSheet,
            showAttachPickerSheet = chromeState.showAttachPickerSheet,
            feedbackMessage = chromeState.feedbackMessage,
            hasSnapshot = effectiveSnapshot != null,
            hasPendingApproval = effectiveSnapshot?.openApprovals()?.isNotEmpty() == true,
            localWorkspaceAvailable = threadLocalWorkspaceAvailable(effectiveSnapshot),
            projectName = effectiveSnapshot?.projectName.orEmpty(),
            inFlightActionIds = draft.inFlightActionIds,
            actionErrors = draft.actionErrors,
            feedLoadState = feedLoadState,
        )
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = run {
            val initialDraft = store.get(threadId)
            val initialLoadState = resolveFeedLoadState(
                effectiveSnapshot = null,
                cacheInvalidationReason = null,
                connectionState = coreClient.workspace.value.connectionState,
                isRetryingLoad = false,
                explicitLoadError = null,
            )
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
                feedLoadState = initialLoadState,
            )
        },
    )

    /**
     * Reactively clears the retained snapshot (for confirmed thread deletion or host switch) and
     * transitions [uiState] immediately when the live stream is absent.
     */
    fun invalidateCachedSnapshot(reason: String = "Thread is no longer available.") {
        invalidation.value = CacheInvalidation(
            seq = invalidationSeq.incrementAndGet(),
            reason = reason,
        )
    }

    /** Transitions an unresolved initial load from Loading into an explicit retryable Error state. */
    fun markInitialLoadFailed(reason: String = "Timed out waiting for thread snapshot.") {
        if (uiState.value.hasSnapshot) return
        chrome.update { it.copy(isRetryingLoad = false, loadErrorMessage = reason) }
    }

    fun updateDraftText(value: String) {
        chrome.update { it.copy(feedbackMessage = null, dismissedPopoverTrigger = null) }
        store.mutate(threadId) { current ->
            current.copy(
                draftText = value,
                draftRevision = current.draftRevision + 1L,
            )
        }
        refreshLiveMentionSuggestions(detectActiveComposerTrigger(value))
    }

    private fun refreshLiveMentionSuggestions(trigger: ActiveTriggerQuery?) {
        mentionSearchJob?.cancel()
        mentionSearchJob = null
        if (trigger == null || trigger.trigger != SuggestionTrigger.MENTION) {
            if (chrome.value.liveMentionSuggestions.isNotEmpty()) {
                chrome.update { it.copy(liveMentionSuggestions = emptyList()) }
            }
            return
        }
        val query = trigger.query.removePrefix("file:").trim()
        if (query.isEmpty()) {
            if (chrome.value.liveMentionSuggestions.isNotEmpty()) {
                chrome.update { it.copy(liveMentionSuggestions = emptyList()) }
            }
            return
        }
        mentionSearchJob = scope.launch {
            val res = runCatching { coreClient.searchFiles(threadId, query, limit = 15) }.getOrNull()
            if (res is CoreValueResult.Success) {
                val mapped = res.value.map { match ->
                    val name = match.path.substringAfterLast('/')
                    ComposerSuggestion(
                        id = "file:${match.path}",
                        trigger = SuggestionTrigger.MENTION,
                        insertText = "@file:${match.path} ",
                        title = name.ifBlank { match.path },
                        subtitle = match.path,
                    )
                }
                chrome.update { it.copy(liveMentionSuggestions = mapped) }
            }
        }
    }

    private fun mergeLiveComposerSuggestions(
        snapshotSuggestions: List<ComposerSuggestion>,
        liveSuggestions: List<ComposerSuggestion>,
        workspaceThreads: List<si.goat.mobile.core.models.ThreadSummary>,
        availableModels: List<si.goat.mobile.features.threads.ComposerModelOption>,
    ): List<ComposerSuggestion> {
        val out = LinkedHashMap<String, ComposerSuggestion>()
        for (s in snapshotSuggestions) out[s.id] = s
        for (s in liveSuggestions) out.putIfAbsent(s.id, s)
        for (t in workspaceThreads.take(20)) {
            if (t.id == threadId) continue
            out.putIfAbsent(
                "thread:${t.id}",
                ComposerSuggestion(
                    id = "thread:${t.id}",
                    trigger = SuggestionTrigger.MENTION,
                    insertText = "@thread:${t.id} ",
                    title = t.title,
                    subtitle = t.projectName.ifBlank { t.environmentName },
                ),
            )
            if (t.pullRequestNumber != null) {
                val prNum = t.pullRequestNumber
                out.putIfAbsent(
                    "pr:$prNum",
                    ComposerSuggestion(
                        id = "pr:$prNum",
                        trigger = SuggestionTrigger.PULL_REQUEST,
                        insertText = "#$prNum ",
                        title = "#$prNum ${t.title}",
                        subtitle = t.pullRequestUrl ?: t.projectName,
                    ),
                )
            }
        }
        for (m in availableModels.take(10)) {
            out.putIfAbsent(
                "model:${m.id}",
                ComposerSuggestion(
                    id = "model:${m.id}",
                    trigger = SuggestionTrigger.MENTION,
                    insertText = "@model:${m.id} ",
                    title = m.label,
                    subtitle = m.provider,
                ),
            )
        }
        return out.values.toList()
    }

    fun dismissPopover() {
        val currentTrigger = uiState.value.activeTrigger ?: return
        chrome.update { it.copy(dismissedPopoverTrigger = currentTrigger) }
    }

    fun selectPopoverRow(
        row: ComposerPopoverRow,
        onOpenBoard: (() -> Unit)? = null,
        onOpenThread: ((String) -> Unit)? = null,
    ) {
        chrome.update { it.copy(feedbackMessage = null, dismissedPopoverTrigger = null) }
        if (row.action != null) {
            store.mutate(threadId) { current ->
                val trigger = detectActiveComposerTrigger(current.draftText)
                val nextDraft = if (trigger != null) {
                    current.draftText.substring(0, trigger.startIndex)
                } else {
                    current.draftText
                }
                current.copy(
                    draftText = nextDraft,
                    draftRevision = current.draftRevision + 1L,
                )
            }
            when (row.action) {
                ComposerTriggerAction.OPEN_MODEL_PICKER -> openModelPicker()
                ComposerTriggerAction.OPEN_STATUS -> {
                    val state = uiState.value
                    val modeText = state.composerSelection.mode.takeIf { it.isNotBlank() }?.let { " · $it" }.orEmpty()
                    val effortText = state.composerSelection.effort.takeIf { it.isNotBlank() }?.let { " · $it" }.orEmpty()
                    val conn = if (state.isOffline) "Offline" else "Connected"
                    showFeedback("${state.composerSelection.modelLabel}$effortText$modeText · $conn")
                }
                ComposerTriggerAction.OPEN_BOARD -> onOpenBoard?.invoke()
                ComposerTriggerAction.SET_PLAN_MODE -> {
                    updateComposerSelection(uiState.value.composerSelection.copy(mode = "Plan"))
                }
                ComposerTriggerAction.SET_DEFAULT_MODE -> {
                    val defaultMode = uiState.value.availableModels
                        .firstOrNull { it.id == uiState.value.composerSelection.modelId }
                        ?.modes?.firstOrNull() ?: "Code"
                    updateComposerSelection(uiState.value.composerSelection.copy(mode = defaultMode))
                }
                ComposerTriggerAction.FORK -> {
                    launchGuarded("Could not fork thread.") {
                        val listActions = coreClient as? ThreadsListActionsClient
                        val (res, newThreadId) = if (listActions != null) {
                            listActions.forkThread(threadId, newWorktree = false)
                        } else {
                            val latestMsgId = uiState.value.items.firstOrNull()?.id.orEmpty()
                            if (latestMsgId.isNotEmpty()) {
                                coreClient.forkThreadFromMessage(threadId, latestMsgId)
                            } else {
                                CoreActionResult.Unavailable("Connect to a live host to fork this thread.") to null
                            }
                        }
                        handleActionResult(res)
                        if (res == CoreActionResult.Accepted && !newThreadId.isNullOrBlank()) {
                            onOpenThread?.invoke(newThreadId)
                        }
                    }
                }
                ComposerTriggerAction.CLEAR -> {
                    store.mutate(threadId) { it.copy(draftText = "", attachments = emptyList(), draftRevision = it.draftRevision + 1L) }
                    val ext = coreClient as? ThreadExtendedActionsClient
                    if (ext != null) {
                        launchGuarded("Could not clear session.") {
                            val res = ext.clearThreadSession(threadId)
                            if (res == CoreActionResult.Accepted) {
                                showFeedback("Session cleared.")
                            } else {
                                handleActionResult(res)
                            }
                        }
                    } else {
                        showFeedback("Composer cleared.")
                    }
                }
            }
            return
        }
        store.mutate(threadId) { current ->
            val trigger = detectActiveComposerTrigger(current.draftText)
            val nextDraft = if (trigger != null) {
                current.draftText.substring(0, trigger.startIndex) + row.insertText
            } else {
                current.draftText + row.insertText
            }
            current.copy(
                draftText = nextDraft,
                draftRevision = current.draftRevision + 1L,
            )
        }
    }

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
            val next = if (existing.startsWith("/side ") || existing.startsWith("/btw ")) {
                current.draftText
            } else if (existing.isEmpty()) {
                "/side "
            } else {
                "/side $existing"
            }
            current.copy(draftText = next, draftRevision = current.draftRevision + 1L)
        }
    }

    fun showFeedback(message: String) {
        chrome.update { it.copy(feedbackMessage = message) }
    }

    fun setHasBoard(available: Boolean) {
        chrome.update { if (it.hasBoard == available) it else it.copy(hasBoard = available) }
    }

    fun applySuggestion(suggestion: ComposerSuggestion) {
        chrome.update { it.copy(feedbackMessage = null) }
        store.mutate(threadId) { current ->
            val trigger = detectActiveComposerTrigger(current.draftText)
            val nextDraft = if (trigger != null) {
                current.draftText.substring(0, trigger.startIndex) + suggestion.insertText
            } else {
                current.draftText + suggestion.insertText
            }
            current.copy(
                draftText = nextDraft,
                draftRevision = current.draftRevision + 1L,
            )
        }
    }

    fun openModelPicker() {
        if (!uiState.value.hasSnapshot || uiState.value.availableModels.isEmpty()) return
        chrome.update { it.copy(showModelPickerSheet = true) }
    }

    fun dismissModelPicker() {
        chrome.update { it.copy(showModelPickerSheet = false) }
    }

    fun openAttachPicker() {
        if (!uiState.value.hasSnapshot) return
        chrome.update { it.copy(showAttachPickerSheet = true) }
    }

    fun dismissAttachPicker() {
        chrome.update { it.copy(showAttachPickerSheet = false) }
    }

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
            val remaining = (MAX_COMPOSER_ATTACHMENTS - current.attachments.size).coerceAtLeast(0)
            val accepted = newAttachments.take(remaining)
            rejected = (newAttachments.size - accepted.size).coerceAtLeast(0)
            if (accepted.isEmpty()) return@mutate current
            current.appendDraftFiles(accepted)
        }
        return rejected
    }

    fun removeAttachment(attachmentId: String) {
        store.mutate(threadId) { current ->
            current.copy(
                attachments = current.attachments.filterNot { it.id == attachmentId },
                draftRevision = current.draftRevision + 1L,
            )
        }
    }

    fun toggleToolCallExpanded(itemId: String) {
        store.mutate(threadId) { current ->
            val next = if (itemId in current.expandedToolCallIds) {
                current.expandedToolCallIds - itemId
            } else {
                current.expandedToolCallIds + itemId
            }
            current.copy(expandedToolCallIds = next)
        }
    }

    fun toggleRunFold(foldId: String) {
        store.mutate(threadId) { current ->
            val next = if (foldId in current.expandedRunFoldIds) {
                current.expandedRunFoldIds - foldId
            } else {
                current.expandedRunFoldIds + foldId
            }
            current.copy(expandedRunFoldIds = next)
        }
    }

    fun toggleWorkGroup(groupId: String) {
        store.mutate(threadId) { current ->
            val next = if (groupId in current.expandedWorkGroupIds) {
                current.expandedWorkGroupIds - groupId
            } else {
                current.expandedWorkGroupIds + groupId
            }
            current.copy(expandedWorkGroupIds = next)
        }
    }

    fun toggleSubagentGroup(groupId: String) {
        store.mutate(threadId) { current ->
            val next = if (groupId in current.expandedSubagentGroupIds) {
                current.expandedSubagentGroupIds - groupId
            } else {
                current.expandedSubagentGroupIds + groupId
            }
            current.copy(expandedSubagentGroupIds = next)
        }
    }

    /**
     * Expands the enclosing [ThreadFeedPresentationRow.RunFold] (if folded) and the latest turn's
     * [ThreadFeedPresentationRow.SubagentGroup] in one atomic state update so tapping the floating
     * subagents capsule reveals the subagents immediately. Returns the target subagent group's
     * `stableKey` so the caller can scroll to it.
     */
    fun revealLatestSubagents(): String? {
        val state = uiState.value
        val latestSubagentItem = state.items.firstOrNull { it.subagent != null } ?: return null
        val targetRunId = latestSubagentItem.runId
        // Find the group anchor (earliest contiguous subagent item in the same run in chronological order).
        val chrono = state.items.asReversed()
        val latestIdx = chrono.indexOfLast { it.subagent != null }
        if (latestIdx < 0) return null
        var anchorIdx = latestIdx
        while (anchorIdx > 0 && chrono[anchorIdx - 1].subagent != null && chrono[anchorIdx - 1].runId == targetRunId) {
            anchorIdx -= 1
        }
        val groupId = "sub:${chrono[anchorIdx].id}"

        // Find any enclosing RunFold matching this turn if currently collapsed.
        val foldToExpand = state.presentationRows
            .filterIsInstance<ThreadFeedPresentationRow.RunFold>()
            .firstOrNull { !it.expanded && (targetRunId == null || it.runId == targetRunId) }
            ?.foldId

        store.mutate(threadId) { current ->
            current.copy(
                expandedRunFoldIds = if (foldToExpand != null) {
                    current.expandedRunFoldIds + foldToExpand
                } else {
                    current.expandedRunFoldIds
                },
                expandedSubagentGroupIds = current.expandedSubagentGroupIds + groupId,
            )
        }
        return "subagent-group:$groupId"
    }

    /**
     * Retries loading/syncing the thread snapshot without clearing any already-rendered feed items.
     * If refresh succeeds yet the snapshot remains unavailable, transitions explicitly to Error.
     */
    fun retryLoad() {
        if (!scope.isActive) return
        val reservation = store.tryReserveAction(threadId, RETRY_LOAD_ACTION_ID) ?: return
        chrome.update { it.copy(isRetryingLoad = true, loadErrorMessage = null, feedbackMessage = null) }

        val job = scope.launch {
            var loadError: String? = null
            try {
                when (val result = coreClient.refreshWorkspace()) {
                    CoreActionResult.Accepted -> {
                        val live = coreClient.observeThread(threadId).value
                        val retained = retainedSnapshot.takeUnless { cacheInvalidated }
                        loadError = if (live == null && retained == null) {
                            "Thread snapshot is unavailable."
                        } else {
                            null
                        }
                    }
                    is CoreActionResult.QueuedOffline -> {
                        loadError = result.message
                    }
                    is CoreActionResult.Unavailable -> {
                        loadError = result.reason
                    }
                    is CoreActionResult.Rejected -> {
                        loadError = result.message
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "LoadError"
                loadError = "Could not load thread ($category)."
            } finally {
                chrome.update {
                    it.copy(
                        isRetryingLoad = false,
                        loadErrorMessage = loadError,
                        feedbackMessage = loadError ?: it.feedbackMessage,
                    )
                }
                store.finishAction(threadId, reservation)
            }
        }
        job.invokeOnCompletion { cause ->
            if (cause != null) {
                chrome.update { it.copy(isRetryingLoad = false) }
                store.releaseInFlightAction(threadId, reservation.actionId, reservation.token)
            }
        }
    }

    fun clearActionError(actionId: String) {
        store.setActionError(threadId, actionId, null)
    }

    /**
     * Atomically reserves one shared per-thread send slot in [ThreadDraftStore] tagged with the
     * current `draftRevision` and unique token.
     */
    fun sendMessage() {
        if (!scope.isActive) return
        // The contract rejects the turn otherwise (chatAttachment.ts:208-225); the draft and attachments stay.
        providerAttachmentLimitError(uiState.value.attachments)?.let { limitError ->
            chrome.update { it.copy(feedbackMessage = resolveComposerText(limitError)) }
            return
        }
        val reservation = store.tryReserveSend(threadId) ?: return
        val selection = uiState.value.composerSelection
        chrome.update { it.copy(feedbackMessage = null) }

        val job = scope.launch {
            var shouldClearDraft = false
            try {
                when (
                    val result = coreClient.sendMessageWithOptions(
                        threadId = threadId,
                        text = reservation.draftText,
                        selection = selection,
                        attachments = reservation.attachments,
                    )
                ) {
                    CoreActionResult.Accepted -> {
                        shouldClearDraft = true
                        chrome.update { it.copy(feedbackMessage = null) }
                    }
                    is CoreActionResult.QueuedOffline -> {
                        shouldClearDraft = true
                        chrome.update { it.copy(feedbackMessage = result.message) }
                    }
                    is CoreActionResult.Unavailable -> {
                        chrome.update { it.copy(feedbackMessage = result.reason) }
                    }
                    is CoreActionResult.Rejected -> {
                        chrome.update { it.copy(feedbackMessage = result.message) }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "SendError"
                chrome.update {
                    it.copy(feedbackMessage = "Could not send message ($category). Draft preserved.")
                }
            } finally {
                store.finishSend(
                    threadId = threadId,
                    reservation = reservation,
                    clearDraftIfUnchanged = shouldClearDraft,
                )
            }
        }
        job.invokeOnCompletion { cause ->
            if (cause != null) {
                store.finishSend(
                    threadId = threadId,
                    reservation = reservation,
                    clearDraftIfUnchanged = false,
                )
            }
        }
    }

    fun updateComposerSelection(selection: ComposerSelection) {
        launchGuarded("Could not update model selection.") {
            val result = coreClient.updateComposerSelection(threadId, selection)
            chrome.update { it.copy(showModelPickerSheet = false) }
            handleActionResult(result)
        }
    }

    fun stopRun() {
        launchGuarded("Could not stop active run.") {
            handleActionResult(coreClient.stopThreadRun(threadId))
        }
    }

    fun retryOutbox(outboxId: String) {
        if (!scope.isActive) return
        val reservation = store.tryReserveAction(threadId, outboxId) ?: return
        val job = scope.launch {
            var actionError: String? = null
            try {
                val result = coreClient.retryOutboxItem(threadId, outboxId)
                actionError = when (result) {
                    CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> null
                    is CoreActionResult.Unavailable -> result.reason
                    is CoreActionResult.Rejected -> result.message
                }
                handleActionResult(result)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "ActionError"
                actionError = "Could not retry queued message ($category)"
                chrome.update { it.copy(feedbackMessage = actionError) }
            } finally {
                store.finishAction(threadId, reservation, actionError)
            }
        }
        job.invokeOnCompletion { cause ->
            if (cause != null) {
                store.releaseInFlightAction(threadId, reservation.actionId, reservation.token)
            }
        }
    }

    fun cancelOutbox(outboxId: String) {
        if (!scope.isActive) return
        val reservation = store.tryReserveAction(threadId, outboxId) ?: return
        val job = scope.launch {
            try {
                handleActionResult(coreClient.cancelOutboxItem(threadId, outboxId))
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "ActionError"
                chrome.update { it.copy(feedbackMessage = "Could not cancel queued message ($category)") }
            } finally {
                store.finishAction(threadId, reservation)
            }
        }
        job.invokeOnCompletion { cause ->
            if (cause != null) {
                store.releaseInFlightAction(threadId, reservation.actionId, reservation.token)
            }
        }
    }

    fun editPending(outboxId: String) {
        if (!scope.isActive) return
        val item = uiState.value.outbox.firstOrNull { it.id == outboxId } ?: return
        if (item.status == si.goat.mobile.features.threads.OutboxStatus.SENDING || item.isCreation) return
        val reservation = store.tryReserveAction(threadId, outboxId) ?: return
        val job = scope.launch {
            var removed = false
            var before: ThreadDraftEntry? = null
            var tooManyAttachments = false
            val merged = store.mutate(threadId) { current ->
                before = current
                val text = when {
                    item.text.isEmpty() -> current.draftText
                    current.draftText.isEmpty() -> item.text
                    current.draftText == item.text || current.draftText.endsWith("\n\n${item.text}") ->
                        current.draftText
                    else -> "${current.draftText}\n\n${item.text}"
                }
                val attachments = item.attachments.filterNot { it in current.attachments }
                if (current.attachments.size + attachments.size > MAX_COMPOSER_ATTACHMENTS) {
                    tooManyAttachments = true
                    current
                } else {
                    current.appendDraftFiles(attachments).copy(draftText = text)
                }
            }
            if (tooManyAttachments) {
                chrome.update {
                    it.copy(feedbackMessage = "Remove attachments from the composer before editing this message.")
                }
                store.finishAction(threadId, reservation)
                return@launch
            }
            try {
                val result = withContext(NonCancellable) {
                    coreClient.cancelOutboxItem(threadId, outboxId).also {
                        removed = it == CoreActionResult.Accepted
                    }
                }
                handleActionResult(result)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "ActionError"
                chrome.update { it.copy(feedbackMessage = "Could not edit queued message ($category)") }
            } finally {
                if (!removed) {
                    store.mutate(threadId) { current ->
                        if (current.draftRevision == merged.draftRevision) {
                            current.copy(
                                draftText = before!!.draftText, attachments = before!!.attachments,
                                draftRevision = current.draftRevision + 1,
                            )
                        } else current
                    }
                }
                store.finishAction(threadId, reservation)
            }
        }
        job.invokeOnCompletion { cause ->
            if (cause != null) store.releaseInFlightAction(threadId, reservation.actionId, reservation.token)
        }
    }

    fun markScrolledToBottom() {
        if (uiState.value.unreadBelowCount > 0) {
            launchGuarded("Could not clear unread count.") {
                coreClient.clearThreadUnreadBelow(threadId)
            }
        }
    }

    fun dismissFeedback() {
        chrome.update { it.copy(feedbackMessage = null) }
    }

    private fun resolveFeedLoadState(
        effectiveSnapshot: ThreadDetailSnapshot?,
        cacheInvalidationReason: String?,
        connectionState: CoreConnectionState,
        isRetryingLoad: Boolean,
        explicitLoadError: String?,
    ): ThreadFeedLoadState = when {
        effectiveSnapshot != null -> ThreadFeedLoadState.Ready
        isRetryingLoad -> ThreadFeedLoadState.Loading
        explicitLoadError != null -> ThreadFeedLoadState.Error(explicitLoadError)
        cacheInvalidationReason != null -> ThreadFeedLoadState.Error(cacheInvalidationReason)
        else -> when (connectionState) {
            is CoreConnectionState.Connecting,
            is CoreConnectionState.Reconnecting,
            is CoreConnectionState.Connected,
            -> ThreadFeedLoadState.Loading
            is CoreConnectionState.Unbound -> ThreadFeedLoadState.Error(connectionState.reason)
            CoreConnectionState.Disconnected -> ThreadFeedLoadState.Error(
                "Host disconnected. Retry once the connection is restored.",
            )
            is CoreConnectionState.AuthExpired -> ThreadFeedLoadState.Error(connectionState.message)
            is CoreConnectionState.Error -> ThreadFeedLoadState.Error(connectionState.message)
        }
    }

    private fun launchGuarded(fallbackMessage: String, block: suspend () -> Unit) {
        scope.launch {
            try {
                block()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "ActionError"
                chrome.update { it.copy(feedbackMessage = "$fallbackMessage ($category)") }
            }
        }
    }

    private fun handleActionResult(result: CoreActionResult) {
        when (result) {
            CoreActionResult.Accepted -> chrome.update { it.copy(feedbackMessage = null) }
            is CoreActionResult.QueuedOffline -> chrome.update { it.copy(feedbackMessage = result.message) }
            is CoreActionResult.Unavailable -> chrome.update { it.copy(feedbackMessage = result.reason) }
            is CoreActionResult.Rejected -> chrome.update { it.copy(feedbackMessage = result.message) }
        }
    }

    private companion object {
        const val RETRY_LOAD_ACTION_ID = "__thread_retry_load__"
        const val MAX_COMPOSER_ATTACHMENTS = 100
    }
}
