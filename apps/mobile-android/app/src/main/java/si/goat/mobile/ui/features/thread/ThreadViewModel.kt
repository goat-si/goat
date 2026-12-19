package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.ComposerSuggestion
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.ThreadDetailSnapshot
import si.goat.mobile.features.composerattach.providerAttachmentLimitError

class ThreadViewModel(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    draftStore: ThreadDraftStore? = null,
) {
    private val store: ThreadDraftStore = draftStore ?: ThreadDraftStore()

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
        val suggestions = filterComposerSuggestions(
            suggestions = effectiveSnapshot?.suggestions.orEmpty(),
            activeTrigger = trigger,
        )
        val feedLoadState = resolveFeedLoadState(
            effectiveSnapshot = effectiveSnapshot,
            cacheInvalidationReason = if (cacheState.invalidated) cacheState.invalidationReason else null,
            connectionState = workspaceSnapshot.connectionState,
            isRetryingLoad = chromeState.isRetryingLoad,
            explicitLoadError = chromeState.loadErrorMessage,
        )

        ThreadUiState(
            threadId = threadId,
            title = effectiveSnapshot?.title ?: "Thread",
            environmentName = effectiveSnapshot?.environmentName.orEmpty(),
            modelLabel = effectiveSnapshot?.modelLabel.orEmpty(),
            isStreaming = liveSnapshot?.isStreaming ?: false,
            isOffline = liveSnapshot?.isOffline ?: (effectiveSnapshot != null),
            isSending = draft.isSending,
            items = effectiveSnapshot?.items.orEmpty(),
            unreadBelowCount = effectiveSnapshot?.unreadBelowCount ?: 0,
            outbox = effectiveSnapshot?.outbox.orEmpty(),
            draftText = draft.draftText,
            attachments = draft.attachments,
            composerSelection = effectiveSnapshot?.composerSelection ?: ComposerSelection(),
            availableModels = effectiveSnapshot?.availableModels.orEmpty(),
            activeTrigger = trigger,
            autocompleteSuggestions = suggestions,
            showModelPickerSheet = chromeState.showModelPickerSheet,
            showAttachPickerSheet = chromeState.showAttachPickerSheet,
            feedbackMessage = chromeState.feedbackMessage,
            hasSnapshot = effectiveSnapshot != null,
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
        chrome.update { it.copy(feedbackMessage = null) }
        store.mutate(threadId) { current ->
            current.copy(
                draftText = value,
                draftRevision = current.draftRevision + 1L,
            )
        }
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
            chrome.update { it.copy(feedbackMessage = limitError) }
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
        if (item.status == si.goat.mobile.core.OutboxStatus.SENDING || item.isCreation) return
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
                val attachments = (current.attachments + item.attachments).distinctBy { it.id }
                if (attachments.size > 100) {
                    tooManyAttachments = true
                    current
                } else {
                    current.copy(draftText = text, attachments = attachments, draftRevision = current.draftRevision + 1)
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
