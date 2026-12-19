package si.goat.mobile.features.reviewdecisions

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.core.LiveApprovalOption
import si.goat.mobile.core.LiveDecisionError
import si.goat.mobile.core.LiveDecisionInboxSnapshot
import si.goat.mobile.core.LiveDecisionItem
import si.goat.mobile.core.LiveDecisionKind
import si.goat.mobile.core.LiveOverflowThreadRef

/**
 * Draft answer for one pending user-input question.
 * RN truth: apps/mobile/src/features/decisions/useDecisionInbox.ts:83-85,202-209.
 */
data class UserInputQuestionDraft(
    val selectedOption: String? = null,
    val customAnswer: String = "",
) {
    val resolvedAnswer: String?
        get() = customAnswer.trim().ifEmpty { selectedOption?.trim().orEmpty() }.ifEmpty { null }
}

/**
 * UI state for the live `Decisions` route (`DecisionsRouteScreen.tsx`).
 * RN truth:
 * - apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:87-299
 * - apps/mobile/src/features/decisions/useDecisionInbox.ts:80-250
 * - packages/client-runtime/src/state/decisionInbox.ts:143-168
 */
data class LiveDecisionsUiState(
    val loading: Boolean = true,
    val paused: Boolean = false,
    val items: List<LiveDecisionItem> = emptyList(),
    val errors: List<LiveDecisionError> = emptyList(),
    val overflowThreads: List<LiveOverflowThreadRef> = emptyList(),
    val unlistedApprovals: Int = 0,
    val loadError: String? = null,
    val selectedItemId: String? = null,
    val skippedIds: List<String> = emptyList(),
    val decisionDraftsById: Map<String, String> = emptyMap(),
    val userInputDraftsById: Map<String, Map<String, UserInputQuestionDraft>> = emptyMap(),
    val busyById: Map<String, Boolean> = emptyMap(),
    val errorsById: Map<String, String> = emptyMap(),
) {
    /** Non-skipped items first, then skipped items in skip order (orderDecisionQueue). */
    val queue: List<LiveDecisionItem>
        get() = orderLiveDecisionQueue(items, skippedIds)

    /** Selected item if still present in [queue], otherwise queue head (useDecisionInbox.ts:155-167). */
    val current: LiveDecisionItem?
        get() = selectedItemId?.let { id -> queue.firstOrNull { it.id == id } } ?: queue.firstOrNull()

    /** 1-based position of [current] in [queue] (useDecisionInbox.ts:186). */
    val position: Int
        get() {
            val active = current ?: return 0
            val idx = queue.indexOfFirst { it.id == active.id }
            return if (idx >= 0) idx + 1 else 0
        }

    val responding: Boolean
        get() = current?.id?.let { busyById[it] == true } ?: false

    val currentError: String?
        get() = current?.id?.let { errorsById[it] }

    val hasNonOutdatedErrors: Boolean
        get() = loadError != null || errors.any { it.code != "remote_outdated" }

    val outdatedErrors: List<LiveDecisionError>
        get() = errors.filter { it.code == "remote_outdated" }

    val actionableErrors: List<LiveDecisionError>
        get() = errors.filter { it.code != "remote_outdated" }

    val partial: Boolean
        get() = loading || errors.isNotEmpty() || overflowThreads.isNotEmpty() || loadError != null

    fun selectedDecisionOption(item: LiveDecisionItem): String? =
        decisionDraftsById[item.id] ?: item.record?.recommended

    fun userInputDrafts(item: LiveDecisionItem): Map<String, UserInputQuestionDraft> {
        val existing = userInputDraftsById[item.id].orEmpty()
        return item.userInputQuestions.associate { q ->
            q.id to (existing[q.id] ?: UserInputQuestionDraft(customAnswer = q.initialAnswer.orEmpty()))
        }
    }

    fun resolvedUserInputAnswers(item: LiveDecisionItem): Map<String, String>? {
        if (item.kind != LiveDecisionKind.USER_INPUT || item.userInputQuestions.isEmpty()) return null
        val drafts = userInputDrafts(item)
        val answers = LinkedHashMap<String, String>()
        for (question in item.userInputQuestions) {
            val resolved = drafts[question.id]?.resolvedAnswer ?: return null
            answers[question.id] = resolved
        }
        return answers
    }
}

object LiveDecisionsFormat {
    const val SCREEN_TITLE = "Decisions"
    const val INTRO = "Pending questions, approvals and decisions from threads."
    const val HISTORY_BUTTON_LABEL = "Decision inbox and history"

    val defaultApprovalOptions: List<LiveApprovalOption> = listOf(
        LiveApprovalOption("accept", "Allow once"),
        LiveApprovalOption("acceptForSession", "Allow session"),
        LiveApprovalOption("decline", "Decline"),
    )

    /** RN: packages/client-runtime/src/state/decisionInbox.ts:143-147. */
    fun unlistedApprovalsNotice(count: Int): String = if (count == 1) {
        "1 older approval is not listed here. It is docked in its thread, which the thread list shows as waiting for you."
    } else {
        "$count older approvals are not listed here. Each is docked in its thread, which the thread list shows as waiting for you."
    }

    /** RN: apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:208-212. */
    fun queueCountLabel(count: Int, partial: Boolean): String = when {
        partial -> "$count loaded"
        count == 1 -> "1 decision waiting"
        else -> "$count decisions waiting"
    }

    /** RN: apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:223-232. */
    fun environmentStatusLine(environmentLabel: String, position: Int, total: Int): String {
        val status = if (position > 0) "$position of $total" else "Checking decision"
        return "$environmentLabel \u00b7 $status"
    }
}

/**
 * ViewModel for the live `Decisions` route (`DecisionsRouteScreen.tsx` + `useDecisionInbox.ts`).
 */
class LiveDecisionsViewModel(
    private val repository: LiveDecisionInboxRepository,
) : ViewModel() {
    private val _uiState = MutableStateFlow(LiveDecisionsUiState())
    val uiState: StateFlow<LiveDecisionsUiState> = _uiState.asStateFlow()

    private var snapshotGeneration = 0L
    private val inFlightTokens = LinkedHashMap<String, Any>()

    init {
        viewModelScope.launch {
            repository.observeLiveDecisionInbox().collect { result ->
                snapshotGeneration++
                applyInboxResult(result)
            }
        }
    }

    /** Explicit reload / Retry handler (`useDecisionInbox.ts:483-492`). */
    fun refresh() {
        val generation = ++snapshotGeneration
        _uiState.value = _uiState.value.copy(loading = true, loadError = null)
        viewModelScope.launch {
            val result = repository.loadLiveDecisionInbox()
            if (generation != snapshotGeneration) return@launch
            applyInboxResult(result)
        }
    }

    private fun applyInboxResult(result: Result<LiveDecisionInboxSnapshot>) {
        result.fold(
            onSuccess = { snapshot -> applySnapshot(snapshot) },
            onFailure = { cause ->
                _uiState.value = _uiState.value.copy(
                    loading = false,
                    loadError = DecisionHistoryFormat.formatSettingsError(
                        cause,
                        "Some decisions could not be loaded.",
                    ),
                )
            },
        )
    }

    /**
     * Reconciles a live inbox snapshot while preserving drafts, Skip state, selection, and
     * in-flight submissions for still-open items (RN `useDecisionInbox.ts:137-252`).
     */
    private fun applySnapshot(snapshot: LiveDecisionInboxSnapshot) {
        val state = _uiState.value
        val activeIds = snapshot.items.mapTo(HashSet()) { it.id }
        inFlightTokens.keys.retainAll(activeIds)
        val keptSkipped = state.skippedIds.filter { it in activeIds }
        val nextQueue = orderLiveDecisionQueue(snapshot.items, keptSkipped)
        val preservedSelection = state.selectedItemId?.takeIf { it in activeIds }
            ?: nextQueue.firstOrNull()?.id
        _uiState.value = state.copy(
            loading = false,
            items = snapshot.items,
            errors = snapshot.errors,
            overflowThreads = snapshot.overflowThreads,
            unlistedApprovals = snapshot.unlistedApprovals,
            loadError = null,
            selectedItemId = preservedSelection,
            skippedIds = keptSkipped,
            decisionDraftsById = state.decisionDraftsById.filterKeys { it in activeIds },
            userInputDraftsById = state.userInputDraftsById.filterKeys { it in activeIds },
            busyById = state.busyById.filterKeys { it in activeIds && it in inFlightTokens },
            errorsById = state.errorsById.filterKeys { it in activeIds },
        )
    }

    /** Moves the current item to the end of the queue while preserving drafts (`useDecisionInbox.ts:475-481`). */
    fun skip() {
        val state = _uiState.value
        val current = state.current ?: return
        if (state.responding || current.id in inFlightTokens) return
        val nextSkipped = state.skippedIds.filterNot { it == current.id } + current.id
        val nextSelected = orderLiveDecisionQueue(state.items, nextSkipped).firstOrNull()?.id
        _uiState.value = state.copy(
            skippedIds = nextSkipped,
            selectedItemId = nextSelected,
        )
    }

    fun selectDecisionOption(itemId: String, optionId: String) {
        if (itemId in inFlightTokens) return
        val state = _uiState.value
        _uiState.value = state.copy(
            decisionDraftsById = state.decisionDraftsById + (itemId to optionId),
            errorsById = state.errorsById - itemId,
        )
    }

    fun submitCurrentDecision() {
        val state = _uiState.value
        val item = state.current ?: return
        if (item.kind != LiveDecisionKind.DECISION || !item.canOperate || state.paused || state.responding) return
        val optionId = state.selectedDecisionOption(item) ?: return
        val decisionId = item.record?.id ?: item.id
        runResponse(item.id) {
            repository.answerLiveDecision(item.environmentId, decisionId, optionId)
        }
    }

    fun respondCurrentApproval(decision: String) {
        val state = _uiState.value
        val item = state.current ?: return
        if (item.kind != LiveDecisionKind.APPROVAL || !item.canOperate || state.paused || state.responding) return
        runResponse(item.id) {
            repository.respondLiveApproval(item.environmentId, item.threadId, item.requestId, decision)
        }
    }

    fun selectUserInputOption(itemId: String, questionId: String, optionValue: String) {
        if (itemId in inFlightTokens) return
        val state = _uiState.value
        val itemDrafts = state.userInputDraftsById[itemId].orEmpty()
        val currentDraft = itemDrafts[questionId] ?: UserInputQuestionDraft()
        val nextSelected = if (currentDraft.selectedOption == optionValue) null else optionValue
        val updated = itemDrafts + (questionId to currentDraft.copy(selectedOption = nextSelected))
        _uiState.value = state.copy(
            userInputDraftsById = state.userInputDraftsById + (itemId to updated),
            errorsById = state.errorsById - itemId,
        )
    }

    fun updateUserInputCustomAnswer(itemId: String, questionId: String, text: String) {
        if (itemId in inFlightTokens) return
        val state = _uiState.value
        val itemDrafts = state.userInputDraftsById[itemId].orEmpty()
        val currentDraft = itemDrafts[questionId] ?: UserInputQuestionDraft()
        val updated = itemDrafts + (questionId to currentDraft.copy(customAnswer = text))
        _uiState.value = state.copy(
            userInputDraftsById = state.userInputDraftsById + (itemId to updated),
            errorsById = state.errorsById - itemId,
        )
    }

    fun submitCurrentUserInput() {
        val state = _uiState.value
        val item = state.current ?: return
        if (item.kind != LiveDecisionKind.USER_INPUT || !item.canOperate || state.paused || state.responding || item.isNotResumable) return
        val answers = state.resolvedUserInputAnswers(item) ?: return
        runResponse(item.id) {
            repository.submitLiveUserInput(item.environmentId, item.threadId, item.requestId, answers)
        }
    }

    /** RN `runResponse` (`useDecisionInbox.ts:284-323`). */
    private fun runResponse(itemId: String, block: suspend () -> Result<Unit>) {
        if (itemId in inFlightTokens) return
        val token = Any()
        inFlightTokens[itemId] = token
        _uiState.value = _uiState.value.copy(
            busyById = _uiState.value.busyById + (itemId to true),
            errorsById = _uiState.value.errorsById - itemId,
        )
        viewModelScope.launch {
            val result = block()
            // Live snapshot removal may already have released this exact submission.
            if (inFlightTokens[itemId] !== token) return@launch
            inFlightTokens.remove(itemId)
            val after = _uiState.value
            result.fold(
                onSuccess = {
                    _uiState.value = after.copy(busyById = after.busyById - itemId)
                    if (after.items.any { it.id == itemId }) {
                        val generation = ++snapshotGeneration
                        val reloaded = repository.loadLiveDecisionInbox()
                        if (generation == snapshotGeneration) {
                            applyInboxResult(reloaded)
                        }
                    }
                },
                onFailure = { cause ->
                    val message = DecisionHistoryFormat.formatSettingsError(
                        cause,
                        "Could not submit your response. Try again.",
                    )
                    val stillPresent = after.items.any { it.id == itemId }
                    _uiState.value = after.copy(
                        busyById = after.busyById - itemId,
                        errorsById = if (stillPresent) after.errorsById + (itemId to message) else after.errorsById - itemId,
                    )
                },
            )
        }
    }
}

private fun orderLiveDecisionQueue(
    items: List<LiveDecisionItem>,
    skippedIds: List<String>,
): List<LiveDecisionItem> {
    if (skippedIds.isEmpty()) return items
    val skippedOrder = skippedIds.withIndex().associate { (index, id) -> id to index }
    val active = items.filter { it.id !in skippedOrder }
    val skipped = items.filter { it.id in skippedOrder }.sortedBy { skippedOrder[it.id] }
    return active + skipped
}
