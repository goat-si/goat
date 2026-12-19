package si.goat.mobile.features.git

import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GitBranchMutationOutcome
import si.goat.mobile.core.GitHostCalls
import si.goat.mobile.core.GitLinkedPullRequest
import si.goat.mobile.core.GitPullOutcome
import si.goat.mobile.core.GitPullOutcomeStatus
import si.goat.mobile.core.GitRefKind
import si.goat.mobile.core.GitStackedAction
import si.goat.mobile.core.GitStackedActionOutcome
import si.goat.mobile.core.GitStackedActionRequest
import si.goat.mobile.core.GitThreadStatusSnapshot
import si.goat.mobile.core.GitWorktreeMutationOutcome
import si.goat.mobile.features.pullrequests.data.PullRequestCoreCalls
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Mirrors RN `GitActionResultNotification` (`state/use-vcs-action-state.ts:15-20`).
 */
data class GitActionNotification(
    val isError: Boolean,
    val title: GitText,
    val description: GitText? = null,
    val prUrl: String? = null,
) {
    constructor(
        isError: Boolean,
        title: String,
        description: String? = null,
        prUrl: String? = null,
    ) : this(
        isError = isError,
        title = GitText.Raw(title),
        description = description?.let(GitText::Raw),
        prUrl = prUrl,
    )
}

/**
 * Shared thread-scoped Git action state and per-thread mutation runner mirroring RN
 * `use-vcs-action-state.ts` + `use-selected-thread-git-actions.ts` + `use-selected-thread-git-state.ts`.
 */
object GitActionStateStore {
    data class Snapshot(
        val operationLabels: Map<GoatThreadRef, GitText> = emptyMap(),
        val notifications: Map<GoatThreadRef, GitActionNotification> = emptyMap(),
        val statusRevisions: Map<GoatThreadRef, Long> = emptyMap(),
        val latestStatuses: Map<GoatThreadRef, GitThreadStatusSnapshot> = emptyMap(),
        /** When each running operation started (RN `phaseStartedAtMs`), for "Running for Ns". */
        val operationStartedAtMs: Map<GoatThreadRef, Long> = emptyMap(),
    )

    private val _state = MutableStateFlow(Snapshot())
    val state: StateFlow<Snapshot> = _state.asStateFlow()

    private val runners = ConcurrentHashMap<GoatThreadRef, GitThreadActionRunner>()
    private val nextOperationToken = AtomicLong(1L)
    private val operationTokens = ConcurrentHashMap<GoatThreadRef, Long>()
    private var timerScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val dismissTimers = ConcurrentHashMap<GoatThreadRef, Job>()

    /** RN `RESULT_DISMISS_MS` (state/use-vcs-action-state.ts:28): a success hides itself, a failure stays. */
    const val RESULT_DISMISS_MS = 5_000L

    internal var clock: () -> Long = System::currentTimeMillis

    /** Tests that inspect a recorded success set this to Long.MAX_VALUE (a delay that never fires). */
    internal var resultDismissMs: Long = RESULT_DISMISS_MS

    fun runnerFor(ref: GoatThreadRef): GitThreadActionRunner =
        runners.computeIfAbsent(ref) { GitThreadActionRunner(it, this) }

    fun operationLabelFor(ref: GoatThreadRef): GitText? = _state.value.operationLabels[ref]

    fun notificationFor(ref: GoatThreadRef): GitActionNotification? = _state.value.notifications[ref]

    fun latestStatusFor(ref: GoatThreadRef): GitThreadStatusSnapshot? = _state.value.latestStatuses[ref]

    fun beginOperation(ref: GoatThreadRef, label: GitText) {
        beginTrackedOperation(ref, label)
    }

    fun beginOperation(ref: GoatThreadRef, label: String) {
        beginTrackedOperation(ref, GitText.Raw(label))
    }

    fun endOperation(ref: GoatThreadRef) {
        operationTokens.remove(ref)
        _state.update { current ->
            current.copy(
                operationLabels = current.operationLabels - ref,
                operationStartedAtMs = current.operationStartedAtMs - ref,
            )
        }
    }

    internal fun beginTrackedOperation(ref: GoatThreadRef, label: GitText): Long {
        val token = nextOperationToken.getAndIncrement()
        operationTokens[ref] = token
        dismissTimers.remove(ref)?.cancel()
        val startedAt = clock()
        _state.update { current ->
            current.copy(
                operationLabels = current.operationLabels + (ref to label),
                notifications = current.notifications - ref,
                operationStartedAtMs = current.operationStartedAtMs + (ref to startedAt),
            )
        }
        return token
    }

    internal fun updateTrackedOperation(ref: GoatThreadRef, token: Long, label: GitText) {
        if (operationTokens[ref] != token) return
        _state.update { current ->
            current.copy(operationLabels = current.operationLabels + (ref to label))
        }
    }

    internal fun endTrackedOperation(ref: GoatThreadRef, token: Long) {
        if (!operationTokens.remove(ref, token)) return
        _state.update { current ->
            current.copy(
                operationLabels = current.operationLabels - ref,
                operationStartedAtMs = current.operationStartedAtMs - ref,
            )
        }
    }

    fun showResult(ref: GoatThreadRef, notification: GitActionNotification) {
        dismissTimers.remove(ref)?.cancel()
        _state.update { current ->
            current.copy(notifications = current.notifications + (ref to notification))
        }
        if (notification.isError) return
        dismissTimers[ref] = timerScope.launch {
            delay(resultDismissMs)
            _state.update { current ->
                if (current.notifications[ref] === notification) {
                    current.copy(notifications = current.notifications - ref)
                } else {
                    current
                }
            }
        }
    }

    fun showError(
        ref: GoatThreadRef,
        description: GitText,
        title: GitText = GitText.Res(R.string.a8_git_action_failed),
    ) {
        showResult(ref, GitActionNotification(isError = true, title = title, description = description))
    }

    fun showError(
        ref: GoatThreadRef,
        description: String,
        title: GitText = GitText.Res(R.string.a8_git_action_failed),
    ) {
        showError(ref, GitText.Raw(description), title)
    }

    fun dismissNotification(ref: GoatThreadRef) {
        dismissTimers.remove(ref)?.cancel()
        _state.update { current ->
            current.copy(notifications = current.notifications - ref)
        }
    }

    fun recordLatestStatus(ref: GoatThreadRef, status: GitThreadStatusSnapshot) {
        _state.update { current ->
            current.copy(latestStatuses = current.latestStatuses + (ref to status))
        }
    }

    fun bumpStatusRevision(ref: GoatThreadRef) {
        _state.update { current ->
            val next = (current.statusRevisions[ref] ?: 0L) + 1L
            current.copy(statusRevisions = current.statusRevisions + (ref to next))
        }
    }

    fun clearAllForTest() {
        val existing = runners.values.toList()
        runners.clear()
        existing.forEach { it.cancel() }
        operationTokens.clear()
        timerScope.cancel()
        timerScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        dismissTimers.clear()
        clock = System::currentTimeMillis
        resultDismissMs = RESULT_DISMISS_MS
        _state.value = Snapshot()
    }
}

/**
 * Per-thread Git mutation runner owned by [GitActionStateStore]. Runs every host Git mutation
 * in its own [SupervisorJob] scope on [Dispatchers.Main.immediate] so closing a sheet never
 * cancels an in-flight push, PR creation, commit, pull, branch/worktree, or linked-PR call.
 */
class GitThreadActionRunner internal constructor(
    val ref: GoatThreadRef,
    private val store: GitActionStateStore,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    internal fun cancel() {
        scope.cancel()
    }

    fun runStackedAction(
        gitHostCalls: GitHostCalls,
        request: GitStackedActionRequest,
    ): Deferred<CoreValueResult<GitStackedActionOutcome>> =
        runTracked(GitText.Res(R.string.a8_git_op_running_source_control)) {
            executeStackedAction(gitHostCalls, request)
        }

    fun pullLatest(
        gitHostCalls: GitHostCalls,
    ): Deferred<CoreValueResult<GitPullOutcome>> = runTracked(GitText.Res(R.string.a8_git_op_pulling_latest)) {
        when (val result = gitHostCalls.pullGitBranch(ref.environmentId, ref.threadId)) {
            is CoreValueResult.Success -> {
                val updated = result.value.updatedStatus
                if (updated != null) {
                    store.recordLatestStatus(ref, updated)
                } else {
                    refreshQuietly(gitHostCalls)
                }
                val title = if (result.value.status == GitPullOutcomeStatus.SKIPPED_UP_TO_DATE) {
                    GitText.Res(R.string.a8_git_pull_up_to_date)
                } else {
                    GitText.Res(R.string.a8_git_pulled_latest_on, result.value.refName)
                }
                store.showResult(ref, GitActionNotification(isError = false, title = title))
                store.bumpStatusRevision(ref)
                result
            }
            is CoreValueResult.Failure -> {
                store.showError(ref, result.message)
                result
            }
        }
    }

    fun switchBranch(
        gitHostCalls: GitHostCalls,
        branchName: String,
    ): Deferred<CoreValueResult<GitBranchMutationOutcome>> =
        runTracked(GitText.Res(R.string.a8_git_op_switching_branch)) {
            when (val result = gitHostCalls.switchGitBranch(ref.environmentId, ref.threadId, branchName)) {
                is CoreValueResult.Success -> {
                    val updated = result.value.updatedStatus
                    if (updated != null) {
                        store.recordLatestStatus(ref, updated)
                    } else {
                        refreshQuietly(gitHostCalls)
                    }
                    store.bumpStatusRevision(ref)
                    result
                }
                is CoreValueResult.Failure -> {
                    store.showError(ref, result.message)
                    result
                }
            }
        }

    fun createBranch(
        gitHostCalls: GitHostCalls,
        branchName: String,
        switchRef: Boolean = true,
    ): Deferred<CoreValueResult<GitBranchMutationOutcome>> =
        runTracked(GitText.Res(R.string.a8_git_op_creating_branch)) {
            when (
                val result = gitHostCalls.createGitBranch(
                    environmentId = ref.environmentId,
                    threadId = ref.threadId,
                    branchName = branchName,
                    switchRef = switchRef,
                )
            ) {
                is CoreValueResult.Success -> {
                    val updated = result.value.updatedStatus
                    if (updated != null) {
                        store.recordLatestStatus(ref, updated)
                    } else {
                        refreshQuietly(gitHostCalls)
                    }
                    store.bumpStatusRevision(ref)
                    result
                }
                is CoreValueResult.Failure -> {
                    store.showError(ref, result.message)
                    result
                }
            }
        }

    fun createWorktree(
        gitHostCalls: GitHostCalls,
        baseBranch: String,
        newBranch: String,
        hasRunningTurn: Boolean,
    ): Deferred<CoreValueResult<GitWorktreeMutationOutcome>> =
        runTracked(GitText.Res(R.string.a8_git_op_creating_worktree)) {
            if (hasRunningTurn) {
                store.showError(ref, WORKTREE_MOVE_BUSY_MESSAGE)
                return@runTracked CoreValueResult.Failure("worktree_move_busy")
            }
            when (
                val result = gitHostCalls.createGitWorktree(
                    environmentId = ref.environmentId,
                    threadId = ref.threadId,
                    baseBranch = baseBranch,
                    newBranch = sanitizeFeatureBranchName(newBranch),
                )
            ) {
                is CoreValueResult.Success -> {
                    val updated = result.value.updatedStatus
                    if (updated != null) {
                        store.recordLatestStatus(ref, updated)
                    } else {
                        refreshQuietly(gitHostCalls)
                    }
                    store.bumpStatusRevision(ref)
                    result
                }
                is CoreValueResult.Failure -> {
                    store.showError(ref, result.message)
                    result
                }
            }
        }

    fun moveToFeatureBranchAndRunStackedAction(
        gitHostCalls: GitHostCalls,
        action: GitStackedAction,
        includesCommit: Boolean,
    ): Deferred<CoreValueResult<GitStackedActionOutcome>> {
        if (includesCommit) {
            return runStackedAction(
                gitHostCalls,
                GitStackedActionRequest(action = action, featureBranch = true),
            )
        }
        return runTracked(GitText.Res(R.string.a8_git_op_creating_branch)) { token ->
            val branchesResult = gitHostCalls.listGitBranches(
                environmentId = ref.environmentId,
                threadId = ref.threadId,
                cursor = null,
                limit = 100,
                refKind = GitRefKind.LOCAL,
                refresh = true,
            )
            val refs = when (branchesResult) {
                is CoreValueResult.Success -> dedupeRemoteBranchesWithLocalMatches(branchesResult.value.refs)
                    .filterNot { it.isRemote }
                    .map { it.name }
                is CoreValueResult.Failure -> {
                    store.showError(ref, branchesResult.message)
                    return@runTracked CoreValueResult.Failure(branchesResult.message)
                }
            }
            val newBranchName = resolveAutoFeatureBranchName(refs)
            when (
                val created = gitHostCalls.createGitBranch(
                    environmentId = ref.environmentId,
                    threadId = ref.threadId,
                    branchName = newBranchName,
                    switchRef = true,
                )
            ) {
                is CoreValueResult.Success -> {
                    if (created.value.updatedStatus != null) {
                        store.recordLatestStatus(ref, created.value.updatedStatus)
                    }
                    store.bumpStatusRevision(ref)
                }
                is CoreValueResult.Failure -> {
                    store.showError(ref, created.message)
                    return@runTracked CoreValueResult.Failure(created.message)
                }
            }
            store.updateTrackedOperation(ref, token, GitText.Res(R.string.a8_git_op_running_source_control))
            executeStackedAction(gitHostCalls, GitStackedActionRequest(action = action))
        }
    }

    fun linkPullRequest(
        prCalls: PullRequestCoreCalls,
        gitHostCalls: GitHostCalls,
        reference: String,
        terminology: ChangeRequestTerminology,
    ): Deferred<CoreValueResult<GitThreadStatusSnapshot?>> = runPrMutation(
        gitHostCalls = gitHostCalls,
        operationLabel = GitText.Res(R.string.a8_git_op_linking_cr, terminology.singular),
        failureTitle = GitText.Res(R.string.a8_git_err_link_cr, terminology.singular),
    ) {
        prCalls.linkThreadPullRequest(ref.environmentId, ref.threadId, reference)
    }

    fun unlinkPullRequest(
        prCalls: PullRequestCoreCalls,
        gitHostCalls: GitHostCalls,
        pr: GitLinkedPullRequest,
        terminology: ChangeRequestTerminology,
    ): Deferred<CoreValueResult<GitThreadStatusSnapshot?>> = runPrMutation(
        gitHostCalls = gitHostCalls,
        operationLabel = GitText.Res(R.string.a8_git_op_unlinking_cr, terminology.singular),
        failureTitle = GitText.Res(R.string.a8_git_err_unlink_cr, terminology.singular),
    ) {
        prCalls.unlinkThreadPullRequest(ref.environmentId, ref.threadId, pr.url)
    }

    fun setPullRequestWatching(
        prCalls: PullRequestCoreCalls,
        gitHostCalls: GitHostCalls,
        pr: GitLinkedPullRequest,
        watching: Boolean,
    ): Deferred<CoreValueResult<GitThreadStatusSnapshot?>> = runPrMutation(
        gitHostCalls = gitHostCalls,
        operationLabel = GitText.Res(
            if (watching) R.string.a8_git_op_watching_pr else R.string.a8_git_op_stopping_watch,
        ),
        failureTitle = GitText.Res(R.string.a8_git_err_change_watching),
    ) {
        prCalls.setThreadPullRequestWatch(ref.environmentId, ref.threadId, pr.url, watching)
    }

    private fun runPrMutation(
        gitHostCalls: GitHostCalls,
        operationLabel: GitText,
        failureTitle: GitText,
        call: suspend () -> CoreValueResult<Unit>,
    ): Deferred<CoreValueResult<GitThreadStatusSnapshot?>> = runTracked(
        label = operationLabel,
        failureTitle = failureTitle,
    ) {
        when (val result = call()) {
            is CoreValueResult.Success -> {
                val refreshed = gitHostCalls.loadGitStatus(ref.environmentId, ref.threadId, refresh = true)
                val status = (refreshed as? CoreValueResult.Success)?.value
                if (status != null) store.recordLatestStatus(ref, status)
                store.bumpStatusRevision(ref)
                CoreValueResult.Success(status)
            }
            is CoreValueResult.Failure -> {
                store.showError(ref, result.message, title = failureTitle)
                result
            }
        }
    }

    private suspend fun executeStackedAction(
        gitHostCalls: GitHostCalls,
        request: GitStackedActionRequest,
    ): CoreValueResult<GitStackedActionOutcome> {
        return when (val result = gitHostCalls.runGitStackedAction(ref.environmentId, ref.threadId, request)) {
            is CoreValueResult.Success -> {
                val updated = result.value.updatedStatus
                if (updated != null) {
                    store.recordLatestStatus(ref, updated)
                } else {
                    refreshQuietly(gitHostCalls)
                }
                store.showResult(
                    ref,
                    GitActionNotification(
                        isError = false,
                        title = GitText.Raw(result.value.toastTitle),
                        description = result.value.toastDescription?.let(GitText::Raw),
                        prUrl = result.value.prUrl,
                    ),
                )
                store.bumpStatusRevision(ref)
                result
            }
            is CoreValueResult.Failure -> {
                store.showError(ref, result.message)
                result
            }
        }
    }

    private suspend fun refreshQuietly(gitHostCalls: GitHostCalls) {
        val refreshed = gitHostCalls.loadGitStatus(ref.environmentId, ref.threadId, refresh = true)
        if (refreshed is CoreValueResult.Success) {
            store.recordLatestStatus(ref, refreshed.value)
        }
    }

    private fun <T> runTracked(
        label: GitText,
        failureTitle: GitText = GitText.Res(R.string.a8_git_action_failed),
        block: suspend (token: Long) -> CoreValueResult<T>,
    ): Deferred<CoreValueResult<T>> {
        val token = store.beginTrackedOperation(ref, label)
        val deferred = scope.async {
            try {
                block(token)
            } catch (e: CancellationException) {
                throw e
            } catch (t: Throwable) {
                val raw = t.message?.takeIf { it.isNotBlank() }
                val message = raw?.let(GitText::Raw) ?: GitText.Res(R.string.a8_git_action_failed_period)
                store.showError(ref, message, title = failureTitle)
                CoreValueResult.Failure(raw ?: "git_action_failed")
            } finally {
                store.endTrackedOperation(ref, token)
            }
        }
        if (deferred.isCancelled) {
            store.endTrackedOperation(ref, token)
        }
        return deferred
    }
}
