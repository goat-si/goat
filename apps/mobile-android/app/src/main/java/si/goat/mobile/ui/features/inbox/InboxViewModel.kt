package si.goat.mobile.ui.features.inbox

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.InboxBucket

class InboxViewModel(
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
) {
    private data class LocalInboxState(
        val selectedBucketFilter: InboxBucket? = null,
        val draftAnswers: Map<String, String> = emptyMap(),
        val feedbackMessage: String? = null,
    )

    private val local = MutableStateFlow(LocalInboxState())

    val uiState: StateFlow<InboxUiState> = combine(
        coreClient.workspace,
        local,
    ) { workspace, localState ->
        val items = workspace.inboxItems
        val sections = buildInboxSections(items, localState.selectedBucketFilter)
        InboxUiState(
            connectionState = workspace.connectionState,
            isLoading = workspace.isLoading,
            selectedBucketFilter = localState.selectedBucketFilter,
            allItems = items,
            sections = sections,
            needsYouCount = items.count { it.bucket == InboxBucket.NEEDS_YOU },
            runningCount = items.count { it.bucket == InboxBucket.RUNNING },
            unreadDoneCount = items.count { it.bucket == InboxBucket.UNREAD_DONE && !it.isRead },
            snoozedCount = items.count { it.bucket == InboxBucket.SNOOZED },
            draftAnswers = localState.draftAnswers,
            feedbackMessage = localState.feedbackMessage,
        )
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = InboxUiState(
            connectionState = coreClient.workspace.value.connectionState,
            allItems = coreClient.workspace.value.inboxItems,
        ),
    )

    fun selectBucketFilter(bucket: InboxBucket?) {
        local.update { it.copy(selectedBucketFilter = bucket) }
    }

    fun updateDraftAnswer(itemId: String, text: String) {
        local.update { current ->
            current.copy(draftAnswers = current.draftAnswers + (itemId to text))
        }
    }

    fun respondApproval(itemId: String, approve: Boolean) {
        scope.launch {
            handleResult(coreClient.respondToInboxItem(itemId, approve))
        }
    }

    fun submitAnswer(itemId: String, explicitAnswer: String? = null) {
        val answer = (explicitAnswer ?: local.value.draftAnswers[itemId].orEmpty()).trim()
        if (answer.isEmpty()) {
            local.update { it.copy(feedbackMessage = "Enter or select an answer first.") }
            return
        }
        scope.launch {
            val result = coreClient.answerInboxQuestion(itemId, answer)
            if (result is CoreActionResult.Accepted) {
                local.update { current ->
                    current.copy(
                        draftAnswers = current.draftAnswers - itemId,
                        feedbackMessage = null,
                    )
                }
            } else {
                handleResult(result)
            }
        }
    }

    fun snooze(itemId: String, durationLabel: String = "1h") {
        scope.launch {
            handleResult(coreClient.snoozeInboxItem(itemId, durationLabel))
        }
    }

    fun unsnooze(itemId: String) {
        scope.launch {
            handleResult(coreClient.unsnoozeInboxItem(itemId))
        }
    }

    fun markRead(itemId: String) {
        scope.launch {
            handleResult(coreClient.markInboxItemRead(itemId))
        }
    }

    fun markAllRead() {
        scope.launch {
            handleResult(coreClient.markAllInboxRead())
        }
    }

    fun dismissFeedback() {
        local.update { it.copy(feedbackMessage = null) }
    }

    private fun handleResult(result: CoreActionResult) {
        when (result) {
            CoreActionResult.Accepted -> local.update { it.copy(feedbackMessage = null) }
            is CoreActionResult.QueuedOffline -> local.update { it.copy(feedbackMessage = result.message) }
            is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
            is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
        }
    }
}
