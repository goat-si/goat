package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.ComposerSuggestion
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient

class ThreadViewModel(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    draftStore: ThreadDraftStore? = null,
) {
    private val store: ThreadDraftStore = draftStore ?: ThreadDraftStore()

    private data class EphemeralChromeState(
        val showModelPickerSheet: Boolean = false,
        val showAttachPickerSheet: Boolean = false,
        val feedbackMessage: String? = null,
    )

    private val chrome = MutableStateFlow(EphemeralChromeState())

    val streamingDelta: StateFlow<String> = coreClient.observeStreamingDelta(threadId)

    val uiState: StateFlow<ThreadUiState> = combine(
        coreClient.observeThread(threadId),
        store.observe(threadId),
        chrome,
    ) { snapshot, draft, chromeState ->
        val trigger = detectActiveComposerTrigger(draft.draftText)
        val suggestions = filterComposerSuggestions(
            suggestions = snapshot?.suggestions.orEmpty(),
            activeTrigger = trigger,
        )
        ThreadUiState(
            threadId = threadId,
            title = snapshot?.title ?: "Thread",
            environmentName = snapshot?.environmentName.orEmpty(),
            modelLabel = snapshot?.modelLabel.orEmpty(),
            isStreaming = snapshot?.isStreaming ?: false,
            isOffline = snapshot?.isOffline ?: false,
            isSending = draft.isSending,
            items = snapshot?.items.orEmpty(),
            unreadBelowCount = snapshot?.unreadBelowCount ?: 0,
            outbox = snapshot?.outbox.orEmpty(),
            draftText = draft.draftText,
            attachments = draft.attachments,
            composerSelection = snapshot?.composerSelection ?: ComposerSelection(),
            availableModels = snapshot?.availableModels.orEmpty(),
            activeTrigger = trigger,
            autocompleteSuggestions = suggestions,
            expandedToolCallIds = draft.expandedToolCallIds,
            draftAskAnswers = draft.draftAskAnswers,
            showModelPickerSheet = chromeState.showModelPickerSheet,
            showAttachPickerSheet = chromeState.showAttachPickerSheet,
            feedbackMessage = chromeState.feedbackMessage,
            hasSnapshot = snapshot != null,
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
                draftAskAnswers = initialDraft.draftAskAnswers,
            )
        },
    )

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

    fun updateAskDraft(askId: String, text: String) {
        store.mutate(threadId) { current ->
            current.copy(draftAskAnswers = current.draftAskAnswers + (askId to text))
        }
    }

    fun respondToApproval(approvalId: String, approve: Boolean) {
        launchGuarded("Could not submit approval decision.") {
            handleActionResult(coreClient.respondToInlineApproval(threadId, approvalId, approve))
        }
    }

    fun submitAskAnswer(askId: String, explicitAnswer: String? = null) {
        val answer = (explicitAnswer ?: store.get(threadId).draftAskAnswers[askId].orEmpty()).trim()
        if (answer.isEmpty()) {
            chrome.update { it.copy(feedbackMessage = "Select or type an answer first.") }
            return
        }
        launchGuarded("Could not submit answer.") {
            val result = coreClient.answerInlineAsk(threadId, askId, answer)
            if (result is CoreActionResult.Accepted) {
                store.mutate(threadId) { current ->
                    current.copy(draftAskAnswers = current.draftAskAnswers - askId)
                }
                chrome.update { it.copy(feedbackMessage = null) }
            } else {
                handleActionResult(result)
            }
        }
    }

    /**
     * Atomically reserves one shared per-thread send slot in [ThreadDraftStore] tagged with the
     * current `draftRevision`. Survives A -> B -> A switches, clears ONLY the exact submitted
     * revision, catches recoverable send exceptions without crashing the main thread, and always
     * releases the reservation in `finally`.
     */
    fun sendMessage() {
        val reservation = store.tryReserveSend(threadId) ?: return
        val selection = uiState.value.composerSelection
        chrome.update { it.copy(feedbackMessage = null) }

        scope.launch {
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
    }

    fun stopRun() {
        launchGuarded("Could not stop active run.") {
            handleActionResult(coreClient.stopThreadRun(threadId))
        }
    }

    fun retryOutbox(outboxId: String) {
        launchGuarded("Could not retry queued message.") {
            handleActionResult(coreClient.retryOutboxItem(threadId, outboxId))
        }
    }

    fun cancelOutbox(outboxId: String) {
        launchGuarded("Could not cancel queued message.") {
            handleActionResult(coreClient.cancelOutboxItem(threadId, outboxId))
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
}
