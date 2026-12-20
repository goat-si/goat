package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.ComposerSuggestion
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.InlineApprovalPayload
import si.goat.mobile.core.InlineDecisionState
import si.goat.mobile.core.ThreadDetailSnapshot
import si.goat.mobile.features.agentawareness.ComposerTriggerAction
import si.goat.mobile.features.composerattach.ComposerAttachText
import si.goat.mobile.features.composerattach.QuestionAttachmentKey
import si.goat.mobile.features.composerattach.otherQuestionsAttachmentCount
import si.goat.mobile.features.composerattach.providerAttachmentLimitError
import java.util.concurrent.ConcurrentHashMap

class ThreadViewModel(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    draftStore: ThreadDraftStore? = null,
    private val biometricGate: ThreadApprovalBiometricGate = FailClosedThreadApprovalBiometricGate(),
    private val biometricPolicy: (InlineApprovalPayload) -> Boolean = ::approvalRequiresBiometric,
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
) {
    private val store: ThreadDraftStore = draftStore ?: ThreadDraftStore()
    private val bridgeOwner = Any()
    private val actionLiveFlows = ConcurrentHashMap<ThreadActionKey, MutableStateFlow<ThreadActionLiveState>>()

    private data class SnapshotCacheState(
        val snapshot: ThreadDetailSnapshot? = null,
        val invalidated: Boolean = false,
        val invalidationReason: String? = null,
    )

    /**
     * Reactive retained snapshot cache:
     * - Preserves the last loaded snapshot across transient disconnects/action failures so rows
     *   are never wiped when `observeThread` briefly emits `null`.
     * - Observed directly by [uiState] so [invalidateCachedSnapshot] immediately updates the feed
     *   and distinguishes confirmed removal from transient disconnect.
     */
    private val snapshotCache = MutableStateFlow(SnapshotCacheState())

    private data class EphemeralChromeState(
        val showModelPickerSheet: Boolean = false,
        val showAttachPickerSheet: Boolean = false,
        val feedbackMessage: String? = null,
        val isRetryingLoad: Boolean = false,
        val loadErrorMessage: String? = null,
        val dismissedPopoverTrigger: ActiveTriggerQuery? = null,
        val hasBoard: Boolean = false,
    )

    private val chrome = MutableStateFlow(EphemeralChromeState())

    val streamingDelta: StateFlow<String> = coreClient.observeStreamingDelta(threadId)

    val uiState: StateFlow<ThreadUiState> = combine(
        coreClient.observeThread(threadId),
        snapshotCache,
        coreClient.workspace,
        store.observe(threadId),
        chrome,
    ) { liveSnapshot, cacheState, workspaceSnapshot, draft, chromeState ->
        val effectiveSnapshot = when {
            liveSnapshot != null -> {
                if (cacheState.snapshot != liveSnapshot || cacheState.invalidated) {
                    snapshotCache.value = SnapshotCacheState(snapshot = liveSnapshot)
                }
                liveSnapshot
            }
            cacheState.invalidated -> null
            else -> cacheState.snapshot
        }
        val trigger = detectActiveComposerTrigger(draft.draftText)
        val popoverActive = trigger != null && trigger != chromeState.dismissedPopoverTrigger
        val suggestions = if (popoverActive) {
            filterComposerSuggestions(
                suggestions = effectiveSnapshot?.suggestions.orEmpty(),
                activeTrigger = trigger,
            )
        } else {
            emptyList()
        }
        val popoverState = if (popoverActive) {
            buildComposerPopoverState(
                activeTrigger = trigger,
                suggestions = effectiveSnapshot?.suggestions.orEmpty(),
                hasBoard = chromeState.hasBoard,
                offersSideChat = true,
                offersClear = true,
                offersFork = false,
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
        val presentationRows = buildThreadFeedPresentation(
            itemsNewestFirst = items,
            runBoundaries = runBoundaries,
            isStreaming = isStreaming,
            expandedRunFoldIds = draft.expandedRunFoldIds,
            expandedWorkGroupIds = draft.expandedWorkGroupIds,
            expandedSubagentGroupIds = draft.expandedSubagentGroupIds,
            expandedToolCallIds = draft.expandedToolCallIds,
        )
        val subagentPill = deriveThreadSubagentPill(items)
        val feedLoadState = resolveFeedLoadState(
            effectiveSnapshot = effectiveSnapshot,
            cacheInvalidationReason = if (cacheState.invalidated) cacheState.invalidationReason else null,
            connectionState = workspaceSnapshot.connectionState,
            isRetryingLoad = chromeState.isRetryingLoad,
            explicitLoadError = chromeState.loadErrorMessage,
        )
        publishActionLiveStates(effectiveSnapshot, draft)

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
            draftAskAnswers = draft.draftAskAnswers,
            draftQuestionAttachments = draft.draftQuestionAttachments,
            showModelPickerSheet = chromeState.showModelPickerSheet,
            showAttachPickerSheet = chromeState.showAttachPickerSheet,
            feedbackMessage = chromeState.feedbackMessage,
            hasSnapshot = effectiveSnapshot != null,
            localWorkspaceAvailable = threadLocalWorkspaceAvailable(effectiveSnapshot),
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
                draftAskAnswers = initialDraft.draftAskAnswers,
                draftQuestionAttachments = initialDraft.draftQuestionAttachments,
                inFlightActionIds = initialDraft.inFlightActionIds,
                actionErrors = initialDraft.actionErrors,
                feedLoadState = initialLoadState,
            )
        },
    )

    init {
        scope.coroutineContext[Job]?.invokeOnCompletion {
            ThreadActionBridge.unregisterAll(bridgeOwner)
            actionLiveFlows.clear()
        }
    }

    /**
     * Reactively clears the retained snapshot (for confirmed thread deletion or host switch) and
     * transitions [uiState] immediately when the live stream is absent.
     */
    fun invalidateCachedSnapshot(reason: String = "Thread is no longer available.") {
        snapshotCache.value = SnapshotCacheState(
            snapshot = null,
            invalidated = true,
            invalidationReason = reason,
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
    }

    fun dismissPopover() {
        val currentTrigger = uiState.value.activeTrigger ?: return
        chrome.update { it.copy(dismissedPopoverTrigger = currentTrigger) }
    }

    fun selectPopoverRow(
        row: ComposerPopoverRow,
        onOpenBoard: (() -> Unit)? = null,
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
                ComposerTriggerAction.FORK -> showFeedback("Use /fork when connected to a live host.")
                ComposerTriggerAction.CLEAR -> {
                    store.mutate(threadId) { it.copy(draftText = "", attachments = emptyList(), draftRevision = it.draftRevision + 1L) }
                    showFeedback("Composer cleared.")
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

    fun prepareSideChat() {
        chrome.update { it.copy(feedbackMessage = null, dismissedPopoverTrigger = null) }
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
        store.mutate(threadId) { current ->
            val seq = current.nextAttachmentSeq
            current.copy(
                attachments = current.attachments + ComposerAttachment(
                    id = "att-$seq",
                    name = name,
                    kind = kind,
                    sizeLabel = sizeLabel,
                ),
                nextAttachmentSeq = seq + 1,
                draftRevision = current.draftRevision + 1L,
            )
        }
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
            val existingIds = current.attachments.mapTo(HashSet()) { it.id }
            var seq = current.nextAttachmentSeq
            val normalized = accepted.map { item ->
                val uniqueId = if (item.id.isBlank() || item.id in existingIds) {
                    "att-${seq++}"
                } else {
                    item.id
                }
                existingIds += uniqueId
                item.copy(id = uniqueId)
            }
            current.copy(
                attachments = current.attachments + normalized,
                nextAttachmentSeq = seq,
                draftRevision = current.draftRevision + 1L,
            )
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

    fun updateComposerSelection(selection: ComposerSelection) {
        launchGuarded("Could not update model selection.") {
            val result = coreClient.updateComposerSelection(threadId, selection)
            chrome.update { it.copy(showModelPickerSheet = false) }
            handleActionResult(result)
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

    fun updateAskDraft(askId: String, text: String) {
        store.mutate(threadId) { current ->
            val nextRevision = (current.draftAskRevisions[askId] ?: 0L) + 1L
            current.copy(
                draftAskAnswers = current.draftAskAnswers + (askId to text),
                draftAskRevisions = current.draftAskRevisions + (askId to nextRevision),
                // Editing invalidates any stale failed retry payload and clears prior validation error.
                lastAskSubmissions = current.lastAskSubmissions - askId,
                actionErrors = current.actionErrors - askId,
            )
        }
    }

    /**
     * Appends validated attachments to a question draft (`askId`, `questionId`) enforcing one
     * `PROVIDER_SEND_TURN_MAX_ATTACHMENTS` (100) ceiling shared across every question of [askId]
     * and refusing additions when the matching ask has `allowCustomAnswer == false`
     * (`apps/mobile/src/features/threads/QuestionAttachments.tsx:78-99,133`).
     * Returns the rejected overflow count.
     */
    fun addQuestionAttachments(
        askId: String,
        questionId: String = askId,
        newAttachments: List<ComposerAttachment>,
    ): Int {
        if (!uiState.value.hasSnapshot || newAttachments.isEmpty()) return 0
        val matchingAsk = uiState.value.items.firstOrNull {
            it.ask?.askId == askId && it.ask.questionId == questionId
        }?.ask
        if (matchingAsk != null && !matchingAsk.allowCustomAnswer) return newAttachments.size
        var rejected = 0
        val key = QuestionAttachmentKey(askId = askId, questionId = questionId)
        store.mutate(threadId) { current ->
            val otherCount = otherQuestionsAttachmentCount(current.draftQuestionAttachments, askId, questionId)
            val existing = current.draftQuestionAttachments[key].orEmpty()
            val maxForQuestion = (MAX_COMPOSER_ATTACHMENTS - otherCount).coerceAtLeast(0)
            val remaining = (maxForQuestion - existing.size).coerceAtLeast(0)
            val accepted = newAttachments.take(remaining)
            rejected = (newAttachments.size - accepted.size).coerceAtLeast(0)
            if (accepted.isEmpty()) return@mutate current
            val existingIds = current.draftQuestionAttachments.values.flatten().mapTo(HashSet()) { it.id }
            var seq = current.nextAttachmentSeq
            val normalized = accepted.map { item ->
                val uniqueId = if (item.id.isBlank() || item.id in existingIds) {
                    "qatt-${seq++}"
                } else {
                    item.id
                }
                existingIds += uniqueId
                item.copy(id = uniqueId)
            }
            val nextRevision = (current.draftAskRevisions[askId] ?: 0L) + 1L
            current.copy(
                draftQuestionAttachments = current.draftQuestionAttachments + (key to (existing + normalized)),
                draftAskRevisions = current.draftAskRevisions + (askId to nextRevision),
                nextAttachmentSeq = seq,
                lastAskSubmissions = current.lastAskSubmissions - askId,
                actionErrors = current.actionErrors - askId,
            )
        }
        return rejected
    }

    /** Removes one attachment from a question draft (`askId`, `questionId`). */
    fun removeQuestionAttachment(
        askId: String,
        questionId: String = askId,
        attachmentId: String,
    ) {
        val key = QuestionAttachmentKey(askId = askId, questionId = questionId)
        store.mutate(threadId) { current ->
            val existing = current.draftQuestionAttachments[key].orEmpty()
            val updated = existing.filterNot { it.id == attachmentId }
            if (updated.size == existing.size) return@mutate current
            val nextMap = if (updated.isEmpty()) {
                current.draftQuestionAttachments - key
            } else {
                current.draftQuestionAttachments + (key to updated)
            }
            val nextRevision = (current.draftAskRevisions[askId] ?: 0L) + 1L
            current.copy(
                draftQuestionAttachments = nextMap,
                draftAskRevisions = current.draftAskRevisions + (askId to nextRevision),
                lastAskSubmissions = current.lastAskSubmissions - askId,
                actionErrors = current.actionErrors - askId,
            )
        }
    }

    /**
     * Submits an inline approval decision with:
     * - Token-owned [ThreadUiState.inFlightActionIds] double-submit protection.
     * - Strict fail-closed biometric authorization bound to the exact original [InlineApprovalPayload]:
     *   if metadata is missing, no longer pending, OR mutated during authorization, rejects without
     *   calling [GoatCoreClient.respondToInlineApproval].
     * - Fail-closed error preservation (retains loaded feed items across transient failures).
     */
    fun respondToApproval(approvalId: String, approve: Boolean) {
        if (!scope.isActive) return
        val reservation = store.tryReserveApproval(threadId, approvalId, approve) ?: return
        chrome.update { it.copy(feedbackMessage = null) }

        val job = scope.launch {
            var actionError: String? = null
            var clearDecision = false
            try {
                if (approve) {
                    val originalApproval = findLivePendingApproval(approvalId)
                    if (originalApproval == null) {
                        actionError = "Approval metadata is missing or no longer pending."
                        chrome.update { it.copy(feedbackMessage = actionError) }
                        return@launch
                    }

                    if (biometricPolicy(originalApproval)) {
                        val outcome = try {
                            biometricGate.authorize(originalApproval)
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } catch (error: Throwable) {
                            val category = error::class.simpleName ?: "BiometricError"
                            ApprovalBiometricOutcome.Unavailable("Could not verify biometrics ($category).")
                        }
                        when (outcome) {
                            ApprovalBiometricOutcome.Authorized -> {
                                // Bind authorization strictly to the exact payload the user verified.
                                val revalidated = findLivePendingApproval(approvalId)
                                if (revalidated == null || revalidated != originalApproval) {
                                    actionError = if (revalidated == null) {
                                        "Approval is no longer pending."
                                    } else {
                                        "Approval details changed; verification required again."
                                    }
                                    chrome.update { it.copy(feedbackMessage = actionError) }
                                    return@launch
                                }
                            }
                            ApprovalBiometricOutcome.Cancelled -> {
                                actionError = "Biometric verification cancelled; approval unchanged."
                                chrome.update { it.copy(feedbackMessage = actionError) }
                                return@launch
                            }
                            is ApprovalBiometricOutcome.Denied -> {
                                actionError = "Biometric verification denied: ${outcome.reason}"
                                chrome.update { it.copy(feedbackMessage = actionError) }
                                return@launch
                            }
                            is ApprovalBiometricOutcome.Unavailable -> {
                                actionError = outcome.reason
                                chrome.update { it.copy(feedbackMessage = actionError) }
                                return@launch
                            }
                        }
                    }
                }

                when (val result = coreClient.respondToInlineApproval(threadId, approvalId, approve)) {
                    CoreActionResult.Accepted -> {
                        clearDecision = true
                        chrome.update { it.copy(feedbackMessage = null) }
                    }
                    is CoreActionResult.QueuedOffline -> {
                        clearDecision = true
                        chrome.update { it.copy(feedbackMessage = result.message) }
                    }
                    is CoreActionResult.Unavailable -> {
                        actionError = result.reason
                        chrome.update { it.copy(feedbackMessage = result.reason) }
                    }
                    is CoreActionResult.Rejected -> {
                        actionError = result.message
                        chrome.update { it.copy(feedbackMessage = result.message) }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "ActionError"
                actionError = "Could not submit approval decision ($category)."
                chrome.update { it.copy(feedbackMessage = actionError) }
            } finally {
                store.finishAction(
                    threadId = threadId,
                    reservation = reservation,
                    errorMessage = actionError,
                    clearLastApprovalDecision = clearDecision,
                )
            }
        }
        job.invokeOnCompletion { cause ->
            if (cause != null) {
                store.releaseInFlightAction(threadId, reservation.actionId, reservation.token)
            }
        }
    }

    /**
     * Submits an inline ask response with token-owned double-submit protection and draft-revision
     * tracking: only clears the exact submitted draft revision on acceptance, and suppresses Retry
     * on local blank-input validation errors.
     */
    /** [questionId] is the submitting question card; only its attachments are sent (one card per question). */
    fun submitAskAnswer(askId: String, explicitAnswer: String? = null, questionId: String = askId) {
        if (!scope.isActive) return
        val currentDraft = store.get(threadId)
        val trimmedCandidate = (explicitAnswer ?: currentDraft.draftAskAnswers[askId].orEmpty()).trim()
        val askAttachments = currentDraft.draftQuestionAttachments[
            QuestionAttachmentKey(askId = askId, questionId = questionId),
        ].orEmpty()
        if (trimmedCandidate.isEmpty() && askAttachments.isEmpty()) {
            val message = "Select or type an answer first."
            store.mutate(threadId) { current ->
                current.copy(
                    lastAskSubmissions = current.lastAskSubmissions - askId,
                    actionErrors = current.actionErrors + (askId to message),
                )
            }
            chrome.update { it.copy(feedbackMessage = message) }
            return
        }
        providerAttachmentLimitError(askAttachments)?.let { limitError ->
            val message = resolveComposerText(limitError)
            store.mutate(threadId) { current ->
                current.copy(
                    lastAskSubmissions = current.lastAskSubmissions - askId,
                    actionErrors = current.actionErrors + (askId to message),
                )
            }
            chrome.update { it.copy(feedbackMessage = message) }
            return
        }
        val reservation = store.tryReserveAskSubmission(threadId, askId, explicitAnswer, questionId) ?: return
        chrome.update { it.copy(feedbackMessage = null) }

        val job = scope.launch {
            var accepted = false
            var actionError: String? = null
            try {
                when (
                    val result = coreClient.answerInlineAsk(
                        threadId = threadId,
                        askId = askId,
                        answer = reservation.answer,
                        attachments = reservation.attachments,
                    )
                ) {
                    CoreActionResult.Accepted -> {
                        accepted = true
                        chrome.update { it.copy(feedbackMessage = null) }
                    }
                    is CoreActionResult.QueuedOffline -> {
                        accepted = true
                        chrome.update { it.copy(feedbackMessage = result.message) }
                    }
                    is CoreActionResult.Unavailable -> {
                        actionError = result.reason
                        chrome.update { it.copy(feedbackMessage = result.reason) }
                    }
                    is CoreActionResult.Rejected -> {
                        actionError = result.message
                        chrome.update { it.copy(feedbackMessage = result.message) }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "ActionError"
                actionError = "Could not submit answer ($category)."
                chrome.update { it.copy(feedbackMessage = actionError) }
            } finally {
                store.finishAskSubmission(
                    threadId = threadId,
                    reservation = reservation,
                    accepted = accepted,
                    errorMessage = actionError,
                )
            }
        }
        job.invokeOnCompletion { cause ->
            if (cause != null) {
                store.releaseInFlightAction(threadId, reservation.askId, reservation.token)
            }
        }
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
                        val retained = snapshotCache.value.takeUnless { it.invalidated }?.snapshot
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

    fun retryApproval(approvalId: String) {
        val lastDecision = store.get(threadId).lastApprovalDecisions[approvalId] ?: return
        respondToApproval(approvalId, approve = lastDecision)
    }

    fun retryAskAnswer(askId: String) {
        val pending = store.get(threadId).lastAskSubmissions[askId] ?: return
        val questionId = pending.questionId ?: askId
        if (pending.fromDraft) {
            submitAskAnswer(askId, explicitAnswer = null, questionId = questionId)
        } else {
            submitAskAnswer(askId, explicitAnswer = pending.answer, questionId = questionId)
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

    private fun findLivePendingApproval(approvalId: String): InlineApprovalPayload? {
        val liveSnapshot = coreClient.observeThread(threadId).value ?: return null
        val approval = liveSnapshot.items.firstOrNull { it.approval?.approvalId == approvalId }?.approval
            ?: return null
        return approval.takeIf { it.decisionState == InlineDecisionState.PENDING }
    }

    private fun publishActionLiveStates(
        snapshot: ThreadDetailSnapshot?,
        draft: ThreadDraftEntry,
    ) {
        val activeKeys = HashSet<ThreadActionKey>()

        snapshot?.items?.mapNotNull { it.approval?.approvalId }.orEmpty().forEach { approvalId ->
            val key = ThreadActionKey(ThreadActionKind.APPROVAL, approvalId)
            activeKeys += key
            val flow = actionLiveFlows.computeIfAbsent(key) {
                MutableStateFlow(ThreadActionLiveState())
            }
            val retryCallback: (() -> Unit)? = if (approvalId in draft.lastApprovalDecisions) {
                { retryApproval(approvalId) }
            } else {
                null
            }
            flow.value = ThreadActionLiveState(
                isSubmitting = approvalId in draft.inFlightActionIds,
                errorMessage = draft.actionErrors[approvalId],
                onRetry = retryCallback,
            )
            ThreadActionBridge.register(ThreadActionKind.APPROVAL, approvalId, bridgeOwner, flow)
        }

        snapshot?.items?.mapNotNull { it.ask?.askId }.orEmpty().forEach { askId ->
            val key = ThreadActionKey(ThreadActionKind.ASK, askId)
            activeKeys += key
            val flow = actionLiveFlows.computeIfAbsent(key) {
                MutableStateFlow(ThreadActionLiveState())
            }
            // Retry is offered ONLY when a previous server submission failed (never for blank validation).
            val retryCallback: (() -> Unit)? = if (askId in draft.lastAskSubmissions) {
                { retryAskAnswer(askId) }
            } else {
                null
            }
            flow.value = ThreadActionLiveState(
                isSubmitting = askId in draft.inFlightActionIds,
                errorMessage = draft.actionErrors[askId],
                onRetry = retryCallback,
            )
            ThreadActionBridge.register(ThreadActionKind.ASK, askId, bridgeOwner, flow)
        }

        ThreadActionBridge.unregisterKeys(bridgeOwner, activeKeys)
        actionLiveFlows.keys.retainAll(activeKeys)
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
