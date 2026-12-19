package si.goat.mobile.features.gitwrite

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Lifecycle-aware Presentation ViewModel for the GOAT 2 Native M4-B Git Write domain.
 *
 * Manages staging/unstaging selections, commit drafting with live inline validation,
 * branch & worktree mutations with in-sheet error surfacing, accurate repository-switch
 * invalidation across loads, and single-use destructive confirmation challenges guarded
 * against double-submit and stale tokens.
 */
class GitWriteViewModel(
    private val client: GitWriteClient,
    private val nowProvider: () -> Long = { System.currentTimeMillis() },
    private val externalScope: CoroutineScope? = null,
) : ViewModel() {
    private val _uiState = MutableStateFlow(GitWriteUiState())
    val uiState: StateFlow<GitWriteUiState> = _uiState.asStateFlow()

    private val workScope: CoroutineScope
        get() = externalScope ?: viewModelScope

    private val mutationInFlight = AtomicBoolean(false)
    private val loadRequestSeq = AtomicLong(0L)

    // ViewModelScope launchers for UI events (survive configuration changes)

    fun launchLoad(): Job = workScope.launch { load() }

    fun launchStageSelected(): Job = workScope.launch { stageSelected() }

    fun launchUnstageSelected(): Job = workScope.launch { unstageSelected() }

    fun launchStageSingleFile(path: String): Job = workScope.launch { stageSingleFile(path) }

    fun launchUnstageSingleFile(path: String): Job = workScope.launch { unstageSingleFile(path) }

    fun launchCommit(): Job = workScope.launch { commit() }

    fun launchCheckoutBranch(name: String): Job = workScope.launch { checkoutBranch(name) }

    fun launchCreateBranch(name: String, baseRef: String? = null, checkout: Boolean): Job =
        workScope.launch { createBranch(name, baseRef, checkout) }

    fun launchSwitchWorktree(path: String): Job = workScope.launch { switchWorktree(path) }

    fun launchCreateWorktree(branch: String, path: String, baseRef: String? = null): Job =
        workScope.launch { createWorktree(branch, path, baseRef) }

    fun launchRequestDiscardConfirmation(paths: List<String>): Job =
        workScope.launch { requestDiscardConfirmation(paths) }

    fun launchRequestStashConfirmation(message: String? = null, includeUntracked: Boolean): Job =
        workScope.launch { requestStashConfirmation(message, includeUntracked) }

    fun launchConfirmPendingChallenge(expectedToken: String, requireArmed: Boolean = true): Job =
        workScope.launch { confirmPendingChallenge(expectedToken = expectedToken, requireArmed = requireArmed) }

    // Form & dialog setters

    fun updateCommitDraft(draft: GitCommitDraft) {
        _uiState.update { it.copy(commitDraft = draft) }
    }

    fun updateCommitSubject(subject: String) {
        _uiState.update { it.copy(commitDraft = it.commitDraft.copy(subject = subject)) }
    }

    fun updateCommitBody(body: String) {
        _uiState.update { it.copy(commitDraft = it.commitDraft.copy(body = body)) }
    }

    fun updateCommitAmend(amend: Boolean) {
        _uiState.update { it.copy(commitDraft = it.commitDraft.copy(amend = amend)) }
    }

    fun updatePickerState(transform: (BranchWorktreePickerState) -> BranchWorktreePickerState) {
        _uiState.update { state ->
            val nextPicker = transform(state.pickerState)
            val clearError = !nextPicker.isPresented ||
                nextPicker.selectedTab != state.pickerState.selectedTab ||
                nextPicker.newBranchName != state.pickerState.newBranchName ||
                nextPicker.newBranchBaseRef != state.pickerState.newBranchBaseRef ||
                nextPicker.newWorktreeBranch != state.pickerState.newWorktreeBranch ||
                nextPicker.newWorktreePath != state.pickerState.newWorktreePath ||
                nextPicker.newWorktreeBaseRef != state.pickerState.newWorktreeBaseRef
            state.copy(
                pickerState = if (clearError) nextPicker.copy(sheetErrorMessage = null) else nextPicker,
            )
        }
    }

    fun dismissPickerError() {
        _uiState.update { it.copy(pickerState = it.pickerState.copy(sheetErrorMessage = null)) }
    }

    fun updateStashMessage(message: String) {
        _uiState.update { it.copy(stashMessage = message) }
    }

    fun updateStashIncludeUntracked(includeUntracked: Boolean) {
        _uiState.update { it.copy(stashIncludeUntracked = includeUntracked) }
    }

    fun setConfirmationArmed(armed: Boolean) {
        _uiState.update { state ->
            val current = state.activeConfirmation ?: return@update state
            state.copy(
                activeConfirmation = current.copy(
                    isArmed = armed,
                    dialogErrorMessage = null,
                ),
            )
        }
    }

    fun remainingConfirmationSeconds(): Int {
        val challenge = _uiState.value.activeConfirmation?.challenge ?: return 0
        return challenge.remainingSeconds(atNowMs = nowProvider())
    }

    fun dismissFeedback() {
        _uiState.update { it.copy(feedback = null) }
    }

    // Snapshot loading

    suspend fun load() {
        val requestId = loadRequestSeq.incrementAndGet()
        _uiState.update {
            it.copy(
                loadState = GitWriteLoadState.Loading,
                lastError = null,
                feedback = null,
            )
        }
        try {
            val loaded = client.loadSnapshot()
            if (loadRequestSeq.get() != requestId) return
            applyLoadedSnapshot(loaded)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: GitWriteDomainError) {
            if (loadRequestSeq.get() != requestId) return
            val nextLoadState = when (error) {
                is GitWriteDomainError.Offline -> GitWriteLoadState.Offline(error.message)
                else -> GitWriteLoadState.Failed(error.message)
            }
            _uiState.update { it.copy(lastError = error, loadState = nextLoadState) }
        } catch (error: Throwable) {
            if (loadRequestSeq.get() != requestId) return
            val message = error.message ?: "Failed to load repository."
            _uiState.update {
                it.copy(
                    lastError = GitWriteDomainError.Domain(message),
                    loadState = GitWriteLoadState.Failed(message),
                )
            }
        }
    }

    // Stage & unstage

    fun toggleStageSelection(path: String) {
        _uiState.update { state ->
            if (path in state.selectedStagePaths) {
                state.copy(selectedStagePaths = state.selectedStagePaths - path)
            } else if (state.unstagedFiles.any { it.path == path }) {
                state.copy(selectedStagePaths = state.selectedStagePaths + path)
            } else {
                state
            }
        }
    }

    fun toggleUnstageSelection(path: String) {
        _uiState.update { state ->
            if (path in state.selectedUnstagePaths) {
                state.copy(selectedUnstagePaths = state.selectedUnstagePaths - path)
            } else if (state.stagedFiles.any { it.path == path }) {
                state.copy(selectedUnstagePaths = state.selectedUnstagePaths + path)
            } else {
                state
            }
        }
    }

    suspend fun stageSelected() {
        val paths = _uiState.value.selectedStagePaths.sorted()
        performMutation(
            successMessage = "Staged ${paths.size} file(s).",
            operation = { client.stage(paths) },
            onSuccess = { it.copy(selectedStagePaths = emptySet()) },
        )
    }

    suspend fun unstageSelected() {
        val paths = _uiState.value.selectedUnstagePaths.sorted()
        performMutation(
            successMessage = "Unstaged ${paths.size} file(s).",
            operation = { client.unstage(paths) },
            onSuccess = { it.copy(selectedUnstagePaths = emptySet()) },
        )
    }

    suspend fun stageSingleFile(path: String) {
        performMutation(
            successMessage = "Staged $path.",
            operation = { client.stage(listOf(path)) },
            onSuccess = { it.copy(selectedStagePaths = it.selectedStagePaths - path) },
        )
    }

    suspend fun unstageSingleFile(path: String) {
        performMutation(
            successMessage = "Unstaged $path.",
            operation = { client.unstage(listOf(path)) },
            onSuccess = { it.copy(selectedUnstagePaths = it.selectedUnstagePaths - path) },
        )
    }

    // Commit

    suspend fun commit() {
        val draft = _uiState.value.commitDraft
        performMutation(
            successMessage = if (draft.amend) "Amended commit." else "Created commit.",
            operation = { client.commit(draft) },
            onSuccess = { it.copy(commitDraft = GitCommitDraft()) },
        )
    }

    // Branches & worktrees

    suspend fun checkoutBranch(name: String) {
        performMutation(
            successMessage = "Switched to branch '$name'.",
            operation = { client.checkoutBranch(name) },
            onSuccess = {
                it.copy(
                    activeConfirmation = null,
                    pickerState = it.pickerState.copy(isPresented = false, sheetErrorMessage = null),
                )
            },
        )
    }

    suspend fun createBranch(name: String, baseRef: String? = null, checkout: Boolean) {
        val resolvedBase = baseRef?.trim()?.takeIf { it.isNotEmpty() }
        val message = if (checkout) {
            "Created and checked out '$name'."
        } else {
            "Created branch '$name'."
        }
        performMutation(
            successMessage = message,
            operation = { client.createBranch(name, resolvedBase, checkout) },
            onSuccess = { state ->
                state.copy(
                    activeConfirmation = if (checkout) null else state.activeConfirmation,
                    pickerState = state.pickerState.copy(
                        newBranchName = "",
                        newBranchBaseRef = "",
                        sheetErrorMessage = null,
                        isPresented = if (checkout) false else state.pickerState.isPresented,
                    ),
                )
            },
        )
    }

    suspend fun switchWorktree(path: String) {
        performMutation(
            successMessage = "Switched worktree to $path.",
            operation = { client.switchWorktree(path) },
            onSuccess = { state ->
                state.copy(
                    activeConfirmation = null,
                    selectedStagePaths = emptySet(),
                    selectedUnstagePaths = emptySet(),
                    commitDraft = GitCommitDraft(),
                    pickerState = state.pickerState.copy(isPresented = false, sheetErrorMessage = null),
                )
            },
        )
    }

    suspend fun createWorktree(branch: String, path: String, baseRef: String? = null) {
        val resolvedBase = baseRef?.trim()?.takeIf { it.isNotEmpty() }
        performMutation(
            successMessage = "Created worktree at $path.",
            operation = { client.createWorktree(branch, path, resolvedBase) },
            onSuccess = { state ->
                state.copy(
                    pickerState = state.pickerState.copy(
                        newWorktreeBranch = "",
                        newWorktreePath = "",
                        newWorktreeBaseRef = "",
                        sheetErrorMessage = null,
                    ),
                )
            },
        )
    }

    // Single-use destructive confirmation fence

    suspend fun requestDiscardConfirmation(paths: List<String>) {
        if (!mutationInFlight.compareAndSet(false, true)) return
        _uiState.update { it.copy(isBusy = true, lastError = null, feedback = null) }
        try {
            val sortedPaths = paths.distinct().sorted()
            val snapshot = _uiState.value.snapshot
            val challenge = client.requestConfirmation(
                action = GitWriteAction.DISCARD_CHANGES,
                targets = sortedPaths,
                nowMs = nowProvider(),
            )
            _uiState.update {
                it.copy(
                    activeConfirmation = ActiveConfirmationDialogState(
                        challenge = challenge,
                        intent = PendingConfirmationIntent.Discard(sortedPaths),
                        isArmed = false,
                        affectedPaths = sortedPaths,
                        branchName = snapshot?.currentBranch.orEmpty(),
                        repoPath = snapshot?.repoPath.orEmpty(),
                        environmentId = snapshot?.environmentId.orEmpty(),
                    ),
                )
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            recordError(error)
        } finally {
            mutationInFlight.set(false)
            _uiState.update { it.copy(isBusy = false) }
        }
    }

    suspend fun requestStashConfirmation(message: String? = null, includeUntracked: Boolean) {
        if (!mutationInFlight.compareAndSet(false, true)) return
        _uiState.update { it.copy(isBusy = true, lastError = null, feedback = null) }
        val targets = if (includeUntracked) listOf("include_untracked") else emptyList()
        val resolvedMessage = message?.trim()?.takeIf { it.isNotEmpty() }
        try {
            val snapshot = _uiState.value.snapshot
            val affectedPaths = snapshot?.let { stashAffectedPaths(it, includeUntracked) }.orEmpty()
            val challenge = client.requestConfirmation(
                action = GitWriteAction.STASH,
                targets = targets,
                nowMs = nowProvider(),
            )
            _uiState.update {
                it.copy(
                    activeConfirmation = ActiveConfirmationDialogState(
                        challenge = challenge,
                        intent = PendingConfirmationIntent.Stash(
                            message = resolvedMessage,
                            includeUntracked = includeUntracked,
                        ),
                        isArmed = false,
                        affectedPaths = affectedPaths,
                        branchName = snapshot?.currentBranch.orEmpty(),
                        repoPath = snapshot?.repoPath.orEmpty(),
                        environmentId = snapshot?.environmentId.orEmpty(),
                    ),
                )
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            recordError(error)
        } finally {
            mutationInFlight.set(false)
            _uiState.update { it.copy(isBusy = false) }
        }
    }

    /** Legacy 0-arg entry point kept for backward compatibility with existing unit suites. */
    suspend fun confirmPendingChallenge() {
        executeConfirmPendingChallenge(expectedToken = null, requireArmed = false)
    }

    /** Token-bound confirmation entry point enforcing explicit arming by default (`requireArmed = true`). */
    suspend fun confirmPendingChallenge(
        expectedToken: String,
        requireArmed: Boolean = true,
    ) {
        executeConfirmPendingChallenge(expectedToken = expectedToken, requireArmed = requireArmed)
    }

    private suspend fun executeConfirmPendingChallenge(
        expectedToken: String?,
        requireArmed: Boolean,
    ) {
        if (!mutationInFlight.compareAndSet(false, true)) return
        try {
            val state = _uiState.value
            val pending = state.activeConfirmation
            if (pending == null) {
                recordError(GitWriteDomainError.InvalidConfirmationToken)
                return
            }
            if (expectedToken != null && pending.challenge.token != expectedToken) {
                recordError(GitWriteDomainError.InvalidConfirmationToken)
                return
            }
            // Fail closed whenever no loaded snapshot is present (Loading/Offline/Failed/Idle).
            val currentSnapshot = state.snapshot
            if (currentSnapshot == null) {
                _uiState.update { it.copy(activeConfirmation = null) }
                recordError(GitWriteDomainError.InvalidConfirmationToken)
                return
            }
            if ((pending.repoPath.isNotEmpty() && pending.repoPath != currentSnapshot.repoPath) ||
                (pending.environmentId.isNotEmpty() && pending.environmentId != currentSnapshot.environmentId) ||
                (pending.branchName.isNotEmpty() && pending.branchName != currentSnapshot.currentBranch)
            ) {
                _uiState.update { it.copy(activeConfirmation = null) }
                recordError(GitWriteDomainError.InvalidConfirmationToken)
                return
            }
            // Revalidate affected targets against the current snapshot so newly modified files
            // cannot be silently stashed or discarded without appearing in the confirmed list.
            if (!isConfirmationStillMatchingSnapshot(pending, currentSnapshot)) {
                _uiState.update { it.copy(activeConfirmation = null) }
                recordError(GitWriteDomainError.InvalidConfirmationToken)
                return
            }
            if (requireArmed && !pending.isArmed) {
                _uiState.update { current ->
                    current.copy(
                        activeConfirmation = current.activeConfirmation?.copy(
                            dialogErrorMessage = "Arm the destructive confirmation switch before confirming.",
                        ),
                    )
                }
                return
            }

            _uiState.update {
                it.copy(
                    isBusy = true,
                    lastError = null,
                    feedback = null,
                    activeConfirmation = it.activeConfirmation?.copy(dialogErrorMessage = null),
                )
            }

            val nowMs = nowProvider()
            val updated: GitRepoSnapshot
            val message: String
            var clearStashMessage = false
            when (val intent = pending.intent) {
                is PendingConfirmationIntent.Discard -> {
                    updated = client.discardChanges(
                        paths = intent.paths,
                        confirmationToken = pending.challenge.token,
                        nowMs = nowMs,
                    )
                    message = "Discarded ${intent.paths.size} file(s)."
                }

                is PendingConfirmationIntent.Stash -> {
                    updated = client.stash(
                        message = intent.message,
                        includeUntracked = intent.includeUntracked,
                        confirmationToken = pending.challenge.token,
                        nowMs = nowMs,
                    )
                    clearStashMessage = true
                    message = if (intent.includeUntracked) {
                        "Stashed working tree and untracked files."
                    } else {
                        "Stashed working tree."
                    }
                }
            }
            applyLoadedSnapshot(updated) { nextState ->
                nextState.copy(
                    activeConfirmation = null,
                    stashMessage = if (clearStashMessage) "" else nextState.stashMessage,
                    feedback = GitWriteFeedback.Success(message),
                )
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: GitWriteDomainError) {
            if (error == GitWriteDomainError.ConfirmationExpired ||
                error == GitWriteDomainError.InvalidConfirmationToken
            ) {
                _uiState.update { it.copy(activeConfirmation = null) }
            }
            recordError(error)
        } catch (error: Throwable) {
            recordError(error)
        } finally {
            mutationInFlight.set(false)
            _uiState.update { it.copy(isBusy = false) }
        }
    }

    fun cancelPendingChallenge() {
        _uiState.update { it.copy(activeConfirmation = null) }
    }

    // Private helpers

    private suspend fun performMutation(
        successMessage: String,
        operation: suspend () -> GitRepoSnapshot,
        onSuccess: (GitWriteUiState) -> GitWriteUiState,
    ) {
        if (!mutationInFlight.compareAndSet(false, true)) return
        _uiState.update { it.copy(isBusy = true, lastError = null, feedback = null) }
        try {
            val updated = operation()
            applyLoadedSnapshot(updated) { state ->
                onSuccess(state).copy(feedback = GitWriteFeedback.Success(successMessage))
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            recordError(error)
        } finally {
            mutationInFlight.set(false)
            _uiState.update { it.copy(isBusy = false) }
        }
    }

    private fun applyLoadedSnapshot(
        snapshot: GitRepoSnapshot,
        extraTransform: (GitWriteUiState) -> GitWriteUiState = { it },
    ) {
        val validUnstaged = snapshot.unstagedFiles.map { it.path }.toSet()
        val validStaged = snapshot.stagedFiles.map { it.path }.toSet()
        _uiState.update { state ->
            val previousRepoPath = state.lastLoadedRepoPath ?: state.snapshot?.repoPath
            val previousEnvironmentId = state.lastLoadedEnvironmentId ?: state.snapshot?.environmentId
            val switchedRepo = (previousRepoPath != null && previousRepoPath != snapshot.repoPath) ||
                (previousEnvironmentId != null && previousEnvironmentId != snapshot.environmentId)
            val updated = if (switchedRepo) {
                state.copy(
                    loadState = GitWriteLoadState.Loaded(snapshot),
                    lastLoadedRepoPath = snapshot.repoPath,
                    lastLoadedEnvironmentId = snapshot.environmentId,
                    activeConfirmation = null,
                    selectedStagePaths = emptySet(),
                    selectedUnstagePaths = emptySet(),
                    commitDraft = GitCommitDraft(),
                    pickerState = BranchWorktreePickerState(),
                    stashMessage = "",
                    stashIncludeUntracked = false,
                )
            } else {
                val retainedConfirmation = state.activeConfirmation?.takeIf { pending ->
                    (pending.branchName.isEmpty() || pending.branchName == snapshot.currentBranch) &&
                        isConfirmationStillMatchingSnapshot(pending, snapshot)
                }
                state.copy(
                    loadState = GitWriteLoadState.Loaded(snapshot),
                    lastLoadedRepoPath = snapshot.repoPath,
                    lastLoadedEnvironmentId = snapshot.environmentId,
                    activeConfirmation = retainedConfirmation,
                    selectedStagePaths = state.selectedStagePaths.intersect(validUnstaged),
                    selectedUnstagePaths = state.selectedUnstagePaths.intersect(validStaged),
                )
            }
            extraTransform(updated)
        }
    }

    private fun stashAffectedPaths(
        snapshot: GitRepoSnapshot,
        includeUntracked: Boolean,
    ): List<String> = snapshot.files
        .filter { includeUntracked || !it.untracked || it.staged || it.unstaged }
        .map { it.path }
        .sorted()

    private fun isConfirmationStillMatchingSnapshot(
        pending: ActiveConfirmationDialogState,
        snapshot: GitRepoSnapshot,
    ): Boolean = when (val intent = pending.intent) {
        is PendingConfirmationIntent.Stash -> {
            val currentAffected = stashAffectedPaths(snapshot, intent.includeUntracked)
            currentAffected == pending.affectedPaths
        }
        is PendingConfirmationIntent.Discard -> {
            val currentUnstaged = snapshot.unstagedFiles.map { it.path }.toSet()
            intent.paths.all { it in currentUnstaged }
        }
    }

    private fun recordError(error: Throwable) {
        val domainError = when (error) {
            is GitWriteDomainError -> error
            else -> GitWriteDomainError.Domain(error.message ?: "Git write operation failed.")
        }
        _uiState.update { state ->
            state.copy(
                lastError = domainError,
                feedback = GitWriteFeedback.Error(domainError.message),
                pickerState = if (state.pickerState.isPresented) {
                    state.pickerState.copy(sheetErrorMessage = domainError.message)
                } else {
                    state.pickerState
                },
                activeConfirmation = state.activeConfirmation?.copy(
                    dialogErrorMessage = domainError.message,
                ),
            )
        }
    }

    companion object {
        fun factory(
            client: GitWriteClient,
            nowProvider: () -> Long = { System.currentTimeMillis() },
        ): ViewModelProvider.Factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(GitWriteViewModel::class.java)) {
                    "Unsupported ViewModel class: ${modelClass.name}"
                }
                return GitWriteViewModel(client = client, nowProvider = nowProvider) as T
            }
        }
    }
}
