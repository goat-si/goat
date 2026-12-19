package si.goat.mobile.features.pullrequests

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PrActionKind
import si.goat.mobile.core.PrCheckRollupState
import si.goat.mobile.core.PrDetailItem
import si.goat.mobile.core.PrMergeMethod
import si.goat.mobile.core.PrMergeableState
import si.goat.mobile.core.PrState

class PullRequestsViewModel(
    coreClient: GoatCoreClient,
    private val scope: CoroutineScope? = null,
) : ViewModel() {

    @Volatile
    private var activeClient: GoatCoreClient = coreClient

    private val activeScope: CoroutineScope
        get() = scope ?: viewModelScope

    private val _uiState = MutableStateFlow(PullRequestsUiState())
    val uiState: StateFlow<PullRequestsUiState> = _uiState.asStateFlow()

    private var listGeneration = 0L
    private var detailGeneration = 0L
    private var detailMutationGeneration = 0L

    internal fun attachClient(client: GoatCoreClient) {
        activeClient = client
    }

    fun mergeGuardFailureReason(detail: PrDetailItem): String? {
        val s = detail.summary
        if (s.state != PrState.OPEN) {
            return "PR #${s.number} is ${s.state.label.lowercase()} and cannot be merged."
        }
        if (s.mergeable != PrMergeableState.MERGEABLE) {
            return "Merge blocked: ${s.mergeable.label}."
        }
        if (s.checkRollup.state == PrCheckRollupState.FAILING) {
            return "Merge blocked: ${s.checkRollup.failed} failing check(s)."
        }
        return null
    }

    fun load(preserveActionMessage: Boolean = false) {
        val gen = ++listGeneration
        val filter = _uiState.value.currentFilter
        _uiState.update {
            it.copy(
                listState = PullRequestsLoadState.Loading,
                actionMessage = if (preserveActionMessage) it.actionMessage else null,
                actionMessageTone = if (preserveActionMessage) it.actionMessageTone else PrFeedbackTone.INFO,
                actionMessagePrId = if (preserveActionMessage) it.actionMessagePrId else null,
            )
        }
        activeScope.launch {
            when (val res = activeClient.loadPullRequests(filter)) {
                is CoreValueResult.Failure -> {
                    if (gen != listGeneration) return@launch
                    _uiState.update { it.copy(listState = PullRequestsLoadState.Failed(res.message)) }
                }
                is CoreValueResult.Success -> {
                    if (gen != listGeneration) return@launch
                    _uiState.update { it.copy(listState = PullRequestsLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    fun selectStateFilter(filter: PrStateFilterOption) {
        _uiState.update { it.copy(stateFilter = filter) }
        load()
    }

    fun toggleWatchedOnly() {
        _uiState.update { it.copy(watchedOnly = !it.watchedOnly) }
        load()
    }

    fun updateSearchQuery(query: String) {
        _uiState.update { it.copy(searchQuery = query) }
        load()
    }

    fun resetFilters() {
        _uiState.update {
            it.copy(
                stateFilter = PrStateFilterOption.ALL,
                watchedOnly = false,
                searchQuery = "",
            )
        }
        load()
    }

    fun dismissActionMessage() {
        _uiState.update { it.copy(actionMessage = null, actionMessageTone = PrFeedbackTone.INFO, actionMessagePrId = null) }
    }

    fun openDetail(prId: String) {
        val gen = ++detailGeneration
        val observedMutationGen = detailMutationGeneration
        _uiState.update {
            it.copy(
                selectedPrId = prId,
                detailState = PullRequestDetailLoadState.Loading,
                reviewFeedbackDraft = "",
                pendingConfirmation = null,
                actionMessage = null,
                actionMessageTone = PrFeedbackTone.INFO,
                actionMessagePrId = null,
            )
        }
        activeScope.launch {
            when (val res = activeClient.loadPullRequestDetail(prId)) {
                is CoreValueResult.Failure -> {
                    if (gen != detailGeneration) return@launch
                    _uiState.update { it.copy(detailState = PullRequestDetailLoadState.Failed(res.message)) }
                }
                is CoreValueResult.Success -> {
                    if (gen != detailGeneration) return@launch
                    _uiState.update { current ->
                        // Never overwrite a newer in-session mutation (e.g., merge) with an older detail snapshot.
                        val existing = current.activeDetail
                        if (observedMutationGen != detailMutationGeneration &&
                            existing != null &&
                            existing.summary.prId == prId &&
                            res.value.summary.observedSeq < existing.summary.observedSeq
                        ) {
                            return@update current
                        }
                        current.copy(detailState = PullRequestDetailLoadState.Loaded(res.value))
                    }
                }
            }
        }
    }

    fun closeDetail() {
        ++detailGeneration
        ++detailMutationGeneration
        _uiState.update {
            it.copy(
                selectedPrId = null,
                detailState = PullRequestDetailLoadState.Idle,
                pendingConfirmation = null,
                reviewFeedbackDraft = "",
            )
        }
    }

    fun selectMergeMethod(method: PrMergeMethod) {
        _uiState.update { it.copy(selectedMergeMethod = method) }
    }

    fun updateReviewFeedbackDraft(text: String) {
        _uiState.update { it.copy(reviewFeedbackDraft = text) }
    }

    fun toggleWatch(prId: String, currentlyWatched: Boolean) {
        val observedDetailGen = detailGeneration
        val observedMutationGen = detailMutationGeneration
        _uiState.update { it.copy(actionMessage = null, actionMessageTone = PrFeedbackTone.INFO, actionMessagePrId = null) }
        activeScope.launch {
            when (val res = activeClient.setPullRequestWatched(prId, !currentlyWatched)) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(
                        actionMessage = res.message,
                        actionMessageTone = PrFeedbackTone.DANGER,
                        actionMessagePrId = prId,
                    )
                }
                is CoreValueResult.Success -> {
                    val updated = res.value
                    _uiState.update {
                        it.copy(
                            actionMessage = if (updated.watched) "Watching PR #${updated.number}." else "Unwatched PR #${updated.number}.",
                            actionMessageTone = PrFeedbackTone.INFO,
                            actionMessagePrId = prId,
                        )
                    }
                    load(preserveActionMessage = true)
                    if (_uiState.value.selectedPrId == prId) {
                        val detailRes = activeClient.loadPullRequestDetail(prId)
                        if (detailRes is CoreValueResult.Success) {
                            _uiState.update { current ->
                                if (observedDetailGen != detailGeneration ||
                                    observedMutationGen != detailMutationGeneration ||
                                    current.selectedPrId != prId
                                ) {
                                    return@update current
                                }
                                val existingSeq = current.activeDetail?.summary?.observedSeq
                                if (existingSeq != null && detailRes.value.summary.observedSeq < existingSeq) {
                                    return@update current
                                }
                                current.copy(detailState = PullRequestDetailLoadState.Loaded(detailRes.value))
                            }
                        }
                    }
                }
            }
        }
    }

    fun requestMergeConfirmation() {
        val state = _uiState.value
        if (state.isPerformingAction) return
        val detail = state.activeDetail ?: return
        mergeGuardFailureReason(detail)?.let { reason ->
            _uiState.update {
                it.copy(
                    actionMessage = reason,
                    actionMessageTone = PrFeedbackTone.WARNING,
                    actionMessagePrId = detail.summary.prId,
                )
            }
            return
        }
        _uiState.update {
            it.copy(
                pendingConfirmation = PendingPrConfirmation.Merge(
                    prId = detail.summary.prId,
                    number = detail.summary.number,
                    headSha = detail.summary.headSha,
                    method = it.selectedMergeMethod,
                ),
            )
        }
    }

    fun requestApproveConfirmation() {
        val state = _uiState.value
        if (state.isPerformingAction) return
        val detail = state.activeDetail ?: return
        _uiState.update {
            it.copy(
                pendingConfirmation = PendingPrConfirmation.Approve(
                    prId = detail.summary.prId,
                    number = detail.summary.number,
                    headSha = detail.summary.headSha,
                ),
            )
        }
    }

    fun requestChangesConfirmation() {
        val state = _uiState.value
        if (state.isPerformingAction) return
        val detail = state.activeDetail ?: return
        val trimmed = state.reviewFeedbackDraft.trim()
        if (trimmed.isEmpty()) {
            _uiState.update {
                it.copy(
                    actionMessage = "Enter review feedback before requesting changes.",
                    actionMessageTone = PrFeedbackTone.WARNING,
                    actionMessagePrId = detail.summary.prId,
                )
            }
            return
        }
        _uiState.update {
            it.copy(
                pendingConfirmation = PendingPrConfirmation.RequestChanges(
                    prId = detail.summary.prId,
                    number = detail.summary.number,
                    headSha = detail.summary.headSha,
                    body = trimmed,
                ),
            )
        }
    }

    fun requestCloseOrReopenConfirmation() {
        val state = _uiState.value
        if (state.isPerformingAction) return
        val detail = state.activeDetail ?: return
        val pending: PendingPrConfirmation = when (detail.summary.state) {
            PrState.CLOSED -> PendingPrConfirmation.Reopen(
                detail.summary.prId,
                detail.summary.number,
                detail.summary.headSha,
            )
            PrState.OPEN, PrState.DRAFT -> PendingPrConfirmation.Close(
                detail.summary.prId,
                detail.summary.number,
                detail.summary.headSha,
            )
            PrState.MERGED -> return
        }
        _uiState.update { it.copy(pendingConfirmation = pending) }
    }

    fun cancelConfirmation() {
        _uiState.update { it.copy(pendingConfirmation = null) }
    }

    fun confirmPendingAction() {
        val state = _uiState.value
        val pending = state.pendingConfirmation ?: return
        if (state.isPerformingAction) return
        val observedDetailGen = detailGeneration
        val submittedDraft = if (pending is PendingPrConfirmation.RequestChanges) {
            state.reviewFeedbackDraft
        } else {
            null
        }
        _uiState.update {
            it.copy(
                pendingConfirmation = null,
                isPerformingAction = true,
                actionMessage = null,
                actionMessageTone = PrFeedbackTone.INFO,
            )
        }

        val action: PrActionKind = when (pending) {
            is PendingPrConfirmation.Merge -> PrActionKind.Merge(pending.method, pending.headSha)
            is PendingPrConfirmation.Approve -> PrActionKind.Approve(pending.headSha)
            is PendingPrConfirmation.RequestChanges -> PrActionKind.RequestChanges(pending.body, pending.headSha)
            is PendingPrConfirmation.Close -> PrActionKind.Close(pending.headSha)
            is PendingPrConfirmation.Reopen -> PrActionKind.Reopen(pending.headSha)
        }

        activeScope.launch {
            when (val res = activeClient.performPullRequestAction(pending.prId, action)) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(
                        isPerformingAction = false,
                        actionMessage = res.message,
                        actionMessageTone = PrFeedbackTone.DANGER,
                        actionMessagePrId = pending.prId,
                    )
                }
                is CoreValueResult.Success -> {
                    ++detailMutationGeneration
                    _uiState.update { current ->
                        // Reconcile against the currently open PR by PR identity + observedSeq even if reopened mid-flight.
                        val matchingOpenPr = current.selectedPrId == pending.prId
                        val nextDetailState = if (matchingOpenPr) {
                            val existingSeq = current.activeDetail?.summary?.observedSeq
                            if (existingSeq == null || res.value.summary.observedSeq >= existingSeq) {
                                PullRequestDetailLoadState.Loaded(res.value)
                            } else {
                                current.detailState
                            }
                        } else {
                            current.detailState
                        }
                        val sameDetailSession = observedDetailGen == detailGeneration && matchingOpenPr
                        val nextDraft = if (sameDetailSession &&
                            submittedDraft != null &&
                            current.reviewFeedbackDraft == submittedDraft
                        ) {
                            ""
                        } else {
                            current.reviewFeedbackDraft
                        }
                        current.copy(
                            isPerformingAction = false,
                            detailState = nextDetailState,
                            reviewFeedbackDraft = nextDraft,
                            actionMessage = "Updated PR #${res.value.summary.number} (${res.value.summary.state.label}).",
                            actionMessageTone = PrFeedbackTone.INFO,
                            actionMessagePrId = pending.prId,
                        )
                    }
                    load(preserveActionMessage = true)
                }
            }
        }
    }

    companion object {
        fun factory(
            coreClient: GoatCoreClient,
        ): ViewModelProvider.Factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(PullRequestsViewModel::class.java)) {
                    "Unsupported ViewModel class: ${modelClass.name}"
                }
                return PullRequestsViewModel(coreClient = coreClient) as T
            }
        }
    }
}
