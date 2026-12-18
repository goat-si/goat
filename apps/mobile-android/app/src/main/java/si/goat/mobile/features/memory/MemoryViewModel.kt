package si.goat.mobile.features.memory

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/**
 * Presentation ViewModel for the Memory v2 surface: `Shared` vs `Bot` bucket tabs,
 * scope/kind/query filtering, honest `incomplete` scan banner state, edit/delete mutation queue
 * with Undo Toast cancellation, and revision-checked queue flushing.
 */
class MemoryViewModel(
    private val client: MemoryClient,
    private val nowProvider: () -> Long = { System.currentTimeMillis() },
) {
    private val _uiState = MutableStateFlow(MemoryUiState())
    val uiState: StateFlow<MemoryUiState> = _uiState.asStateFlow()

    // MARK: - Loading & Filtering

    suspend fun load() {
        _uiState.update { it.copy(loadState = MemoryLoadState.Loading, actionErrorMessage = null) }
        try {
            val snapshot = client.loadSnapshot()
            _uiState.update { applySnapshot(it, snapshot).copy(loadState = MemoryLoadState.Loaded) }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: MemoryDomainError) {
            val nextLoad = if (error is MemoryDomainError.Offline) {
                MemoryLoadState.Offline(error.errorDescription)
            } else {
                MemoryLoadState.Failed(error.errorDescription)
            }
            _uiState.update { it.copy(loadState = nextLoad) }
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    loadState = MemoryLoadState.Failed(error.message ?: "Could not load memory."),
                )
            }
        }
    }

    fun selectBucketTab(tab: MemoryBucketTab) {
        _uiState.update { state ->
            when (tab) {
                MemoryBucketTab.SHARED -> state.copy(
                    selectedBucketTab = tab,
                    searchState = state.searchState.copy(bucketFilter = MemoryBucket.Shared),
                )

                MemoryBucketTab.BOT -> {
                    val botId = state.selectedBotId?.takeIf { state.knownBotIds.contains(it) }
                    state.copy(
                        selectedBucketTab = tab,
                        selectedBotId = botId,
                        searchState = state.searchState.copy(
                            bucketFilter = botId?.let { MemoryBucket.Bot(botId = it) },
                        ),
                    )
                }
            }
        }
    }

    fun selectBot(botId: String?) {
        if (botId != null) {
            val trimmed = botId.trim()
            if (trimmed.isEmpty()) {
                _uiState.update {
                    it.copy(
                        selectedBucketTab = MemoryBucketTab.BOT,
                        actionErrorMessage = MemoryDomainError.InvalidBotId.errorDescription,
                    )
                }
                return
            }
            _uiState.update {
                it.copy(
                    selectedBucketTab = MemoryBucketTab.BOT,
                    selectedBotId = trimmed,
                    searchState = it.searchState.copy(bucketFilter = MemoryBucket.Bot(botId = trimmed)),
                )
            }
        } else {
            _uiState.update {
                it.copy(
                    selectedBucketTab = MemoryBucketTab.BOT,
                    selectedBotId = null,
                    searchState = it.searchState.copy(bucketFilter = null),
                )
            }
        }
    }

    fun setScope(scope: MemoryScope) {
        _uiState.update { it.copy(searchState = it.searchState.copy(scope = scope)) }
    }

    fun setKindFilter(kind: MemoryEntryKind?) {
        _uiState.update { it.copy(searchState = it.searchState.copy(kindFilter = kind)) }
    }

    fun setQuery(query: String) {
        _uiState.update { it.copy(searchState = it.searchState.copy(query = query)) }
    }

    fun clearFilters() {
        _uiState.update { state ->
            val clearBot = state.selectedBucketTab == MemoryBucketTab.BOT
            state.copy(
                selectedBotId = if (clearBot) null else state.selectedBotId,
                searchState = state.searchState.copy(
                    query = "",
                    scope = MemoryScope.ALL,
                    kindFilter = null,
                    bucketFilter = if (clearBot) null else state.searchState.bucketFilter,
                ),
            )
        }
    }

    fun dismissError() {
        _uiState.update { it.copy(actionErrorMessage = null) }
    }

    // MARK: - Edit & Delete Queue + Undo Toast

    fun beginEdit(entry: MemoryEntry) {
        if (entry.readOnly) {
            _uiState.update {
                it.copy(
                    actionErrorMessage = MemoryDomainError.ReadOnlyEntry(entryId = entry.entryId).errorDescription,
                )
            }
            return
        }
        _uiState.update {
            it.copy(
                actionErrorMessage = null,
                activeEditDraft = MemoryEditDraftState(
                    entryId = entry.entryId,
                    expectedRevision = entry.revision,
                    bucket = entry.bucket,
                    scope = entry.scope,
                    title = entry.title,
                    content = entry.content,
                    tagsText = entry.tags.joinToString(", "),
                ),
            )
        }
    }

    fun updateEditDraft(
        title: String? = null,
        content: String? = null,
        tagsText: String? = null,
    ) {
        _uiState.update { state ->
            val draft = state.activeEditDraft ?: return@update state
            state.copy(
                activeEditDraft = draft.copy(
                    title = title ?: draft.title,
                    content = content ?: draft.content,
                    tagsText = tagsText ?: draft.tagsText,
                    validationError = null,
                ),
            )
        }
    }

    fun cancelEditDraft() {
        _uiState.update { it.copy(activeEditDraft = null) }
    }

    suspend fun submitActiveEdit(): Boolean {
        val draft = _uiState.value.activeEditDraft ?: return false
        if (draft.isSubmitting) return false
        _uiState.update { state ->
            state.copy(
                activeEditDraft = state.activeEditDraft?.copy(
                    isSubmitting = true,
                    validationError = null,
                ),
            )
        }

        val parsedTags = draft.tagsText
            .split(Regex("[,\\s]+"))
            .filter { it.isNotEmpty() }

        val queued = queueEdit(
            entryId = draft.entryId,
            expectedRevision = draft.expectedRevision,
            title = draft.title,
            content = draft.content,
            tags = parsedTags,
        )
        return if (queued != null) {
            _uiState.update { it.copy(activeEditDraft = null) }
            true
        } else {
            _uiState.update { state ->
                state.copy(
                    activeEditDraft = state.activeEditDraft?.copy(
                        isSubmitting = false,
                        validationError = state.actionErrorMessage,
                    ),
                )
            }
            false
        }
    }

    suspend fun queueEdit(
        entryId: String,
        expectedRevision: String,
        title: String,
        content: String,
        tags: List<String>,
    ): PendingMemoryMutation? {
        _uiState.update { it.copy(actionErrorMessage = null) }
        return try {
            val mutation = client.queueEdit(
                entryId = entryId,
                expectedRevision = expectedRevision,
                title = title,
                content = content,
                tags = tags,
                nowMs = nowProvider(),
            )
            val displayName = title.trim().ifEmpty { entryId }
            _uiState.update { state ->
                state.copy(
                    pendingMutations = state.pendingMutations + mutation,
                    undoToast = MemoryUndoToastState(
                        mutationId = mutation.mutationId,
                        entryId = entryId,
                        message = "Edit queued for \"$displayName\"",
                        isDelete = false,
                    ),
                )
            }
            mutation
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: MemoryDomainError) {
            _uiState.update { state ->
                state.copy(
                    loadState = if (error is MemoryDomainError.Offline) {
                        MemoryLoadState.Offline(error.errorDescription)
                    } else {
                        state.loadState
                    },
                    actionErrorMessage = error.errorDescription,
                )
            }
            null
        } catch (error: Exception) {
            _uiState.update {
                it.copy(actionErrorMessage = error.message ?: "Failed to queue edit.")
            }
            null
        }
    }

    suspend fun queueDelete(
        entry: MemoryEntry,
        reason: String? = null,
    ): PendingMemoryMutation? {
        _uiState.update { it.copy(actionErrorMessage = null) }
        return try {
            val mutation = client.queueDelete(
                entryId = entry.entryId,
                expectedRevision = entry.revision,
                reason = reason,
                nowMs = nowProvider(),
            )
            _uiState.update { state ->
                state.copy(
                    pendingMutations = state.pendingMutations + mutation,
                    undoToast = MemoryUndoToastState(
                        mutationId = mutation.mutationId,
                        entryId = entry.entryId,
                        message = "Delete queued for \"${entry.title}\"",
                        isDelete = true,
                    ),
                )
            }
            mutation
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: MemoryDomainError) {
            _uiState.update { state ->
                state.copy(
                    loadState = if (error is MemoryDomainError.Offline) {
                        MemoryLoadState.Offline(error.errorDescription)
                    } else {
                        state.loadState
                    },
                    actionErrorMessage = error.errorDescription,
                )
            }
            null
        } catch (error: Exception) {
            _uiState.update {
                it.copy(actionErrorMessage = error.message ?: "Failed to queue delete.")
            }
            null
        }
    }

    /** Cancels the most recently queued mutation surfaced by the floating Undo Toast. */
    suspend fun undoLastMutation(): Boolean {
        val toast = _uiState.value.undoToast ?: return false
        return cancelMutation(mutationId = toast.mutationId)
    }

    suspend fun cancelMutation(mutationId: String): Boolean {
        _uiState.update { it.copy(actionErrorMessage = null) }
        return try {
            client.cancelMutation(mutationId = mutationId)
            _uiState.update { state ->
                state.copy(
                    pendingMutations = state.pendingMutations.filterNot { it.mutationId == mutationId },
                    conflictedMutations = state.conflictedMutations.filterNot { it.mutationId == mutationId },
                    undoToast = state.undoToast?.takeUnless { it.mutationId == mutationId },
                )
            }
            true
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: MemoryDomainError) {
            _uiState.update { it.copy(actionErrorMessage = error.errorDescription) }
            false
        } catch (error: Exception) {
            _uiState.update {
                it.copy(actionErrorMessage = error.message ?: "Failed to cancel mutation.")
            }
            false
        }
    }

    fun dismissUndoToast() {
        _uiState.update { it.copy(undoToast = null) }
    }

    fun dismissConflictedMutation(mutationId: String) {
        _uiState.update { state ->
            state.copy(
                conflictedMutations = state.conflictedMutations.filterNot { it.mutationId == mutationId },
            )
        }
    }

    /** Flushes all pending queued mutations in FIFO order, reporting committed count and surfacing conflicts. */
    suspend fun flushPendingMutations(): Int {
        if (_uiState.value.isFlushingQueue) return 0
        _uiState.update { it.copy(isFlushingQueue = true) }

        val toFlush = _uiState.value.pendingMutations.toList()
        var committedCount = 0

        try {
            for (mutation in toFlush) {
                try {
                    val snapshot = client.commitMutation(
                        mutationId = mutation.mutationId,
                        nowMs = nowProvider(),
                    )
                    _uiState.update { state ->
                        applySnapshot(state, snapshot).copy(
                            undoToast = state.undoToast?.takeUnless { it.mutationId == mutation.mutationId },
                        )
                    }
                    committedCount += 1
                } catch (ce: CancellationException) {
                    throw ce
                } catch (error: MemoryDomainError) {
                    when (error) {
                        is MemoryDomainError.RevisionMismatch -> {
                            val conflicted = mutation.copy(
                                status = MemoryMutationStatus.Conflict(actualRevision = error.actualRevision),
                            )
                            val refreshed = safeLoadSnapshot()
                            _uiState.update { state ->
                                val base = if (refreshed != null) applySnapshot(state, refreshed) else state
                                base.copy(
                                    pendingMutations = base.pendingMutations.filterNot {
                                        it.mutationId == mutation.mutationId
                                    },
                                    conflictedMutations = base.conflictedMutations
                                        .filterNot { it.mutationId == mutation.mutationId } + conflicted,
                                    undoToast = base.undoToast?.takeUnless {
                                        it.mutationId == mutation.mutationId
                                    },
                                    actionErrorMessage = error.errorDescription,
                                )
                            }
                        }

                        is MemoryDomainError.Offline -> {
                            _uiState.update { state ->
                                state.copy(
                                    loadState = MemoryLoadState.Offline(error.errorDescription),
                                    actionErrorMessage = error.errorDescription,
                                )
                            }
                            return committedCount
                        }

                        else -> {
                            val refreshed = safeLoadSnapshot()
                            _uiState.update { state ->
                                val base = if (refreshed != null) applySnapshot(state, refreshed) else state
                                base.copy(
                                    pendingMutations = base.pendingMutations.filterNot {
                                        it.mutationId == mutation.mutationId
                                    },
                                    actionErrorMessage = error.errorDescription,
                                )
                            }
                        }
                    }
                } catch (error: Exception) {
                    _uiState.update {
                        it.copy(actionErrorMessage = error.message ?: "Failed to commit mutation.")
                    }
                }
            }
            return committedCount
        } finally {
            _uiState.update { it.copy(isFlushingQueue = false) }
        }
    }

    private suspend fun safeLoadSnapshot(): MemorySnapshot? = try {
        client.loadSnapshot()
    } catch (ce: CancellationException) {
        throw ce
    } catch (_: Exception) {
        null
    }

    private fun applySnapshot(state: MemoryUiState, snapshot: MemorySnapshot): MemoryUiState =
        state.copy(
            entries = snapshot.entries,
            pendingMutations = snapshot.pendingMutations,
            searchState = state.searchState.copy(
                incomplete = snapshot.incomplete,
                incompleteReason = snapshot.incompleteReason,
            ),
        )
}
