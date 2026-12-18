package si.goat.mobile.ui.features.thread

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
import java.util.concurrent.atomic.AtomicInteger

class ThreadViewModel(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
) {
    private val attachmentSeq = AtomicInteger(1)

    private data class LocalThreadState(
        val draftText: String = "",
        val attachments: List<ComposerAttachment> = emptyList(),
        val expandedToolCallIds: Set<String> = emptySet(),
        val draftAskAnswers: Map<String, String> = emptyMap(),
        val showModelPickerSheet: Boolean = false,
        val showAttachPickerSheet: Boolean = false,
        val feedbackMessage: String? = null,
    )

    private val local = MutableStateFlow(LocalThreadState())

    val streamingDelta: StateFlow<String> = coreClient.observeStreamingDelta(threadId)

    val uiState: StateFlow<ThreadUiState> = combine(
        coreClient.observeThread(threadId),
        local,
    ) { snapshot, localState ->
        val trigger = detectActiveComposerTrigger(localState.draftText)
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
            items = snapshot?.items.orEmpty(),
            unreadBelowCount = snapshot?.unreadBelowCount ?: 0,
            outbox = snapshot?.outbox.orEmpty(),
            draftText = localState.draftText,
            attachments = localState.attachments,
            composerSelection = snapshot?.composerSelection ?: ComposerSelection(),
            availableModels = snapshot?.availableModels.orEmpty(),
            activeTrigger = trigger,
            autocompleteSuggestions = suggestions,
            expandedToolCallIds = localState.expandedToolCallIds,
            draftAskAnswers = localState.draftAskAnswers,
            showModelPickerSheet = localState.showModelPickerSheet,
            showAttachPickerSheet = localState.showAttachPickerSheet,
            feedbackMessage = localState.feedbackMessage,
            hasSnapshot = snapshot != null,
        )
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = ThreadUiState(threadId = threadId),
    )

    fun updateDraftText(value: String) {
        local.update { it.copy(draftText = value, feedbackMessage = null) }
    }

    fun applySuggestion(suggestion: ComposerSuggestion) {
        local.update { current ->
            val trigger = detectActiveComposerTrigger(current.draftText)
            val nextDraft = if (trigger != null) {
                current.draftText.substring(0, trigger.startIndex) + suggestion.insertText
            } else {
                current.draftText + suggestion.insertText
            }
            current.copy(draftText = nextDraft, feedbackMessage = null)
        }
    }

    fun openModelPicker() {
        local.update { it.copy(showModelPickerSheet = true) }
    }

    fun dismissModelPicker() {
        local.update { it.copy(showModelPickerSheet = false) }
    }

    fun openAttachPicker() {
        local.update { it.copy(showAttachPickerSheet = true) }
    }

    fun dismissAttachPicker() {
        local.update { it.copy(showAttachPickerSheet = false) }
    }

    fun addAttachment(name: String, kind: AttachmentKind, sizeLabel: String) {
        val id = "att-${attachmentSeq.getAndIncrement()}"
        local.update { current ->
            current.copy(
                attachments = current.attachments + ComposerAttachment(
                    id = id,
                    name = name,
                    kind = kind,
                    sizeLabel = sizeLabel,
                ),
                showAttachPickerSheet = false,
            )
        }
    }

    fun removeAttachment(attachmentId: String) {
        local.update { current ->
            current.copy(attachments = current.attachments.filterNot { it.id == attachmentId })
        }
    }

    fun updateComposerSelection(selection: ComposerSelection) {
        scope.launch {
            when (val result = coreClient.updateComposerSelection(threadId, selection)) {
                CoreActionResult.Accepted -> local.update {
                    it.copy(showModelPickerSheet = false, feedbackMessage = null)
                }
                is CoreActionResult.Unavailable -> local.update {
                    it.copy(showModelPickerSheet = false, feedbackMessage = result.reason)
                }
                is CoreActionResult.Rejected -> local.update {
                    it.copy(showModelPickerSheet = false, feedbackMessage = result.message)
                }
                is CoreActionResult.QueuedOffline -> Unit
            }
        }
    }

    fun toggleToolCallExpanded(itemId: String) {
        local.update { current ->
            val next = if (itemId in current.expandedToolCallIds) {
                current.expandedToolCallIds - itemId
            } else {
                current.expandedToolCallIds + itemId
            }
            current.copy(expandedToolCallIds = next)
        }
    }

    fun updateAskDraft(askId: String, text: String) {
        local.update { current ->
            current.copy(draftAskAnswers = current.draftAskAnswers + (askId to text))
        }
    }

    fun respondToApproval(approvalId: String, approve: Boolean) {
        scope.launch {
            handleActionResult(coreClient.respondToInlineApproval(threadId, approvalId, approve))
        }
    }

    fun submitAskAnswer(askId: String, explicitAnswer: String? = null) {
        val answer = (explicitAnswer ?: local.value.draftAskAnswers[askId].orEmpty()).trim()
        if (answer.isEmpty()) {
            local.update { it.copy(feedbackMessage = "Select or type an answer first.") }
            return
        }
        scope.launch {
            val result = coreClient.answerInlineAsk(threadId, askId, answer)
            if (result is CoreActionResult.Accepted) {
                local.update { current ->
                    current.copy(
                        draftAskAnswers = current.draftAskAnswers - askId,
                        feedbackMessage = null,
                    )
                }
            } else {
                handleActionResult(result)
            }
        }
    }

    fun sendMessage() {
        val draft = local.value.draftText
        val attachments = local.value.attachments
        val selection = uiState.value.composerSelection
        scope.launch {
            when (val result = coreClient.sendMessageWithOptions(threadId, draft, selection, attachments)) {
                CoreActionResult.Accepted -> local.update {
                    it.copy(draftText = "", attachments = emptyList(), feedbackMessage = null)
                }
                is CoreActionResult.QueuedOffline -> local.update {
                    it.copy(
                        draftText = "",
                        attachments = emptyList(),
                        feedbackMessage = result.message,
                    )
                }
                is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
            }
        }
    }

    fun stopRun() {
        scope.launch {
            handleActionResult(coreClient.stopThreadRun(threadId))
        }
    }

    fun retryOutbox(outboxId: String) {
        scope.launch {
            handleActionResult(coreClient.retryOutboxItem(threadId, outboxId))
        }
    }

    fun cancelOutbox(outboxId: String) {
        scope.launch {
            handleActionResult(coreClient.cancelOutboxItem(threadId, outboxId))
        }
    }

    fun markScrolledToBottom() {
        if (uiState.value.unreadBelowCount > 0) {
            scope.launch { coreClient.clearThreadUnreadBelow(threadId) }
        }
    }

    fun dismissFeedback() {
        local.update { it.copy(feedbackMessage = null) }
    }

    private fun handleActionResult(result: CoreActionResult) {
        when (result) {
            CoreActionResult.Accepted -> local.update { it.copy(feedbackMessage = null) }
            is CoreActionResult.QueuedOffline -> local.update { it.copy(feedbackMessage = result.message) }
            is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
            is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
        }
    }
}
