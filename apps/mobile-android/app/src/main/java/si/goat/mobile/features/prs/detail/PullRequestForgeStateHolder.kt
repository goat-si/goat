package si.goat.mobile.features.prs.detail

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.hostCallNotAttached
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.LiveHostRuntimeRegistry
import si.goat.mobile.features.prs.LivePullRequestCoreCalls
import si.goat.mobile.features.prs.LivePullRequestCoreCalls.PullRequestAssigneeCandidate
import si.goat.mobile.features.prs.LivePullRequestCoreCalls.PullRequestAssigneeCandidateList
import si.goat.mobile.features.prs.LivePullRequestCoreCalls.PullRequestCheckLogResult
import si.goat.mobile.features.prs.LivePullRequestCoreCalls.PullRequestDeploymentSummary
import si.goat.mobile.features.prs.LivePullRequestCoreCalls.PullRequestMilestoneCandidate
import si.goat.mobile.features.prs.LivePullRequestCoreCalls.PullRequestMilestoneCandidateList
import si.goat.mobile.features.prs.data.PullRequestCheck
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestUpdateInput

/** The host calls behind the Manage sheet, answered by the existing [LivePullRequestCoreCalls] methods. */
internal interface PullRequestForgeCalls {
    suspend fun deployments(ref: PullRequestRef): CoreValueResult<List<PullRequestDeploymentSummary>>
    suspend fun checkLog(ref: PullRequestRef, checkUrl: String): CoreValueResult<PullRequestCheckLogResult>
    suspend fun assignees(ref: PullRequestRef, query: String): CoreValueResult<PullRequestAssigneeCandidateList>
    suspend fun setAssignee(ref: PullRequestRef, login: String, assigned: Boolean): CoreValueResult<Unit>
    suspend fun milestones(ref: PullRequestRef, query: String): CoreValueResult<PullRequestMilestoneCandidateList>
    suspend fun setMilestone(ref: PullRequestRef, number: Int?): CoreValueResult<Unit>
    suspend fun baseBranches(ref: PullRequestRef): CoreValueResult<List<String>>
    suspend fun setBaseBranch(ref: PullRequestRef, branch: String): CoreValueResult<Unit>
}

/** The Manage calls of [client], or null when it reaches no real host (previews, unbound clients). */
internal fun pullRequestForgeCallsFor(client: GoatCoreClient): PullRequestForgeCalls? {
    if (client is PullRequestForgeCalls) return client
    if (!LiveHostRuntimeRegistry.reachesLiveHosts(client)) return null
    return object : PullRequestForgeCalls {
        private var resolved: LivePullRequestCoreCalls? = null

        private suspend fun <T> call(block: suspend (LivePullRequestCoreCalls) -> CoreValueResult<T>): CoreValueResult<T> {
            val live = resolved ?: LiveHostRuntimeRegistry.resolve(client)?.let { LivePullRequestCoreCalls(it) }?.also { resolved = it }
            return live?.let { block(it) } ?: hostCallNotAttached()
        }

        override suspend fun deployments(ref: PullRequestRef) = call { it.loadPullRequestDeployments(ref) }
        override suspend fun checkLog(ref: PullRequestRef, checkUrl: String) = call { it.loadPullRequestCheckLog(ref, checkUrl) }
        override suspend fun assignees(ref: PullRequestRef, query: String) = call { it.loadPullRequestAssigneeCandidates(ref, query) }
        override suspend fun setAssignee(ref: PullRequestRef, login: String, assigned: Boolean) =
            call { it.setPullRequestAssignees(ref, listOf(login), assigned) }
        override suspend fun milestones(ref: PullRequestRef, query: String) = call { it.loadPullRequestMilestoneCandidates(ref, query) }
        override suspend fun setMilestone(ref: PullRequestRef, number: Int?) = call { it.setPullRequestMilestone(ref, number) }
        override suspend fun baseBranches(ref: PullRequestRef) = call { it.loadPullRequestBaseCandidates(ref) }
        override suspend fun setBaseBranch(ref: PullRequestRef, branch: String) =
            call { it.updatePullRequestWithBase(PullRequestUpdateInput(ref), branch) }
    }
}

internal enum class PullRequestForgePage { HOME, BASE, ASSIGNEES, MILESTONE, DEPLOYMENTS, CHECKS, CHECK_LOG }

internal data class PullRequestForgeUiState(
    /** Null while the sheet is closed. */
    val page: PullRequestForgePage? = null,
    val query: String = "",
    val isLoading: Boolean = false,
    val isSaving: Boolean = false,
    val error: String? = null,
    val baseBranches: List<String> = emptyList(),
    val pendingBase: String? = null,
    val assignees: List<PullRequestAssigneeCandidate> = emptyList(),
    val milestones: List<PullRequestMilestoneCandidate> = emptyList(),
    /** The host sent only part of the list; searching finds the rest. */
    val isTruncated: Boolean = false,
    val deployments: List<PullRequestDeploymentSummary> = emptyList(),
    val check: PullRequestCheck? = null,
    val checkLog: PullRequestCheckLogResult? = null,
)

/** State of the Manage sheet of one pull request. [onChanged] runs after a write, so the detail reads again. */
internal class PullRequestForgeStateHolder(
    private val calls: PullRequestForgeCalls,
    private val scope: CoroutineScope,
    private val onChanged: () -> Unit,
) {
    private val _uiState = MutableStateFlow(PullRequestForgeUiState())
    val uiState: StateFlow<PullRequestForgeUiState> = _uiState.asStateFlow()

    /** The pull request on screen; the detail route can move to another machine that has the repository. */
    private var ref: PullRequestRef? = null
    private var readJob: Job? = null

    fun attach(next: PullRequestRef) {
        if (next == ref) return
        if (ref != null) close()
        ref = next
    }

    fun openHome() = show(PullRequestForgePage.HOME)

    fun close() {
        readJob?.cancel()
        _uiState.update { PullRequestForgeUiState(isSaving = it.isSaving) }
    }

    fun back() = when (_uiState.value.page) {
        null, PullRequestForgePage.HOME -> close()
        PullRequestForgePage.CHECK_LOG -> show(PullRequestForgePage.CHECKS)
        else -> show(PullRequestForgePage.HOME)
    }

    fun open(page: PullRequestForgePage) {
        show(page)
        load()
    }

    fun openCheckLog(check: PullRequestCheck) {
        show(PullRequestForgePage.CHECK_LOG)
        _uiState.update { it.copy(check = check) }
        load()
    }

    fun search(query: String) {
        _uiState.update { it.copy(query = query.take(MAX_QUERY)) }
        load(delayMs = SEARCH_DELAY_MS)
    }

    fun retry() = load()

    private fun show(page: PullRequestForgePage) {
        readJob?.cancel()
        _uiState.update { PullRequestForgeUiState(page = page, isSaving = it.isSaving) }
    }

    private fun load(delayMs: Long = 0L, keepError: Boolean = false) {
        val target = ref ?: return
        val state = _uiState.value
        val query = state.query.trim()
        readJob?.cancel()
        _uiState.update { it.copy(isLoading = true, error = if (keepError) it.error else null) }
        readJob = scope.launch {
            if (delayMs > 0L) delay(delayMs)
            when (state.page) {
                PullRequestForgePage.BASE -> calls.baseBranches(target).show { copy(baseBranches = it) }
                PullRequestForgePage.ASSIGNEES ->
                    calls.assignees(target, query).show { copy(assignees = it.candidates, isTruncated = it.truncated) }
                PullRequestForgePage.MILESTONE ->
                    calls.milestones(target, query).show { copy(milestones = it.candidates, isTruncated = it.truncated) }
                PullRequestForgePage.DEPLOYMENTS -> calls.deployments(target).show { copy(deployments = it) }
                PullRequestForgePage.CHECK_LOG -> state.check?.url?.let { url -> calls.checkLog(target, url).show { copy(checkLog = it) } }
                PullRequestForgePage.HOME, PullRequestForgePage.CHECKS, null -> Unit
            }
            _uiState.update { it.copy(isLoading = false) }
        }
    }

    private inline fun <T> CoreValueResult<T>.show(crossinline apply: PullRequestForgeUiState.(T) -> PullRequestForgeUiState) = when (this) {
        is CoreValueResult.Success -> _uiState.update { it.apply(value) }
        is CoreValueResult.Failure -> _uiState.update { it.copy(error = message) }
    }

    fun toggleAssignee(candidate: PullRequestAssigneeCandidate) {
        val assigned = !candidate.isAssigned
        write({ calls.setAssignee(it, candidate.login, assigned) }) {
            copy(assignees = assignees.map { if (it.id == candidate.id) it.copy(isAssigned = assigned) else it })
        }
    }

    fun selectMilestone(number: Int?) = write({ calls.setMilestone(it, number) }) {
        copy(milestones = milestones.map { it.copy(isCurrent = it.number == number) })
    }

    /** A new base changes the diff and can drop approvals, so it asks first. */
    fun requestBase(branch: String) = _uiState.update { it.copy(pendingBase = branch) }

    fun cancelBase() = _uiState.update { it.copy(pendingBase = null) }

    fun confirmBase() {
        val branch = _uiState.value.pendingBase ?: return
        cancelBase()
        write({ calls.setBaseBranch(it, branch) }) { PullRequestForgeUiState(page = PullRequestForgePage.HOME) }
    }

    private fun write(
        send: suspend (PullRequestRef) -> CoreValueResult<Unit>,
        applied: PullRequestForgeUiState.() -> PullRequestForgeUiState,
    ) {
        val target = ref ?: return
        val page = _uiState.value.page ?: return
        if (_uiState.value.isSaving) return
        readJob?.cancel()
        _uiState.update { it.copy(isSaving = true, isLoading = false, error = null) }
        scope.launch {
            val result = send(target)
            val stillOpen = ref == target && _uiState.value.page == page
            _uiState.update { it.copy(isSaving = false) }
            when (result) {
                is CoreValueResult.Success -> {
                    if (stillOpen) _uiState.update { it.applied() }
                    onChanged()
                }
                is CoreValueResult.Failure -> if (stillOpen) {
                    _uiState.update { it.copy(error = result.message) }
                    // The write may have landed before the answer was lost; show what the forge has now.
                    load(keepError = true)
                }
            }
        }
    }

    private companion object {
        const val SEARCH_DELAY_MS = 250L
        const val MAX_QUERY = 100
    }
}
