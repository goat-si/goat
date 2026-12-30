package si.goat.mobile.features.prs.sheets

import si.goat.mobile.features.prs.data.PullRequestRefreshSignals
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestLabelCandidate
import si.goat.mobile.features.prs.data.PullRequestLabelCandidateList
import si.goat.mobile.features.prs.data.PullRequestPermissions
import si.goat.mobile.features.prs.data.PullRequestTarget

data class PendingLabelChange(
    val name: String,
    val applied: Boolean,
)

data class PullRequestLabelsUiState(
    val target: PullRequestTarget,
    val query: String = "",
    val candidates: List<PullRequestLabelCandidate> = emptyList(),
    val truncated: Boolean = false,
    val isLoading: Boolean = true,
    val loadError: String? = null,
    val allowed: Boolean = false,
    val readOnlyReason: String? = null,
    val pending: PendingLabelChange? = null,
    val actionError: String? = null,
) {
    fun isSelected(candidate: PullRequestLabelCandidate): Boolean =
        if (pending?.name == candidate.name) pending.applied else candidate.isApplied
}

/** A forge can list one name twice, for example for a project and its group. A change applies to the name, so one row stands for all. */
private fun PullRequestLabelCandidateList.withUniqueNames() =
    copy(candidates = candidates.groupBy { it.name }.values.map { same -> same.firstOrNull { it.isApplied } ?: same.first() })

/**
 * State holder for [PullRequestLabelsScreen] (`PullRequestLabelsScreen.tsx:55-192`).
 * Preserves host order (never re-sorts on toggle so rows do not move under a tap), shows optimistic
 * selection while `setPullRequestLabels` is in flight, and reverts on failure.
 */
class PullRequestLabelsStateHolder(
    private val coreClient: GoatCoreClient,
    private val target: PullRequestTarget,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
) {
    private val _uiState = MutableStateFlow(PullRequestLabelsUiState(target = target))
    val uiState: StateFlow<PullRequestLabelsUiState> = _uiState.asStateFlow()

    private var environment: PullRequestEnvironment? = null
    private var detail: PullRequestDetail? = null
    private var loaded: PullRequestLabelCandidateList? = null
    private var isLoading: Boolean = true
    private var loadError: String? = null
    private var query: String = ""
    private var pending: PendingLabelChange? = null
    private var actionError: String? = null

    init {
        refresh()
    }

    fun refresh() {
        scope.launch(dispatcher) {
            isLoading = loaded == null
            loadError = null
            recompute()

            val envResult = coreClient.loadPullRequestEnvironments()
            if (envResult is CoreValueResult.Success) {
                environment = envResult.value.firstOrNull { it.id == target.environmentId }
            }
            val detailResult = coreClient.loadPullRequestDetail(target.ref)
            if (detailResult is CoreValueResult.Success) {
                detail = detailResult.value
            }
            when (val labelsResult = coreClient.loadPullRequestLabelCandidates(target.ref)) {
                is CoreValueResult.Success -> {
                    loaded = labelsResult.value.withUniqueNames()
                    loadError = null
                }
                is CoreValueResult.Failure -> {
                    loadError = labelsResult.message
                }
            }
            isLoading = false
            recompute()
        }
    }

    fun updateQuery(next: String) {
        query = next
        recompute()
    }

    fun toggleLabel(candidate: PullRequestLabelCandidate) {
        val current = _uiState.value
        if (!current.allowed || pending != null) return
        val nextApplied = !candidate.isApplied
        scope.launch(dispatcher) {
            pending = PendingLabelChange(candidate.name, nextApplied)
            actionError = null
            recompute()

            val result = coreClient.setPullRequestLabels(
                ref = target.ref,
                labels = listOf(candidate.name),
                applied = nextApplied,
            )
            pending = null
            when (result) {
                is CoreValueResult.Failure -> {
                    actionError = result.message.ifBlank { "Couldn't update this label. Try again." }
                    recompute()
                }
                is CoreValueResult.Success -> {
                    coreClient.invalidatePullRequests(target.environmentId, target.ref)
                    PullRequestRefreshSignals.changed(target)
                    when (val refreshed = coreClient.loadPullRequestLabelCandidates(target.ref)) {
                        is CoreValueResult.Success -> loaded = refreshed.value.withUniqueNames()
                        is CoreValueResult.Failure -> {
                            loaded = loaded?.copy(
                                candidates = loaded!!.candidates.map { item ->
                                    if (item.name == candidate.name) item.copy(isApplied = nextApplied) else item
                                },
                            )
                        }
                    }
                    recompute()
                }
            }
        }
    }

    private fun recompute() {
        val pr = detail
        val permissions = PullRequestPermissions.of(environment, pr)
        val allowed = permissions.canWrite &&
            pr?.capabilities?.labels == true &&
            pr.viewerPermissions.labels != false
        // Name the first thing in the way (`PullRequestLabelsScreen.tsx:66-76`).
        val readOnlyReason = when {
            pr == null || allowed -> null
            !permissions.connected -> "Reconnect to change labels."
            !permissions.canWrite -> "This device isn't allowed to change source control on this environment."
            !pr.capabilities.labels -> "This provider doesn't support changing labels."
            else -> "Changing labels needs triage access on this repository."
        }
        val needle = query.trim().lowercase()
        val filtered = loaded?.candidates.orEmpty().filter { candidate ->
            if (needle.isEmpty()) {
                true
            } else {
                "${candidate.name} ${candidate.description.orEmpty()}".lowercase().contains(needle)
            }
        }

        _uiState.value = PullRequestLabelsUiState(
            target = target,
            query = query,
            candidates = filtered,
            truncated = loaded?.truncated == true,
            isLoading = isLoading && loaded == null,
            loadError = loadError,
            allowed = allowed,
            readOnlyReason = readOnlyReason,
            pending = pending,
            actionError = actionError,
        )
    }
}
