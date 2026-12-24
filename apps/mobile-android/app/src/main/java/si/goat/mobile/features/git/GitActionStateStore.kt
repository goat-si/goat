package si.goat.mobile.features.git

import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.navigation.GoatThreadRef

/** Mirrors RN `GitActionResultNotification` (`state/use-vcs-action-state.ts:15-20`). */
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
 * Shared thread-scoped Git action state and per-thread mutation runner backed by
 * [RustWave2GitWriteStoreAdapter] (`GitWriteStoreHandle`).
 */
object GitActionStateStore {
    data class Snapshot(
        val operationLabels: Map<GoatThreadRef, GitText> = emptyMap(),
        val notifications: Map<GoatThreadRef, GitActionNotification> = emptyMap(),
        val statusRevisions: Map<GoatThreadRef, Long> = emptyMap(),
        val latestStatuses: Map<GoatThreadRef, GitThreadStatusSnapshot> = emptyMap(),
        /** When each running operation started (RN `phaseStartedAtMs`), for "Running for Ns". */
        val operationStartedAtMs: Map<GoatThreadRef, Long> = emptyMap(),
        /** The phase and hook output of each running operation, once its machine reports them. */
        val operationProgress: Map<GoatThreadRef, GitOperationProgress> = emptyMap(),
    )

    private fun Snapshot.withoutOperation(ref: GoatThreadRef) = copy(
        operationLabels = operationLabels - ref,
        operationStartedAtMs = operationStartedAtMs - ref,
        operationProgress = operationProgress - ref,
    )

    private val _state = MutableStateFlow(Snapshot())
    val state: StateFlow<Snapshot> = _state.asStateFlow()

    private val runners = ConcurrentHashMap<GoatThreadRef, GitThreadActionRunner>()
    private val writeStores = ConcurrentHashMap<GoatThreadRef, RustWave2GitWriteStoreAdapter>()
    private val nextOperationToken = AtomicLong(1L)
    private val operationTokens = ConcurrentHashMap<GoatThreadRef, Long>()
    private var timerScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val dismissTimers = ConcurrentHashMap<GoatThreadRef, Job>()

    /** RN `RESULT_DISMISS_MS` (state/use-vcs-action-state.ts:28): a success hides itself, a failure stays. */
    const val RESULT_DISMISS_MS = 5_000L

    internal var clock: () -> Long = System::currentTimeMillis
    internal var resultDismissMs: Long = RESULT_DISMISS_MS

    fun runnerFor(ref: GoatThreadRef): GitThreadActionRunner =
        runners.computeIfAbsent(ref) { GitThreadActionRunner(it, this) }

    fun writeStoreFor(ref: GoatThreadRef): RustWave2GitWriteStoreAdapter? = writeStores[ref]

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
        _state.update { it.withoutOperation(ref) }
    }

    internal fun beginTrackedOperation(ref: GoatThreadRef, label: GitText): Long {
        val token = nextOperationToken.getAndIncrement()
        operationTokens[ref] = token
        dismissTimers.remove(ref)?.cancel()
        val startedAt = clock()
        _state.update {
            it.copy(
                operationLabels = it.operationLabels + (ref to label),
                notifications = it.notifications - ref,
                operationStartedAtMs = it.operationStartedAtMs + (ref to startedAt),
                operationProgress = it.operationProgress - ref,
            )
        }
        return token
    }

    internal fun updateTrackedOperation(ref: GoatThreadRef, token: Long, label: GitText) {
        if (operationTokens[ref] != token) return
        _state.update { it.copy(operationLabels = it.operationLabels + (ref to label)) }
    }

    /** The folder a thread's git actions run in; the progress of an action names only its folder. */
    private val folders = ConcurrentHashMap<GoatThreadRef, String>()

    fun noteFolder(ref: GoatThreadRef, cwd: String?) {
        cwd?.trim()?.takeIf { it.isNotEmpty() }?.let { folders[ref] = it }
    }

    internal fun recordProgress(ref: GoatThreadRef, token: Long, event: GitActionProgressEvent) {
        val folder = folders[ref] ?: latestStatusFor(ref)?.cwd ?: return
        val change = event.eventJson ?: return
        if (operationTokens[ref] != token || !isProgressOf(event, ref, folder)) return
        _state.update { cur ->
            val next = (cur.operationProgress[ref] ?: GitOperationProgress()).after(change)
            if (ref in cur.operationLabels) cur.copy(operationProgress = cur.operationProgress + (ref to next)) else cur
        }
    }

    internal fun endTrackedOperation(ref: GoatThreadRef, token: Long) {
        if (!operationTokens.remove(ref, token)) return
        _state.update { it.withoutOperation(ref) }
    }

    fun showResult(ref: GoatThreadRef, notification: GitActionNotification) {
        dismissTimers.remove(ref)?.cancel()
        _state.update { it.copy(notifications = it.notifications + (ref to notification)) }
        if (notification.isError) return
        dismissTimers[ref] = timerScope.launch {
            delay(resultDismissMs)
            _state.update { cur ->
                if (cur.notifications[ref] === notification) cur.copy(notifications = cur.notifications - ref) else cur
            }
        }
    }

    fun showError(ref: GoatThreadRef, description: GitText, title: GitText = GitText.Res(R.string.a8_git_action_failed)) =
        showResult(ref, GitActionNotification(isError = true, title = title, description = description))

    fun showError(ref: GoatThreadRef, description: String, title: GitText = GitText.Res(R.string.a8_git_action_failed)) =
        showError(ref, GitText.Raw(description), title)

    fun dismissNotification(ref: GoatThreadRef) {
        dismissTimers.remove(ref)?.cancel()
        _state.update { it.copy(notifications = it.notifications - ref) }
    }

    fun recordLatestStatus(ref: GoatThreadRef, status: GitThreadStatusSnapshot) {
        _state.update { it.copy(latestStatuses = it.latestStatuses + (ref to status)) }
        val repoPath = status.worktreePath ?: status.cwd ?: ""
        val store = writeStores.computeIfAbsent(ref) { RustWave2GitWriteStoreAdapter.create(ref.environmentId, repoPath) }
        store.applySnapshot(
            FfiGitRepoSnapshot(
                environmentId = ref.environmentId,
                repoPath = repoPath,
                currentBranch = status.refName.orEmpty(),
                hasMergeConflicts = false,
                files = status.workingTreeFiles.map { f ->
                    FfiGitWorkingFile(
                        path = f.path,
                        status = FfiGitFileStatus.MODIFIED,
                        staged = false,
                        unstaged = true,
                        untracked = false,
                        conflicted = false,
                    )
                },
                branches = listOfNotNull(status.refName),
                worktrees = emptyList(),
            ),
        )
    }

    fun bumpStatusRevision(ref: GoatThreadRef) {
        _state.update { cur -> cur.copy(statusRevisions = cur.statusRevisions + (ref to (cur.statusRevisions[ref] ?: 0L) + 1L)) }
    }

    fun clearAllForTest() {
        val existing = runners.values.copyWhileShared()
        runners.clear()
        writeStores.clear()
        folders.clear()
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
        runTracked(GitText.Res(R.string.a8_git_op_running_source_control)) { token ->
            executeStackedAction(gitHostCalls, request, token)
        }

    fun pullLatest(gitHostCalls: GitHostCalls): Deferred<CoreValueResult<GitPullOutcome>> =
        runStatusMutation(
            label = GitText.Res(R.string.a8_git_op_pulling_latest),
            gitHostCalls = gitHostCalls,
            call = { gitHostCalls.pullGitBranch(ref.environmentId, ref.threadId) },
            extractStatus = { it.updatedStatus },
            notificationFor = { out ->
                val title = if (out.status == GitPullOutcomeStatus.SKIPPED_UP_TO_DATE) {
                    GitText.Res(R.string.a8_git_pull_up_to_date)
                } else {
                    GitText.Res(R.string.a8_git_pulled_latest_on, out.refName)
                }
                GitActionNotification(isError = false, title = title)
            },
        )

    fun switchBranch(gitHostCalls: GitHostCalls, branchName: String): Deferred<CoreValueResult<GitBranchMutationOutcome>> =
        runStatusMutation(
            label = GitText.Res(R.string.a8_git_op_switching_branch),
            gitHostCalls = gitHostCalls,
            call = { gitHostCalls.switchGitBranch(ref.environmentId, ref.threadId, branchName) },
            extractStatus = { it.updatedStatus },
        )

    fun createBranch(
        gitHostCalls: GitHostCalls,
        branchName: String,
        switchRef: Boolean = true,
    ): Deferred<CoreValueResult<GitBranchMutationOutcome>> =
        runStatusMutation(
            label = GitText.Res(R.string.a8_git_op_creating_branch),
            gitHostCalls = gitHostCalls,
            call = { gitHostCalls.createGitBranch(ref.environmentId, ref.threadId, branchName, switchRef) },
            extractStatus = { it.updatedStatus },
        )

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
            applyStatusOutcome(
                gitHostCalls = gitHostCalls,
                result = gitHostCalls.createGitWorktree(ref.environmentId, ref.threadId, baseBranch, sanitizeFeatureBranchName(newBranch)),
                extractStatus = { it.updatedStatus },
            )
        }

    fun moveToFeatureBranchAndRunStackedAction(
        gitHostCalls: GitHostCalls,
        action: GitStackedAction,
        includesCommit: Boolean,
    ): Deferred<CoreValueResult<GitStackedActionOutcome>> =
        moveToFeatureBranchAndRunStackedAction(gitHostCalls, GitStackedActionRequest(action = action), includesCommit)

    fun moveToFeatureBranchAndRunStackedAction(
        gitHostCalls: GitHostCalls,
        request: GitStackedActionRequest,
        includesCommit: Boolean,
    ): Deferred<CoreValueResult<GitStackedActionOutcome>> {
        if (includesCommit) {
            return runStackedAction(gitHostCalls, request.copy(featureBranch = true))
        }
        return runTracked(GitText.Res(R.string.a8_git_op_creating_branch)) { token ->
            val branchesResult = gitHostCalls.listGitBranches(ref.environmentId, ref.threadId, null, 100, GitRefKind.LOCAL, refresh = true)
            val refs = when (branchesResult) {
                is CoreValueResult.Success -> dedupeRemoteBranchesWithLocalMatches(branchesResult.value.refs)
                    .filterNot { it.isRemote }.map { it.name }
                is CoreValueResult.Failure -> {
                    store.showError(ref, branchesResult.message)
                    return@runTracked CoreValueResult.Failure(branchesResult.message)
                }
            }
            val newBranchName = resolveAutoFeatureBranchName(refs)
            when (val created = gitHostCalls.createGitBranch(ref.environmentId, ref.threadId, newBranchName, switchRef = true)) {
                is CoreValueResult.Success -> {
                    created.value.updatedStatus?.let { store.recordLatestStatus(ref, it) }
                    store.bumpStatusRevision(ref)
                }
                is CoreValueResult.Failure -> {
                    store.showError(ref, created.message)
                    return@runTracked CoreValueResult.Failure(created.message)
                }
            }
            store.updateTrackedOperation(ref, token, GitText.Res(R.string.a8_git_op_running_source_control))
            executeStackedAction(gitHostCalls, request, token)
        }
    }

    /** Deletes a local branch via `git_delete_branch` (PAR-13). */
    fun deleteBranch(
        gitHostCalls: GitHostCalls,
        branchName: String,
        force: Boolean = false,
    ): Deferred<CoreValueResult<GitDeleteBranchOutcome>> =
        runStatusMutation(
            label = GitText.Raw("Deleting $branchName"),
            gitHostCalls = gitHostCalls,
            call = { gitHostCalls.deleteGitBranch(ref.environmentId, ref.threadId, branchName, force) },
            extractStatus = { it.updatedStatus },
            refreshWhenMissing = false,
            notificationFor = { out -> GitActionNotification(isError = false, title = "Deleted branch ${out.branch}") },
        )

    /** Refreshes upstream tracking status via `vcs_refresh_upstream` (PAR-13). */
    fun refreshUpstream(
        gitHostCalls: GitHostCalls,
        includePr: Boolean = false,
        includeBranchChanges: Boolean = true,
    ): Deferred<CoreValueResult<GitThreadStatusSnapshot>> =
        runStatusMutation(
            label = GitText.Res(R.string.a8_git_op_running_source_control),
            gitHostCalls = gitHostCalls,
            call = { gitHostCalls.refreshVcsUpstream(ref.environmentId, ref.threadId, includePr, includeBranchChanges) },
            extractStatus = { it },
            refreshWhenMissing = false,
        )

    private suspend fun executeStackedAction(
        gitHostCalls: GitHostCalls,
        request: GitStackedActionRequest,
        token: Long,
    ): CoreValueResult<GitStackedActionOutcome> = coroutineScope {
        val progress = launch(start = CoroutineStart.UNDISPATCHED) {
            GitLiveSubscriptionStore.gitActionProgress.collect { store.recordProgress(ref, token, it) }
        }
        try {
            applyStatusOutcome(
                gitHostCalls = gitHostCalls,
                result = gitHostCalls.runGitStackedAction(ref.environmentId, ref.threadId, request),
                extractStatus = { it.updatedStatus },
                notificationFor = { out ->
                    GitActionNotification(
                        isError = false,
                        title = GitText.Raw(out.toastTitle),
                        description = out.toastDescription?.let(GitText::Raw),
                        prUrl = out.prUrl,
                    )
                },
            )
        } finally {
            progress.cancel()
        }
    }

    private fun <T> runStatusMutation(
        label: GitText,
        gitHostCalls: GitHostCalls,
        call: suspend () -> CoreValueResult<T>,
        extractStatus: (T) -> GitThreadStatusSnapshot?,
        refreshWhenMissing: Boolean = true,
        notificationFor: ((T) -> GitActionNotification)? = null,
    ): Deferred<CoreValueResult<T>> = runTracked(label) {
        applyStatusOutcome(gitHostCalls, call(), extractStatus, refreshWhenMissing, notificationFor)
    }

    private suspend fun <T> applyStatusOutcome(
        gitHostCalls: GitHostCalls,
        result: CoreValueResult<T>,
        extractStatus: (T) -> GitThreadStatusSnapshot?,
        refreshWhenMissing: Boolean = true,
        notificationFor: ((T) -> GitActionNotification)? = null,
    ): CoreValueResult<T> = when (result) {
        is CoreValueResult.Success -> {
            val updated = extractStatus(result.value)
            if (updated != null) {
                store.recordLatestStatus(ref, updated)
            } else if (refreshWhenMissing) {
                val refreshed = gitHostCalls.loadGitStatus(ref.environmentId, ref.threadId, refresh = true)
                if (refreshed is CoreValueResult.Success) store.recordLatestStatus(ref, refreshed.value)
            }
            notificationFor?.invoke(result.value)?.let { store.showResult(ref, it) }
            store.bumpStatusRevision(ref)
            result
        }
        is CoreValueResult.Failure -> {
            store.showError(ref, result.message)
            result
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
                store.showError(ref, raw?.let(GitText::Raw) ?: GitText.Res(R.string.a8_git_action_failed_period), title = failureTitle)
                CoreValueResult.Failure(raw ?: "git_action_failed")
            } finally {
                store.endTrackedOperation(ref, token)
            }
        }
        if (deferred.isCancelled) store.endTrackedOperation(ref, token)
        return deferred
    }
}
