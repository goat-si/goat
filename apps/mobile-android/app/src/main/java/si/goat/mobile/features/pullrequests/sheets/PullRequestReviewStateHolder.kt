package si.goat.mobile.features.pullrequests.sheets

import si.goat.mobile.features.pullrequests.data.PullRequestRefreshSignals
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.pullrequests.data.ChangeRequestTerminology
import si.goat.mobile.features.pullrequests.data.PendingReviewComment
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestEnvironment
import si.goat.mobile.features.pullrequests.data.PullRequestPermissions
import si.goat.mobile.features.pullrequests.data.PullRequestReviewDraftStore
import si.goat.mobile.features.pullrequests.data.PullRequestReviewMode
import si.goat.mobile.features.pullrequests.data.PullRequestReviewVerdict
import si.goat.mobile.features.pullrequests.data.PullRequestSubmitReviewInput
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.data.ReviewDraftState

private const val DRAFT_FLUSH_DEBOUNCE_MS = 200L

internal val REVIEW_VERDICT_ORDER = listOf(
    PullRequestReviewVerdict.COMMENT to "Comment",
    PullRequestReviewVerdict.APPROVE to "Approve",
    PullRequestReviewVerdict.REQUEST_CHANGES to "Request changes",
)

data class PullRequestReviewUiState(
    val mode: PullRequestReviewMode,
    val target: PullRequestTarget,
    val detail: PullRequestDetail? = null,
    val isLoading: Boolean = true,
    val loadError: String? = null,
    val isUnavailable: Boolean = false,
    val draftReady: Boolean = false,
    val draftError: String? = null,
    val body: String = "",
    val pendingComments: List<PendingReviewComment> = emptyList(),
    val offeredVerdicts: List<PullRequestReviewVerdict> = emptyList(),
    val selectedVerdict: PullRequestReviewVerdict? = null,
    val summaryRequired: Boolean = false,
    val stale: Boolean = false,
    val canSubmitComments: Boolean = true,
    val canSubmit: Boolean = false,
    val busy: Boolean = false,
    val submitError: String? = null,
    val terminology: ChangeRequestTerminology = ChangeRequestTerminology.UNKNOWN,
) {
    val reviewing: Boolean get() = mode == PullRequestReviewMode.REVIEW

    val title: String get() = if (reviewing) "Submit review" else "Add comment"

    val subtitle: String
        get() = if (reviewing && detail?.headSha != null) {
            "#${target.number} · reviewing ${detail.headSha.take(7)}"
        } else {
            "#${target.number} · ${target.repository}"
        }

    val submitLabel: String
        get() = when {
            busy -> "Submitting…"
            !reviewing -> "Post comment"
            selectedVerdict == PullRequestReviewVerdict.APPROVE -> "Approve"
            selectedVerdict == PullRequestReviewVerdict.REQUEST_CHANGES -> "Request changes"
            else -> "Submit review"
        }

    val submitEnabled: Boolean get() = canSubmit && !isLoading && loadError == null && !busy
}

/**
 * State holder for [PullRequestReviewScreen] (`PullRequestReviewSheet.tsx:26-272`).
 * Handles both `review` and `comment` modes, permission-filtered verdicts, Forgejo's required
 * summary on `request-changes`, stale inline comment detection, `expectedHeadSha`, debounced draft
 * persistence, and `clearSubmitted` on success.
 */
class PullRequestReviewStateHolder(
    private val coreClient: GoatCoreClient,
    private val drafts: PullRequestReviewDraftStore,
    private val target: PullRequestTarget,
    private val mode: PullRequestReviewMode,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
    private val ioDispatcher: CoroutineDispatcher = dispatcher,
    private val onDismiss: () -> Unit,
    /** Where draft saves run; the app passes a scope that outlives this screen so closing it never drops a save. */
    private val persistScope: CoroutineScope = scope,
) {
    private val _uiState = MutableStateFlow(PullRequestReviewUiState(mode = mode, target = target))
    val uiState: StateFlow<PullRequestReviewUiState> = _uiState.asStateFlow()

    private var environment: PullRequestEnvironment? = null
    private var detail: PullRequestDetail? = null
    private var isLoading: Boolean = true
    private var loadError: String? = null
    private var isUnavailable: Boolean = false
    private var requestedVerdict: PullRequestReviewVerdict = PullRequestReviewVerdict.COMMENT
    private var busy: Boolean = false
    private var submitError: String? = null
    private var draftState: ReviewDraftState = drafts.state.value
    private var flushJob: Job? = null

    init {
        scope.launch(dispatcher) {
            withContext(ioDispatcher) { drafts.load() }
            drafts.state.collectLatest { next ->
                draftState = next
                recompute()
            }
        }
        refresh()
    }

    fun refresh() {
        scope.launch(dispatcher) {
            isLoading = detail == null
            loadError = null
            isUnavailable = false
            recompute()

            val envResult = coreClient.loadPullRequestEnvironments()
            if (envResult is CoreValueResult.Success) {
                environment = envResult.value.firstOrNull { it.id == target.environmentId }
            }
            when (val detailResult = coreClient.loadPullRequestDetail(target.ref)) {
                is CoreValueResult.Success -> {
                    detail = detailResult.value
                    loadError = null
                    isUnavailable = false
                }
                is CoreValueResult.Failure -> {
                    loadError = detailResult.message
                    isUnavailable = detailResult.isUnavailable
                }
            }
            isLoading = false
            recompute()
        }
    }

    fun updateBody(next: String) {
        if (!draftState.ready || busy) return
        val clipped = if (next.length <= 65_536) next else next.take(65_536)
        drafts.update(target) { draft ->
            if (mode == PullRequestReviewMode.REVIEW) {
                draft.copy(summary = clipped)
            } else {
                draft.copy(comment = clipped)
            }
        }
        recompute()
        scheduleFlush()
    }

    fun selectVerdict(verdict: PullRequestReviewVerdict) {
        if (busy) return
        requestedVerdict = verdict
        recompute()
    }

    fun removePendingComment(commentId: String) {
        if (!draftState.ready || busy) return
        drafts.update(target) { draft ->
            draft.copy(comments = draft.comments.filterNot { it.id == commentId })
        }
        recompute()
        scheduleFlush()
    }

    fun flushDrafts() {
        flushJob?.cancel()
        flushJob = null
        persistScope.launch(ioDispatcher) {
            drafts.flush()
        }
    }

    fun submit() {
        if (busy) return
        val current = _uiState.value
        if (!current.canSubmit) {
            submitError = "Add your feedback and check your permissions before submitting."
            recompute()
            return
        }
        scope.launch(dispatcher) {
            busy = true
            submitError = null
            recompute()

            val submitted = drafts.draft(target)
            val reviewing = mode == PullRequestReviewMode.REVIEW
            val verdict = current.selectedVerdict
            val result = if (reviewing && verdict != null) {
                coreClient.submitPullRequestReview(
                    PullRequestSubmitReviewInput(
                        ref = target.ref,
                        verdict = verdict,
                        body = submitted.summary,
                        comments = submitted.comments.map { it.draft },
                        expectedHeadSha = detail?.headSha,
                    ),
                )
            } else {
                coreClient.commentOnPullRequest(target.ref, submitted.comment)
            }

            when (result) {
                is CoreValueResult.Failure -> {
                    busy = false
                    submitError = result.message.ifBlank {
                        "The provider could not complete this action. Try again."
                    }
                    recompute()
                }
                is CoreValueResult.Success -> {
                    drafts.update(target) { existing ->
                        if (reviewing) {
                            PullRequestReviewDraftStore.clearSubmitted(existing, submitted)
                        } else {
                            existing.copy(
                                comment = if (existing.comment == submitted.comment) "" else existing.comment,
                            )
                        }
                    }
                    flushJob?.cancel()
                    flushJob = null
                    withContext(ioDispatcher) { drafts.flush() }
                    coreClient.invalidatePullRequests(target.environmentId, target.ref)
                    PullRequestRefreshSignals.changed(target)
                    busy = false
                    recompute()
                    onDismiss()
                }
            }
        }
    }

    private fun scheduleFlush() {
        flushJob?.cancel()
        flushJob = persistScope.launch(dispatcher) {
            delay(DRAFT_FLUSH_DEBOUNCE_MS)
            withContext(ioDispatcher) { drafts.flush() }
        }
    }

    private fun recompute() {
        val pr = detail
        val permissions = PullRequestPermissions.of(environment, pr)
        val draft = drafts.draft(target)
        val reviewing = mode == PullRequestReviewMode.REVIEW
        val body = if (reviewing) draft.summary else draft.comment
        val offered = REVIEW_VERDICT_ORDER.map { it.first }.filter { it in permissions.verdicts }
        val effectiveVerdict = offered.firstOrNull { it == requestedVerdict } ?: offered.firstOrNull()
        val stale = pr != null && draft.comments.any { it.headSha != pr.headSha }
        val canSubmitComments = draft.comments.isEmpty() || permissions.canInlineComment
        // Forgejo requires a summary when requesting changes, even with inline comments
        // (`PullRequestReviewSheet.tsx:103-106`, `forge-definitions/forgejo/definition.ts:107`).
        val summaryRequired = effectiveVerdict == PullRequestReviewVerdict.REQUEST_CHANGES &&
            pr?.provider == "forgejo"
        val canSubmit = draftState.ready &&
            (!reviewing || (!stale && canSubmitComments)) &&
            if (reviewing) {
                effectiveVerdict != null && if (summaryRequired) {
                    body.trim().isNotEmpty()
                } else {
                    effectiveVerdict == PullRequestReviewVerdict.APPROVE ||
                        body.trim().isNotEmpty() ||
                        draft.comments.isNotEmpty()
                }
            } else {
                permissions.canComment && body.trim().isNotEmpty()
            }

        _uiState.value = PullRequestReviewUiState(
            mode = mode,
            target = target,
            detail = pr,
            isLoading = isLoading,
            loadError = loadError,
            isUnavailable = isUnavailable,
            draftReady = draftState.ready,
            draftError = draftState.error,
            body = body,
            pendingComments = draft.comments,
            offeredVerdicts = offered,
            selectedVerdict = effectiveVerdict,
            summaryRequired = summaryRequired,
            stale = stale,
            canSubmitComments = canSubmitComments,
            canSubmit = canSubmit,
            busy = busy,
            submitError = submitError,
            terminology = ChangeRequestTerminology.forProvider(pr?.provider),
        )
    }
}
