package si.goat.mobile.features.pullrequests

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
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
) {
    private val _uiState = MutableStateFlow(PullRequestsUiState())
    val uiState: StateFlow<PullRequestsUiState> = _uiState.asStateFlow()

    private var listGeneration = 0L
    private var detailGeneration = 0L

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
            )
        }
        scope.launch {
            when (val res = coreClient.loadPullRequests(filter)) {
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

    fun openDetail(prId: String) {
        val gen = ++detailGeneration
        _uiState.update {
            it.copy(
                selectedPrId = prId,
                detailState = PullRequestDetailLoadState.Loading,
                actionMessage = null,
            )
        }
        scope.launch {
            when (val res = coreClient.loadPullRequestDetail(prId)) {
                is CoreValueResult.Failure -> {
                    if (gen != detailGeneration) return@launch
                    _uiState.update { it.copy(detailState = PullRequestDetailLoadState.Failed(res.message)) }
                }
                is CoreValueResult.Success -> {
                    if (gen != detailGeneration) return@launch
                    _uiState.update { it.copy(detailState = PullRequestDetailLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    fun closeDetail() {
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
        _uiState.update { it.copy(actionMessage = null) }
        scope.launch {
            when (val res = coreClient.setPullRequestWatched(prId, !currentlyWatched)) {
                is CoreValueResult.Failure -> _uiState.update { it.copy(actionMessage = res.message) }
                is CoreValueResult.Success -> {
                    val updated = res.value
                    _uiState.update {
                        it.copy(
                            actionMessage = if (updated.watched) "Watching PR #${updated.number}." else "Unwatched PR #${updated.number}.",
                        )
                    }
                    load(preserveActionMessage = true)
                    if (_uiState.value.selectedPrId == prId) {
                        val detailRes = coreClient.loadPullRequestDetail(prId)
                        if (detailRes is CoreValueResult.Success) {
                            _uiState.update { it.copy(detailState = PullRequestDetailLoadState.Loaded(detailRes.value)) }
                        }
                    }
                }
            }
        }
    }

    fun requestMergeConfirmation() {
        val detail = _uiState.value.activeDetail ?: return
        mergeGuardFailureReason(detail)?.let { reason ->
            _uiState.update { it.copy(actionMessage = reason) }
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
        val detail = _uiState.value.activeDetail ?: return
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
        val detail = state.activeDetail ?: return
        val trimmed = state.reviewFeedbackDraft.trim()
        if (trimmed.isEmpty()) {
            _uiState.update { it.copy(actionMessage = "Enter review feedback before requesting changes.") }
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
        val detail = _uiState.value.activeDetail ?: return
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
        _uiState.update { it.copy(pendingConfirmation = null, isPerformingAction = true, actionMessage = null) }

        val action: PrActionKind = when (pending) {
            is PendingPrConfirmation.Merge -> PrActionKind.Merge(pending.method, pending.headSha)
            is PendingPrConfirmation.Approve -> PrActionKind.Approve(pending.headSha)
            is PendingPrConfirmation.RequestChanges -> PrActionKind.RequestChanges(pending.body, pending.headSha)
            is PendingPrConfirmation.Close -> PrActionKind.Close(pending.headSha)
            is PendingPrConfirmation.Reopen -> PrActionKind.Reopen(pending.headSha)
        }

        scope.launch {
            when (val res = coreClient.performPullRequestAction(pending.prId, action)) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isPerformingAction = false, actionMessage = res.message)
                }
                is CoreValueResult.Success -> {
                    _uiState.update {
                        it.copy(
                            isPerformingAction = false,
                            detailState = PullRequestDetailLoadState.Loaded(res.value),
                            reviewFeedbackDraft = "",
                            actionMessage = "Updated PR #${res.value.summary.number} (${res.value.summary.state.label}).",
                        )
                    }
                    load(preserveActionMessage = true)
                }
            }
        }
    }
}
