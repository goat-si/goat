package si.goat.mobile.features.goatbotfull

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import java.time.ZoneId
import java.util.Locale
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.features.settings.FailClosedM4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricOutcome
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

data class GoatBotFullUiState(
    val loadState: GoatBotLoadState = GoatBotLoadState.Idle,
    val composerText: String = "",
    val isSending: Boolean = false,
    val answeringMessageIds: Set<String> = emptySet(),
    val respondingApprovalId: String? = null,
    val closedApprovalIds: Set<String> = emptySet(),
    val savingProposalIds: Set<String> = emptySet(),
    val settledProposals: Map<String, GoatBotProposalStatus> = emptyMap(),
    val togglingRoutineIds: Set<String> = emptySet(),
    val runningRoutineIds: Set<String> = emptySet(),
    val pendingRunConfirmation: GoatBotRunConfirmation? = null,
    val showAllRoutines: Boolean = false,
    val actionErrorMessage: String? = null,
    val statusBannerMessage: String? = null,
    val rows: List<GoatBotChatRow> = emptyList(),
    val canSubmit: Boolean = false,
    val visibleRoutines: List<GoatBotRoutine> = emptyList(),
    /** Injected-clock reading taken when this state was rendered; screens format relative times with it. */
    val nowMillis: Long = 0L,
) {
    val snapshot: GoatBotFullSnapshot?
        get() = (loadState as? GoatBotLoadState.Loaded)?.snapshot
}

class GoatBotFullViewModel(
    private val service: GoatBotFullService = UnconfiguredGoatBotFullService(),
    private val biometricAuthorizer: M4CBiometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
    private val clock: () -> Long = System::currentTimeMillis,
    private val zone: ZoneId = ZoneId.systemDefault(),
    private val locale: Locale = Locale.getDefault(),
) : ViewModel() {
    private val writeMutex = Mutex()
    private val loadGeneration = AtomicLong(0L)
    private val _uiState = MutableStateFlow(GoatBotFullUiState())
    val uiState: StateFlow<GoatBotFullUiState> = _uiState.asStateFlow()

    init {
        _uiState.value = render(_uiState.value)
    }

    fun load() {
        val generation = loadGeneration.incrementAndGet()
        val keepSnapshot = _uiState.value.snapshot != null
        edit {
            it.copy(
                loadState = if (keepSnapshot) it.loadState else GoatBotLoadState.Loading,
                actionErrorMessage = null,
            )
        }
        viewModelScope.launch {
            when (val result = service.loadSnapshot()) {
                is M4CResult.Failure -> {
                    if (generation != loadGeneration.get()) return@launch
                    edit { state ->
                        if (state.snapshot != null) {
                            state.copy(actionErrorMessage = result.error.message)
                        } else {
                            state.copy(loadState = GoatBotLoadState.Failed(result.error.message))
                        }
                    }
                }
                is M4CResult.Success -> {
                    if (generation != loadGeneration.get()) return@launch
                    edit { it.copy(loadState = GoatBotLoadState.Loaded(result.value)) }
                }
            }
        }
    }

    fun updateComposer(text: String) {
        edit { it.copy(composerText = text) }
    }

    fun send() {
        val state = _uiState.value
        if (state.isSending || !state.canSubmit) return
        val text = state.composerText
        val clearing = GoatBotComposerRules.isClearCommand(text)
        val outgoing = text.trim()
        edit { it.copy(isSending = true, actionErrorMessage = null) }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    val result = if (clearing) service.resetSession() else service.sendMessage(outgoing)
                    when (result) {
                        is M4CResult.Failure -> edit { it.copy(actionErrorMessage = result.error.message) }
                        is M4CResult.Success -> applySnapshot(result.value, submittedText = text)
                    }
                }
            } finally {
                edit { it.copy(isSending = false) }
            }
        }
    }

    fun respondToApproval(requestId: String, optionId: String) {
        val state = _uiState.value
        if (state.respondingApprovalId != null) return
        if (requestId in state.closedApprovalIds || approvalEntry(state, requestId) == null) {
            edit { it.copy(actionErrorMessage = GoatBotApprovalCopy.unknown(requestId)) }
            return
        }
        val request = approvalEntry(state, requestId)!!.request
        val option = request.effectiveOptions.firstOrNull { it.id == optionId }
        if (option == null) {
            edit { it.copy(actionErrorMessage = GoatBotApprovalCopy.unknown(requestId)) }
            return
        }
        edit { it.copy(respondingApprovalId = requestId, actionErrorMessage = null) }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    if (!passedBiometric(request, option)) return@launch
                    if (!approvalUnchanged(request, option)) return@launch
                    when (val result = service.respondToApproval(requestId, optionId)) {
                        is M4CResult.Failure -> onRespondFailure(requestId, result.error)
                        is M4CResult.Success -> applySnapshot(result.value)
                    }
                }
            } finally {
                edit { it.copy(respondingApprovalId = null) }
            }
        }
    }

    fun resolveProposal(proposalId: String, accept: Boolean) {
        if (proposalId in _uiState.value.savingProposalIds) return
        edit { it.copy(savingProposalIds = it.savingProposalIds + proposalId, actionErrorMessage = null) }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (val result = service.resolveProposal(proposalId, accept)) {
                        is M4CResult.Failure -> edit {
                            it.copy(actionErrorMessage = GoatBotProposalCopy.failure(result.error.message))
                        }
                        is M4CResult.Success -> {
                            val status = if (accept) GoatBotProposalStatus.ACCEPTED else GoatBotProposalStatus.DISMISSED
                            loadGeneration.incrementAndGet()
                            edit {
                                it.copy(
                                    loadState = GoatBotLoadState.Loaded(result.value),
                                    settledProposals = it.settledProposals + (proposalId to status),
                                    actionErrorMessage = null,
                                )
                            }
                        }
                    }
                }
            } finally {
                edit { it.copy(savingProposalIds = it.savingProposalIds - proposalId) }
            }
        }
    }

    fun answerQuestion(messageId: String, optionIndex: Int) {
        val state = _uiState.value
        val question = state.snapshot?.entries?.filterIsInstance<GoatBotEntry.Bot>()?.firstOrNull { it.id == messageId }
        if (messageId in state.answeringMessageIds || question == null || !question.isQuestionOpen || optionIndex !in question.options.indices) return
        edit { it.copy(answeringMessageIds = it.answeringMessageIds + messageId, actionErrorMessage = null) }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (val result = service.answerQuestion(messageId, optionIndex)) {
                        is M4CResult.Failure -> edit { it.copy(actionErrorMessage = result.error.message) }
                        is M4CResult.Success -> applySnapshot(result.value)
                    }
                }
            } finally {
                edit { it.copy(answeringMessageIds = it.answeringMessageIds - messageId) }
            }
        }
    }

    fun setRoutineEnabled(routineId: String, enabled: Boolean) {
        val state = _uiState.value
        if (routineId in state.togglingRoutineIds) return
        val routine = state.snapshot?.routines?.firstOrNull { it.id == routineId } ?: return
        edit { it.copy(togglingRoutineIds = it.togglingRoutineIds + routineId, actionErrorMessage = null) }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (val result = service.setRoutineEnabled(routineId, enabled)) {
                        is M4CResult.Failure -> {
                            val message = if (routine.enabled) {
                                GoatBotRoutineFormat.pauseError(result.error.message)
                            } else {
                                GoatBotRoutineFormat.resumeError(result.error.message)
                            }
                            edit { it.copy(actionErrorMessage = message) }
                        }
                        is M4CResult.Success -> applySnapshot(result.value)
                    }
                }
            } finally {
                edit { it.copy(togglingRoutineIds = it.togglingRoutineIds - routineId) }
            }
        }
    }

    fun requestRunRoutine(routineId: String) {
        val state = _uiState.value
        if (routineId in state.runningRoutineIds) return
        val snapshot = state.snapshot ?: return
        val routine = snapshot.routines.firstOrNull { it.id == routineId } ?: return
        if (routine.schedule is GoatBotRoutineSchedule.Webhook) return
        edit {
            it.copy(
                pendingRunConfirmation = GoatBotRunConfirmation(
                    routineId = routine.id,
                    routineTitle = routine.title,
                    machineName = snapshot.machineName,
                ),
            )
        }
    }

    fun cancelRunRoutine() {
        edit { it.copy(pendingRunConfirmation = null) }
    }

    fun confirmRunRoutine(confirmation: GoatBotRunConfirmation) {
        val state = _uiState.value
        if (state.pendingRunConfirmation != confirmation) return
        if (confirmation.routineId in state.runningRoutineIds) return
        edit {
            it.copy(
                pendingRunConfirmation = null,
                runningRoutineIds = it.runningRoutineIds + confirmation.routineId,
                actionErrorMessage = null,
            )
        }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (val result = service.runRoutineNow(confirmation.routineId)) {
                        is M4CResult.Failure -> edit {
                            it.copy(actionErrorMessage = GoatBotRoutineFormat.runError(result.error.message))
                        }
                        is M4CResult.Success -> applySnapshot(result.value)
                    }
                }
            } finally {
                edit { it.copy(runningRoutineIds = it.runningRoutineIds - confirmation.routineId) }
            }
        }
    }

    fun toggleShowAllRoutines() {
        edit { it.copy(showAllRoutines = !it.showAllRoutines) }
    }

    fun dismissBanners() {
        edit { it.copy(actionErrorMessage = null, statusBannerMessage = null) }
    }

    private suspend fun passedBiometric(request: GoatBotApprovalRequest, option: GoatBotApprovalOption): Boolean {
        if (!option.approves || !request.requiresBiometric) return true
        return when (val outcome = biometricAuthorizer.authorize(GoatBotApprovalCopy.reason(request.presentation.title))) {
            M4CBiometricOutcome.Authorized -> true
            M4CBiometricOutcome.Cancelled -> {
                edit { it.copy(actionErrorMessage = GoatBotApprovalCopy.BIOMETRIC_CANCELLED) }
                false
            }
            is M4CBiometricOutcome.Denied -> {
                edit { it.copy(actionErrorMessage = outcome.detail) }
                false
            }
            is M4CBiometricOutcome.Unavailable -> {
                edit { it.copy(actionErrorMessage = outcome.detail) }
                false
            }
        }
    }

    private suspend fun approvalUnchanged(request: GoatBotApprovalRequest, option: GoatBotApprovalOption): Boolean {
        if (!option.approves || !request.requiresBiometric) return true
        return when (val read = service.readApproval(request.requestId)) {
            is M4CResult.Failure -> {
                edit { it.copy(actionErrorMessage = read.error.message) }
                false
            }
            is M4CResult.Success -> {
                if (read.value == null || read.value != request) {
                    edit { it.copy(actionErrorMessage = GoatBotApprovalCopy.changed(request.requestId)) }
                    false
                } else {
                    true
                }
            }
        }
    }

    private fun onRespondFailure(requestId: String, error: M4CServiceError) {
        if (error is M4CServiceError.NotFound) {
            edit { it.copy(closedApprovalIds = it.closedApprovalIds + requestId, actionErrorMessage = null) }
        } else {
            edit { it.copy(actionErrorMessage = error.message) }
        }
    }

    private fun approvalEntry(state: GoatBotFullUiState, requestId: String): GoatBotEntry.Approval? =
        state.snapshot?.entries?.filterIsInstance<GoatBotEntry.Approval>()
            ?.firstOrNull { it.request.requestId == requestId }

    private fun applySnapshot(snapshot: GoatBotFullSnapshot, submittedText: String? = null) {
        loadGeneration.incrementAndGet()
        edit {
            it.copy(
                loadState = GoatBotLoadState.Loaded(snapshot),
                composerText = if (submittedText != null && it.composerText == submittedText) "" else it.composerText,
                actionErrorMessage = null,
            )
        }
    }

    private fun edit(block: (GoatBotFullUiState) -> GoatBotFullUiState) {
        _uiState.update { render(block(it)) }
    }

    private fun render(state: GoatBotFullUiState): GoatBotFullUiState {
        val now = clock()
        val snap = (state.loadState as? GoatBotLoadState.Loaded)?.snapshot
        val sorted = GoatBotRoutineFormat.sort(snap?.routines.orEmpty())
        return state.copy(
            rows = GoatBotTimeline.build(snap?.entries.orEmpty(), zone, now, locale),
            nowMillis = now,
            canSubmit = snap?.isOnline == true && GoatBotComposerRules.canSubmit(state.composerText, true),
            visibleRoutines = if (state.showAllRoutines) sorted else sorted.take(GoatBotRoutineFormat.VISIBLE_LIMIT),
        )
    }
}
