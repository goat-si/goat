package si.goat.mobile.features.prs.sheets

import si.goat.mobile.features.prs.data.PullRequestRefreshSignals
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestPermissions
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidate
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidateList
import si.goat.mobile.features.prs.data.PullRequestReviewerKind
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestTarget

private const val REVIEWER_SEARCH_DEBOUNCE_MS = 250L

/**
 * Port of `packages/goat2-client/src/shared/pullRequestReviewers.ts:52-60`.
 */
enum class ReviewerTruncation {
    UNSEARCHABLE,
    SEARCHABLE,
    SEARCH_FAILED,
    SEARCH_TRUNCATED,
}

data class ReviewerCandidateViewResult(
    val candidates: List<PullRequestReviewerCandidate>,
    val searchPending: Boolean,
    val searchError: String?,
    val truncation: ReviewerTruncation?,
)

internal fun reviewerKey(kind: PullRequestReviewerKind, id: String): String = "${kind.wire}:$id"

/** Port of `mergeReviewerCandidates` (`pullRequestReviewers.ts:15-34`). */
fun mergeReviewerCandidates(
    loaded: List<PullRequestReviewerCandidate>,
    searched: List<PullRequestReviewerCandidate>,
    query: String,
): List<PullRequestReviewerCandidate> {
    val needle = query.trim().lowercase()
    val known = loaded.mapTo(HashSet()) { reviewerKey(it.kind, it.id) }
    val hostMatches = searched.mapTo(HashSet()) { reviewerKey(it.kind, it.id) }
    val keptLoaded = loaded.filter { candidate ->
        reviewerKey(candidate.kind, candidate.id) in hostMatches ||
            needle.isEmpty() ||
            candidate.login.lowercase().contains(needle) ||
            candidate.name.orEmpty().lowercase().contains(needle)
    }
    val extras = searched.filter { reviewerKey(it.kind, it.id) !in known }
    return keptLoaded + extras
}

/** Port of `hostReviewerQuery` (`pullRequestReviewers.ts:44-50`). */
fun hostReviewerQuery(
    loaded: PullRequestReviewerCandidateList?,
    searchable: Boolean,
    debouncedQuery: String,
): String? {
    val debounced = debouncedQuery.trim()
    return if (searchable && loaded?.truncated == true && debounced.isNotEmpty()) debounced else null
}

/** Port of `reviewerCandidateView` (`pullRequestReviewers.ts:62-111`). */
fun reviewerCandidateView(
    loaded: PullRequestReviewerCandidateList?,
    searchable: Boolean,
    query: String,
    debouncedQuery: String,
    searchData: PullRequestReviewerCandidateList?,
    searchPending: Boolean,
    searchError: String?,
): ReviewerCandidateViewResult {
    val trimmed = query.trim()
    val hostQuery = hostReviewerQuery(loaded, searchable, debouncedQuery)
    val searched = hostQuery != null && hostQuery == trimmed
    val candidates = mergeReviewerCandidates(
        loaded = loaded?.candidates.orEmpty(),
        searched = if (searched) searchData?.candidates.orEmpty() else emptyList(),
        query = trimmed,
    )
    val searching = searchable && loaded?.truncated == true && trimmed.isNotEmpty()
    val effectiveSearchError = if (searched) searchError else null
    val truncation = when {
        loaded?.truncated != true -> null
        !searchable -> ReviewerTruncation.UNSEARCHABLE
        trimmed.isEmpty() -> ReviewerTruncation.SEARCHABLE
        !searched -> null
        effectiveSearchError != null -> ReviewerTruncation.SEARCH_FAILED
        searchData?.truncated == true -> ReviewerTruncation.SEARCH_TRUNCATED
        else -> null
    }
    return ReviewerCandidateViewResult(
        candidates = candidates,
        searchPending = candidates.isEmpty() && searching && (!searched || searchPending),
        searchError = effectiveSearchError,
        truncation = truncation,
    )
}

/** Exact RN truncation footer copy (`PullRequestReviewersScreen.tsx:44-62`). */
fun reviewerTruncationLabel(truncation: ReviewerTruncation, error: String?): String = when (truncation) {
    ReviewerTruncation.UNSEARCHABLE ->
        "The provider has more reviewers than it returned. Find additional reviewers on the provider."
    ReviewerTruncation.SEARCHABLE ->
        "The provider has more reviewers than are listed here. Search to find them."
    ReviewerTruncation.SEARCH_FAILED ->
        if (!error.isNullOrBlank()) {
            "Only listed reviewers are matched: the provider search failed. $error"
        } else {
            "Only listed reviewers are matched: the provider search failed."
        }
    ReviewerTruncation.SEARCH_TRUNCATED ->
        "More reviewers match than the provider returned. Keep typing to narrow it down."
}

data class PullRequestReviewersUiState(
    val target: PullRequestTarget,
    val detail: PullRequestDetail? = null,
    val detailLoading: Boolean = true,
    val detailError: String? = null,
    val listCandidates: Boolean = true,
    val allowed: Boolean = false,
    val query: String = "",
    val candidates: List<PullRequestReviewerCandidate> = emptyList(),
    val isLoadingCandidates: Boolean = true,
    val loadError: String? = null,
    val searchPending: Boolean = false,
    val searchError: String? = null,
    val truncation: ReviewerTruncation? = null,
    val pendingKey: String? = null,
    val actionError: String? = null,
    val terminology: ChangeRequestTerminology = ChangeRequestTerminology.UNKNOWN,
) {
    val subtitle: String get() = "#${target.number} · ${target.repository}"
    val queryError: String? get() = loadError ?: searchError
}

/**
 * State holder for [PullRequestReviewersScreen] (`PullRequestReviewersScreen.tsx:120-396`).
 * Supports candidate listing, local + debounced host search when truncated, requested-first sorting,
 * team & user toggling, and manual reviewer ID fallback when `listCandidates` is false.
 */
class PullRequestReviewersStateHolder(
    private val coreClient: GoatCoreClient,
    private val target: PullRequestTarget,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
    private val debounceMs: Long = REVIEWER_SEARCH_DEBOUNCE_MS,
) {
    private val _uiState = MutableStateFlow(PullRequestReviewersUiState(target = target))
    val uiState: StateFlow<PullRequestReviewersUiState> = _uiState.asStateFlow()

    private var environment: PullRequestEnvironment? = null
    private var detail: PullRequestDetail? = null
    private var detailLoading: Boolean = true
    private var detailError: String? = null
    private var loaded: PullRequestReviewerCandidateList? = null
    private var candidatesLoading: Boolean = true
    private var candidatesError: String? = null
    private var query: String = ""
    private var debouncedQuery: String = ""
    private var searchData: PullRequestReviewerCandidateList? = null
    private var searchLoading: Boolean = false
    private var searchError: String? = null
    private var pendingKey: String? = null
    private var actionError: String? = null
    private var searchJob: Job? = null

    init {
        refreshAll()
    }

    fun refreshAll() {
        scope.launch(dispatcher) {
            detailLoading = detail == null
            detailError = null
            recompute()

            val envResult = coreClient.loadPullRequestEnvironments()
            if (envResult is CoreValueResult.Success) {
                environment = envResult.value.firstOrNull { it.id == target.environmentId }
            }
            when (val detailResult = coreClient.loadPullRequestDetail(target.ref)) {
                is CoreValueResult.Success -> {
                    detail = detailResult.value
                    detailError = null
                }
                is CoreValueResult.Failure -> {
                    detailError = detailResult.message
                }
            }
            detailLoading = false
            recompute()

            if (detail?.capabilities?.reviewers?.listCandidates == true) {
                loadInitialCandidates()
            } else {
                candidatesLoading = false
                recompute()
            }
        }
    }

    fun retry() {
        if (candidatesError != null || loaded == null) {
            scope.launch(dispatcher) { loadInitialCandidates() }
        } else {
            val activeHostQuery = hostReviewerQuery(
                loaded = loaded,
                searchable = detail?.capabilities?.reviewers?.searchCandidates == true,
                debouncedQuery = debouncedQuery,
            )
            if (activeHostQuery != null) {
                runHostSearch(activeHostQuery)
            } else {
                refreshAll()
            }
        }
    }

    fun updateQuery(next: String) {
        query = next
        searchJob?.cancel()
        val trimmed = next.trim()
        recompute()
        val searchable = detail?.capabilities?.reviewers?.searchCandidates == true
        if (searchable && loaded?.truncated == true && trimmed.isNotEmpty()) {
            searchJob = scope.launch(dispatcher) {
                delay(debounceMs)
                debouncedQuery = trimmed
                runHostSearch(trimmed)
            }
        } else {
            debouncedQuery = trimmed
            searchData = null
            searchLoading = false
            searchError = null
            recompute()
        }
    }

    fun toggleReviewer(candidate: PullRequestReviewerCandidate) {
        val current = _uiState.value
        if (!current.allowed || pendingKey != null) return
        val key = reviewerKey(candidate.kind, candidate.id)
        scope.launch(dispatcher) {
            pendingKey = key
            actionError = null
            recompute()

            val nextRequested = !candidate.isRequested
            val result = coreClient.requestPullRequestReviewers(
                ref = target.ref,
                reviewers = listOf(candidate),
                requested = nextRequested,
            )
            pendingKey = null
            when (result) {
                is CoreValueResult.Failure -> {
                    actionError = result.message.ifBlank {
                        "Couldn't update this review request. Try again."
                    }
                    recompute()
                }
                is CoreValueResult.Success -> {
                    coreClient.invalidatePullRequests(target.environmentId, target.ref)
                    PullRequestRefreshSignals.changed(target)
                    loadInitialCandidates()
                    val activeHostQuery = hostReviewerQuery(
                        loaded = loaded,
                        searchable = detail?.capabilities?.reviewers?.searchCandidates == true,
                        debouncedQuery = debouncedQuery,
                    )
                    if (activeHostQuery != null) {
                        runHostSearch(activeHostQuery)
                    }
                }
            }
        }
    }

    fun submitManualId(requested: Boolean) {
        val current = _uiState.value
        val trimmed = query.trim()
        if (!current.allowed || trimmed.isEmpty() || pendingKey != null) return
        val candidate = PullRequestReviewerCandidate(
            id = trimmed,
            kind = PullRequestReviewerKind.USER,
            login = trimmed,
            isRequested = !requested,
        )
        scope.launch(dispatcher) {
            pendingKey = reviewerKey(candidate.kind, candidate.id)
            actionError = null
            recompute()

            val result = coreClient.requestPullRequestReviewers(
                ref = target.ref,
                reviewers = listOf(candidate),
                requested = requested,
            )
            pendingKey = null
            when (result) {
                is CoreValueResult.Failure -> {
                    actionError = result.message.ifBlank {
                        "Couldn't update this review request. Try again."
                    }
                    recompute()
                }
                is CoreValueResult.Success -> {
                    coreClient.invalidatePullRequests(target.environmentId, target.ref)
                    PullRequestRefreshSignals.changed(target)
                    query = ""
                    debouncedQuery = ""
                    recompute()
                    refreshAll()
                }
            }
        }
    }

    private suspend fun loadInitialCandidates() {
        candidatesLoading = loaded == null
        candidatesError = null
        recompute()
        when (val result = coreClient.loadPullRequestReviewerCandidates(target.ref, query = null)) {
            is CoreValueResult.Success -> {
                loaded = result.value
                candidatesError = null
            }
            is CoreValueResult.Failure -> {
                candidatesError = result.message
            }
        }
        candidatesLoading = false
        recompute()
    }

    private fun runHostSearch(hostQuery: String) {
        scope.launch(dispatcher) {
            searchLoading = true
            searchError = null
            recompute()
            val result = coreClient.loadPullRequestReviewerCandidates(target.ref, query = hostQuery)
            if (debouncedQuery != hostQuery) return@launch
            searchLoading = false
            when (result) {
                is CoreValueResult.Success -> {
                    searchData = result.value
                    searchError = null
                }
                is CoreValueResult.Failure -> {
                    searchError = result.message
                }
            }
            recompute()
        }
    }

    private fun recompute() {
        val pr = detail
        val permissions = PullRequestPermissions.of(environment, pr)
        val allowed = permissions.canWrite &&
            pr?.state == PullRequestState.OPEN &&
            pr.capabilities.reviewers.request &&
            pr.viewerPermissions.requestReviewers
        val listCandidates = pr?.capabilities?.reviewers?.listCandidates == true
        val view = reviewerCandidateView(
            loaded = loaded,
            searchable = pr?.capabilities?.reviewers?.searchCandidates == true,
            query = query,
            debouncedQuery = debouncedQuery,
            searchData = searchData,
            searchPending = searchLoading,
            searchError = searchError,
        )
        val sorted = view.candidates.sortedWith(
            compareByDescending<PullRequestReviewerCandidate> { it.isRequested }
                .thenBy { it.login },
        )

        _uiState.value = PullRequestReviewersUiState(
            target = target,
            detail = pr,
            detailLoading = detailLoading,
            detailError = detailError,
            listCandidates = listCandidates,
            allowed = allowed,
            query = query,
            candidates = sorted,
            isLoadingCandidates = candidatesLoading && loaded == null,
            loadError = candidatesError,
            searchPending = view.searchPending,
            searchError = view.searchError,
            truncation = view.truncation,
            pendingKey = pendingKey,
            actionError = actionError,
            terminology = ChangeRequestTerminology.forProvider(pr?.provider),
        )
    }
}
