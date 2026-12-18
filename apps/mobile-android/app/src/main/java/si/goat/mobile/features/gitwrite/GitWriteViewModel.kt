package si.goat.mobile.features.gitwrite

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/**
 * Presentation ViewModel for the GOAT 2 Native M4-B Git Write domain.
 *
 * Manages staging/unstaging selections, commit drafting with live inline validation,
 * branch & worktree mutations, and single-use destructive confirmation challenges.
 */
class GitWriteViewModel(
    private val client: GitWriteClient,
    private val nowProvider: () -> Long = { System.currentTimeMillis() },
) {
    private val _uiState = MutableStateFlow(GitWriteUiState())
    val uiState: StateFlow<GitWriteUiState> = _uiState.asStateFlow()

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
        _uiState.update { it.copy(pickerState = transform(it.pickerState)) }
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
            state.copy(activeConfirmation = current.copy(isArmed = armed))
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
        _uiState.update {
            it.copy(
                loadState = GitWriteLoadState.Loading,
                lastError = null,
                feedback = null,
            )
        }
        try {
            val loaded = client.loadSnapshot()
            applyLoadedSnapshot(loaded)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: GitWriteDomainError) {
            val nextLoadState = when (error) {
                is GitWriteDomainError.Offline -> GitWriteLoadState.Offline(error.message)
                else -> GitWriteLoadState.Failed(error.message)
            }
            _uiState.update { it.copy(lastError = error, loadState = nextLoadState) }
        } catch (error: Throwable) {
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
            onSuccess = { it.copy(pickerState = it.pickerState.copy(isPresented = false)) },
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
                    pickerState = state.pickerState.copy(
                        newBranchName = "",
                        newBranchBaseRef = "",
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
                    pickerState = state.pickerState.copy(isPresented = false),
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
                    ),
                )
            },
        )
    }

    // Single-use destructive confirmation fence

    suspend fun requestDiscardConfirmation(paths: List<String>) {
        if (_uiState.value.isBusy) return
        _uiState.update { it.copy(isBusy = true, lastError = null, feedback = null) }
        try {
            val challenge = client.requestConfirmation(
                action = GitWriteAction.DISCARD_CHANGES,
                targets = paths,
                nowMs = nowProvider(),
            )
            _uiState.update {
                it.copy(
                    activeConfirmation = ActiveConfirmationDialogState(
                        challenge = challenge,
                        intent = PendingConfirmationIntent.Discard(paths),
                        isArmed = false,
                    ),
                )
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            recordError(error)
        } finally {
            _uiState.update { it.copy(isBusy = false) }
        }
    }

    suspend fun requestStashConfirmation(message: String? = null, includeUntracked: Boolean) {
        if (_uiState.value.isBusy) return
        _uiState.update { it.copy(isBusy = true, lastError = null, feedback = null) }
        val targets = if (includeUntracked) listOf("include_untracked") else emptyList()
        val resolvedMessage = message?.trim()?.takeIf { it.isNotEmpty() }
        try {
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
                    ),
                )
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            recordError(error)
        } finally {
            _uiState.update { it.copy(isBusy = false) }
        }
    }

    suspend fun confirmPendingChallenge() {
        val pending = _uiState.value.activeConfirmation
        if (pending == null) {
            recordError(GitWriteDomainError.InvalidConfirmationToken)
            return
        }
        if (_uiState.value.isBusy) return
        _uiState.update { it.copy(isBusy = true, lastError = null, feedback = null) }

        val nowMs = nowProvider()
        try {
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
            applyLoadedSnapshot(updated) { state ->
                state.copy(
                    activeConfirmation = null,
                    stashMessage = if (clearStashMessage) "" else state.stashMessage,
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
        if (_uiState.value.isBusy) return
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
            val previousRepoPath = state.snapshot?.repoPath
            val switchedRepo = previousRepoPath != null && previousRepoPath != snapshot.repoPath
            val updated = if (switchedRepo) {
                state.copy(
                    loadState = GitWriteLoadState.Loaded(snapshot),
                    activeConfirmation = null,
                    selectedStagePaths = emptySet(),
                    selectedUnstagePaths = emptySet(),
                    commitDraft = GitCommitDraft(),
                )
            } else {
                state.copy(
                    loadState = GitWriteLoadState.Loaded(snapshot),
                    selectedStagePaths = state.selectedStagePaths.intersect(validUnstaged),
                    selectedUnstagePaths = state.selectedUnstagePaths.intersect(validStaged),
                )
            }
            extraTransform(updated)
        }
    }

    private fun recordError(error: Throwable) {
        val domainError = when (error) {
            is GitWriteDomainError -> error
            else -> GitWriteDomainError.Domain(error.message ?: "Git write operation failed.")
        }
        _uiState.update {
            it.copy(
                lastError = domainError,
                feedback = GitWriteFeedback.Error(domainError.message),
            )
        }
    }
}
