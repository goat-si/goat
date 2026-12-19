package si.goat.mobile.features.notes

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import java.util.Locale
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Lifecycle-aware Presentation ViewModel for the Notes & Artifacts surface: deterministic
 * search/tag/kind/pinned filtering, markdown draft editing with preview toggle, unsaved-draft
 * exit guard, explicit delete confirmation, safe `receiveRemoteNote` conflict detection without
 * mutating `saveNote`, and `expected_version` conflict resolution.
 */
class NotesViewModel(
    private val client: NotesClient,
    private val nowProvider: () -> Long = { System.currentTimeMillis() },
    private val externalScope: CoroutineScope? = null,
) : ViewModel() {
    private val _uiState = MutableStateFlow(NotesUiState())
    val uiState: StateFlow<NotesUiState> = _uiState.asStateFlow()

    private val workScope: CoroutineScope
        get() = externalScope ?: viewModelScope

    // ViewModelScope launchers for UI events (survive configuration changes)

    fun launchLoad(): Job = workScope.launch { load() }

    fun launchRefresh(): Job = workScope.launch { refresh() }

    fun launchSaveActiveDraft(): Job = workScope.launch { saveActiveDraft() }

    fun launchResolveConflict(strategy: NoteConflictResolution): Job =
        workScope.launch { resolveConflict(strategy) }

    fun launchConfirmDeleteNote(): Job = workScope.launch { confirmDeleteNote() }

    // MARK: - Loading & Filtering

    suspend fun load() {
        _uiState.update { it.copy(loadState = NotesLoadState.Loading, bannerMessage = null) }
        try {
            val loaded = client.loadCatalog()
            _uiState.update { it.copy(records = loaded, loadState = NotesLoadState.Loaded) }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: NotesDomainError) {
            val nextLoad = if (error is NotesDomainError.Offline) {
                NotesLoadState.Offline(error.errorDescription)
            } else {
                NotesLoadState.Failed(error.errorDescription)
            }
            _uiState.update { it.copy(loadState = nextLoad) }
        } catch (error: Exception) {
            _uiState.update {
                it.copy(loadState = NotesLoadState.Failed(error.message ?: "Could not load notes."))
            }
        }
    }

    /** Pull-to-refresh inside [viewModelScope] so rotation mid-refresh never strands Loading. */
    suspend fun refresh() {
        if (_uiState.value.isRefreshing) return
        _uiState.update { it.copy(isRefreshing = true) }
        try {
            val loaded = client.loadCatalog()
            _uiState.update {
                it.copy(
                    records = loaded,
                    loadState = NotesLoadState.Loaded,
                    isRefreshing = false,
                )
            }
        } catch (ce: CancellationException) {
            _uiState.update { it.copy(isRefreshing = false) }
            throw ce
        } catch (error: NotesDomainError) {
            _uiState.update { state ->
                val nextLoad = if (error is NotesDomainError.Offline) {
                    NotesLoadState.Offline(error.errorDescription)
                } else {
                    NotesLoadState.Failed(error.errorDescription)
                }
                state.copy(loadState = nextLoad, isRefreshing = false)
            }
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    loadState = NotesLoadState.Failed(error.message ?: "Could not load notes."),
                    isRefreshing = false,
                )
            }
        }
    }

    fun setQuery(query: String) {
        _uiState.update { it.copy(filter = it.filter.copy(query = query)) }
    }

    fun toggleTagFilter(tag: String) {
        val normalized = tag.trim().lowercase(Locale.ROOT)
        if (normalized.isEmpty()) return
        _uiState.update { state ->
            val current = state.filter.requiredTags
            val nextTags = if (current.contains(normalized)) {
                current.filterNot { it == normalized }
            } else {
                (current + normalized).sorted()
            }
            state.copy(filter = state.filter.copy(requiredTags = nextTags))
        }
    }

    fun setKindFilter(kind: NoteItemKind?) {
        _uiState.update { it.copy(filter = it.filter.copy(kind = kind)) }
    }

    fun setSelectedKindOption(option: NoteKindFilterOption) {
        setKindFilter(option.itemKind)
    }

    fun setPinnedOnly(pinnedOnly: Boolean) {
        _uiState.update { it.copy(filter = it.filter.copy(pinnedOnly = pinnedOnly)) }
    }

    fun clearFilters() {
        _uiState.update { it.copy(filter = NoteFilter()) }
    }

    fun dismissBanner() {
        _uiState.update { it.copy(bannerMessage = null) }
    }

    // MARK: - Draft Editing & Unsaved Exit Guard

    fun openNewNote(kind: NoteItemKind = NoteItemKind.NOTE) {
        val draft = NoteDraft(
            noteId = "",
            baseVersion = 0L,
            title = "",
            body = "",
            tags = emptyList(),
            updatedAtMs = nowProvider(),
            dirty = false,
        )
        _uiState.update {
            it.copy(
                activeConflict = null,
                showDiscardDraftDialog = false,
                pendingDeleteNote = null,
                editorState = NotesEditorSheetState(
                    isNewNote = true,
                    kind = kind,
                    draft = draft,
                    mode = NoteEditorMode.WRITE,
                ),
            )
        }
    }

    fun openNote(record: NoteRecord) {
        val draft = NoteDraft(
            noteId = record.noteId,
            baseVersion = record.version,
            title = record.title,
            body = record.body,
            tags = record.tags,
            updatedAtMs = record.updatedAtMs,
            dirty = false,
        )
        _uiState.update { state ->
            val conflict = state.activeConflict?.takeIf { it.noteId == record.noteId }
            state.copy(
                activeConflict = conflict,
                showDiscardDraftDialog = false,
                pendingDeleteNote = null,
                editorState = NotesEditorSheetState(
                    isNewNote = false,
                    kind = record.kind,
                    draft = draft,
                    mode = NoteEditorMode.WRITE,
                ),
            )
        }
    }

    /**
     * Guards editor exit: closes immediately when clean, or surfaces the unsaved-draft
     * confirmation dialog when dirty (wired to both the Close CTA and Android `BackHandler`).
     */
    fun requestCloseEditor() {
        val state = _uiState.value
        val editor = state.editorState ?: return
        if (isEditorLocked(state, editor)) return
        if (editor.draft.dirty) {
            _uiState.update { it.copy(showDiscardDraftDialog = true) }
        } else {
            closeEditor()
        }
    }

    fun dismissDiscardDraftDialog() {
        _uiState.update { it.copy(showDiscardDraftDialog = false) }
    }

    fun confirmDiscardAndCloseEditor() {
        closeEditor()
    }

    fun closeEditor() {
        _uiState.update {
            it.copy(
                editorState = null,
                activeConflict = null,
                showDiscardDraftDialog = false,
                pendingDeleteNote = null,
            )
        }
    }

    fun setEditorMode(mode: NoteEditorMode) {
        _uiState.update { state ->
            val editor = state.editorState ?: return@update state
            state.copy(editorState = editor.copy(mode = mode))
        }
    }

    fun setEditorKind(kind: NoteItemKind) {
        _uiState.update { state ->
            val editor = state.editorState ?: return@update state
            if (!editor.isNewNote || isEditorLocked(state, editor)) return@update state
            state.copy(editorState = editor.copy(kind = kind))
        }
    }

    fun setTagInput(input: String) {
        _uiState.update { state ->
            val editor = state.editorState ?: return@update state
            if (isEditorLocked(state, editor)) return@update state
            state.copy(editorState = editor.copy(tagInput = input))
        }
    }

    fun updateDraft(
        title: String? = null,
        body: String? = null,
        tags: List<String>? = null,
    ) {
        val currentState = _uiState.value
        val currentEditor = currentState.editorState ?: return
        if (isEditorLocked(currentState, currentEditor)) return
        val nextDraftBase = currentEditor.draft.copy(
            title = title ?: currentEditor.draft.title,
            body = body ?: currentEditor.draft.body,
            tags = tags ?: currentEditor.draft.tags,
            updatedAtMs = nowProvider(),
        )
        val dirty = if (currentEditor.isNewNote) {
            nextDraftBase.title.isNotEmpty() ||
                nextDraftBase.body.isNotEmpty() ||
                nextDraftBase.tags.isNotEmpty()
        } else {
            val committed = currentState.records.firstOrNull { it.noteId == nextDraftBase.noteId }
            if (committed != null) {
                nextDraftBase.title != committed.title ||
                    nextDraftBase.body != committed.body ||
                    nextDraftBase.tags != committed.tags
            } else {
                true
            }
        }
        val nextDraft = nextDraftBase.copy(dirty = dirty)
        val nextEditor = currentEditor.copy(draft = nextDraft, validationError = null)

        _uiState.update { state ->
            val updatedConflict = state.activeConflict?.let { conflict ->
                if (conflict.noteId == nextDraft.noteId) {
                    conflict.copy(
                        localTitle = nextDraft.title,
                        localBody = nextDraft.body,
                        localTags = nextDraft.tags,
                    )
                } else {
                    conflict
                }
            }
            state.copy(editorState = nextEditor, activeConflict = updatedConflict)
        }
    }

    fun addDraftTag(rawTag: String): Boolean {
        val state = _uiState.value
        val current = state.editorState ?: return false
        if (isEditorLocked(state, current)) return false
        return try {
            val normalized = NotesValidation.validateAndNormalizeTags(current.draft.tags + rawTag)
            _uiState.update { state ->
                val editor = state.editorState ?: return@update state
                state.copy(editorState = editor.copy(tagInput = "", validationError = null))
            }
            updateDraft(tags = normalized)
            true
        } catch (error: NotesDomainError) {
            _uiState.update { state ->
                val editor = state.editorState ?: return@update state
                state.copy(editorState = editor.copy(validationError = error.errorDescription))
            }
            false
        } catch (error: Throwable) {
            _uiState.update { state ->
                val editor = state.editorState ?: return@update state
                state.copy(
                    editorState = editor.copy(validationError = error.message ?: "Invalid tag."),
                )
            }
            false
        }
    }

    fun removeDraftTag(tag: String) {
        val state = _uiState.value
        val current = state.editorState ?: return
        if (isEditorLocked(state, current)) return
        val remaining = current.draft.tags.filterNot { it == tag }
        updateDraft(tags = remaining)
    }

    // MARK: - Explicit Revision-Bound Delete Confirmation (with Dirty-Draft Protection)

    fun requestDeleteConfirmation(noteId: String) {
        val state = _uiState.value
        val record = state.records.firstOrNull { it.noteId == noteId } ?: return
        val editor = state.editorState
        val hasUnsavedEdits = editor != null &&
            !editor.isNewNote &&
            editor.draft.noteId == noteId &&
            (editor.draft.dirty || editor.isSaving || state.activeConflict?.noteId == noteId)
        if (hasUnsavedEdits) {
            _uiState.update {
                it.copy(
                    editorState = it.editorState?.copy(
                        validationError = "This note has unsaved edits. Save or discard them before deleting.",
                    ),
                )
            }
            return
        }
        _uiState.update { it.copy(pendingDeleteNote = record) }
    }

    fun cancelDeleteConfirmation() {
        _uiState.update { it.copy(pendingDeleteNote = null) }
    }

    suspend fun confirmDeleteNote(): Boolean {
        val state = _uiState.value
        val target = state.pendingDeleteNote ?: return false
        val editor = state.editorState
        val hasUnsavedEdits = editor != null &&
            !editor.isNewNote &&
            editor.draft.noteId == target.noteId &&
            (editor.draft.dirty || editor.isSaving || state.activeConflict?.noteId == target.noteId)
        if (hasUnsavedEdits) {
            _uiState.update {
                it.copy(
                    pendingDeleteNote = null,
                    editorState = it.editorState?.copy(
                        validationError = "This note has unsaved edits. Save or discard them before deleting.",
                    ),
                )
            }
            return false
        }
        val currentRecord = state.records.firstOrNull { it.noteId == target.noteId }
        if (currentRecord != null && currentRecord.version != target.version) {
            val conflictError = NotesDomainError.RevisionConflict(
                noteId = target.noteId,
                expectedVersion = target.version,
                actualVersion = currentRecord.version,
            )
            _uiState.update {
                it.copy(
                    pendingDeleteNote = null,
                    bannerMessage = conflictError.errorDescription,
                    editorState = it.editorState?.copy(validationError = conflictError.errorDescription),
                )
            }
            return false
        }
        _uiState.update { it.copy(pendingDeleteNote = null) }
        return deleteNote(noteId = target.noteId, expectedVersion = target.version)
    }

    // MARK: - Save & Optimistic Concurrency Conflict Resolution

    suspend fun saveActiveDraft(): Boolean {
        val initialState = _uiState.value
        val current = initialState.editorState ?: return false
        if (isEditorLocked(initialState, current)) return false
        _uiState.update { state ->
            val editor = state.editorState ?: return@update state
            state.copy(editorState = editor.copy(isSaving = true, validationError = null))
        }

        val nowMs = nowProvider()
        return try {
            if (current.isNewNote) {
                val created = client.createNote(
                    kind = current.kind,
                    title = current.draft.title,
                    body = current.draft.body,
                    tags = current.draft.tags,
                    nowMs = nowMs,
                )
                _uiState.update { state ->
                    state.copy(
                        records = upsertRecord(state.records, created),
                        loadState = NotesLoadState.Loaded,
                        activeConflict = null,
                        showDiscardDraftDialog = false,
                        editorState = editorStateForRecord(created, mode = current.mode),
                        bannerMessage = "Created \"${created.title}\".",
                    )
                }
                true
            } else {
                val saved = client.saveNote(
                    noteId = current.draft.noteId,
                    expectedVersion = current.draft.baseVersion,
                    title = current.draft.title,
                    body = current.draft.body,
                    tags = current.draft.tags,
                    nowMs = nowMs,
                )
                _uiState.update { state ->
                    state.copy(
                        records = upsertRecord(state.records, saved),
                        loadState = NotesLoadState.Loaded,
                        activeConflict = null,
                        showDiscardDraftDialog = false,
                        editorState = editorStateForRecord(saved, mode = current.mode),
                        bannerMessage = "Saved v${saved.version}.",
                    )
                }
                true
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: NotesDomainError) {
            when (error) {
                is NotesDomainError.RevisionConflict -> {
                    val refreshed = try {
                        client.loadCatalog()
                    } catch (ce: CancellationException) {
                        throw ce
                    } catch (_: Exception) {
                        null
                    }
                    _uiState.update { state ->
                        val records = refreshed ?: state.records
                        val remote = records.firstOrNull { it.noteId == error.noteId }
                        val conflict = NoteConflict(
                            noteId = error.noteId,
                            baseVersion = error.expectedVersion,
                            remoteVersion = remote?.version ?: error.actualVersion,
                            localTitle = current.draft.title,
                            localBody = current.draft.body,
                            localTags = NotesValidation.normalizeTagsLossy(current.draft.tags),
                            remoteTitle = remote?.title ?: current.draft.title,
                            remoteBody = remote?.body ?: "",
                            remoteTags = remote?.tags ?: emptyList(),
                        )
                        state.copy(
                            records = records,
                            activeConflict = conflict,
                            editorState = state.editorState?.copy(
                                isSaving = false,
                                validationError = null,
                            ),
                        )
                    }
                }

                is NotesDomainError.Offline -> {
                    _uiState.update { state ->
                        state.copy(
                            loadState = NotesLoadState.Offline(error.errorDescription),
                            editorState = state.editorState?.copy(
                                isSaving = false,
                                validationError = error.errorDescription,
                            ),
                        )
                    }
                }

                else -> {
                    _uiState.update { state ->
                        state.copy(
                            editorState = state.editorState?.copy(
                                isSaving = false,
                                validationError = error.errorDescription,
                            ),
                        )
                    }
                }
            }
            false
        } catch (error: Exception) {
            _uiState.update { state ->
                state.copy(
                    editorState = state.editorState?.copy(
                        isSaving = false,
                        validationError = error.message ?: "Save failed.",
                    ),
                )
            }
            false
        }
    }

    suspend fun resolveConflict(strategy: NoteConflictResolution): NoteConflictOutcome? {
        val currentState = _uiState.value
        val conflict = currentState.activeConflict ?: return null
        if (currentState.isResolvingConflict) return null
        _uiState.update { it.copy(isResolvingConflict = true) }

        val draft = currentState.editorState?.draft?.takeIf { it.noteId == conflict.noteId }
        val localTitle = draft?.title ?: conflict.localTitle
        val localBody = draft?.body ?: conflict.localBody
        val localTags = draft?.tags ?: conflict.localTags

        return try {
            val outcome = client.resolveConflict(
                noteId = conflict.noteId,
                strategy = strategy,
                localTitle = localTitle,
                localBody = localBody,
                localTags = localTags,
                nowMs = nowProvider(),
            )
            _uiState.update { state ->
                var nextRecords = state.records
                outcome.updatedRecord?.let { nextRecords = upsertRecord(nextRecords, it) }
                outcome.createdCopy?.let { nextRecords = upsertRecord(nextRecords, it) }

                val currentEditor = state.editorState
                val matchesConflictEditor = currentEditor != null &&
                    !currentEditor.isNewNote &&
                    currentEditor.draft.noteId == conflict.noteId
                val currentMode = currentEditor?.mode
                val nextEditor = if (!matchesConflictEditor || currentMode == null) {
                    currentEditor
                } else {
                    when (strategy) {
                        NoteConflictResolution.KEEP_LOCAL -> {
                            outcome.updatedRecord?.let { editorStateForRecord(it, mode = currentMode) }
                                ?: currentEditor
                        }

                        NoteConflictResolution.KEEP_REMOTE -> {
                            outcome.updatedRecord?.let { editorStateForRecord(it, mode = currentMode) }
                                ?: currentEditor
                        }

                        NoteConflictResolution.SAVE_AS_COPY -> {
                            outcome.createdCopy?.let { editorStateForRecord(it, mode = currentMode) }
                                ?: currentEditor
                        }
                    }
                }

                val banner = when (strategy) {
                    NoteConflictResolution.KEEP_LOCAL ->
                        "Kept local edits at v${outcome.updatedRecord?.version ?: (conflict.remoteVersion + 1L)}."

                    NoteConflictResolution.KEEP_REMOTE ->
                        "Loaded remote v${outcome.updatedRecord?.version ?: conflict.remoteVersion}."

                    NoteConflictResolution.SAVE_AS_COPY ->
                        "Saved local draft as \"${outcome.copyTitle ?: "Copy"}\"."
                }

                state.copy(
                    records = nextRecords,
                    lastConflictOutcome = outcome,
                    activeConflict = null,
                    showDiscardDraftDialog = false,
                    loadState = NotesLoadState.Loaded,
                    editorState = nextEditor,
                    bannerMessage = banner,
                    isResolvingConflict = false,
                )
            }
            outcome
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: NotesDomainError) {
            _uiState.update { state ->
                state.copy(
                    loadState = if (error is NotesDomainError.Offline) {
                        NotesLoadState.Offline(error.errorDescription)
                    } else {
                        state.loadState
                    },
                    editorState = state.editorState?.copy(validationError = error.errorDescription),
                    isResolvingConflict = false,
                )
            }
            null
        } catch (error: Exception) {
            _uiState.update { state ->
                state.copy(
                    editorState = state.editorState?.copy(
                        validationError = error.message ?: "Failed to resolve conflict.",
                    ),
                    isResolvingConflict = false,
                )
            }
            null
        }
    }

    suspend fun deleteNote(noteId: String, expectedVersion: Long? = null): Boolean {
        if (_uiState.value.deletingNoteId != null) return false
        _uiState.update { it.copy(deletingNoteId = noteId) }
        return try {
            if (expectedVersion != null) {
                client.deleteNote(noteId = noteId, expectedVersion = expectedVersion)
            } else {
                client.deleteNote(noteId = noteId)
            }
            _uiState.update { state ->
                state.copy(
                    records = state.records.filterNot { it.noteId == noteId },
                    editorState = state.editorState?.takeUnless { !it.isNewNote && it.draft.noteId == noteId },
                    activeConflict = state.activeConflict?.takeUnless { it.noteId == noteId },
                    pendingDeleteNote = state.pendingDeleteNote?.takeUnless { it.noteId == noteId },
                    showDiscardDraftDialog = false,
                    bannerMessage = "Deleted note.",
                )
            }
            true
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: NotesDomainError) {
            _uiState.update { state ->
                state.copy(
                    loadState = if (error is NotesDomainError.Offline) {
                        NotesLoadState.Offline(error.errorDescription)
                    } else {
                        state.loadState
                    },
                    bannerMessage = error.errorDescription,
                    editorState = state.editorState?.copy(validationError = error.errorDescription),
                )
            }
            false
        } catch (error: Exception) {
            _uiState.update { state ->
                state.copy(
                    bannerMessage = error.message ?: "Failed to delete note.",
                    editorState = state.editorState?.copy(
                        validationError = error.message ?: "Failed to delete note.",
                    ),
                )
            }
            false
        } finally {
            _uiState.update { state ->
                if (state.deletingNoteId == noteId) state.copy(deletingNoteId = null) else state
            }
        }
    }

    /**
     * Applies an incoming remote note update safely:
     * - Monotonic version check rejects older remote revisions BEFORE touching the client store or catalog.
     * - Clean open editors refresh cleanly to the newer remote revision.
     * - Dirty open editors flag an active [NoteConflict] via non-mutating [NotesClient.recordDetectedConflict]
     *   and NEVER call `client.saveNote` (preventing accidental remote overwrites).
     */
    suspend fun receiveRemoteNote(record: NoteRecord) {
        val existingLocal = _uiState.value.records.firstOrNull { it.noteId == record.noteId }
        if (existingLocal != null && record.version < existingLocal.version) {
            return
        }
        val persisted = try {
            client.upsertRemoteNote(record)
        } catch (ce: CancellationException) {
            throw ce
        } catch (_: Exception) {
            record
        }
        if (existingLocal != null && persisted.version < existingLocal.version) {
            return
        }
        var accepted = false
        _uiState.update { state ->
            val currentLocal = state.records.firstOrNull { it.noteId == persisted.noteId }
            if (currentLocal != null && persisted.version < currentLocal.version) {
                state
            } else {
                accepted = true
                state.copy(records = upsertRecord(state.records, persisted))
            }
        }
        if (!accepted) return

        val current = _uiState.value.editorState ?: return
        if (current.isNewNote ||
            current.draft.noteId != persisted.noteId ||
            persisted.version <= current.draft.baseVersion
        ) {
            return
        }

        if (!current.draft.dirty) {
            _uiState.update { state ->
                state.copy(editorState = editorStateForRecord(persisted, mode = current.mode))
            }
            return
        }

        val differs = current.draft.title != persisted.title ||
            current.draft.body != persisted.body ||
            current.draft.tags != persisted.tags
        if (differs) {
            val conflict = NoteConflict(
                noteId = persisted.noteId,
                baseVersion = current.draft.baseVersion,
                remoteVersion = persisted.version,
                localTitle = current.draft.title,
                localBody = current.draft.body,
                localTags = NotesValidation.normalizeTagsLossy(current.draft.tags),
                remoteTitle = persisted.title,
                remoteBody = persisted.body,
                remoteTags = persisted.tags,
            )
            try {
                client.recordDetectedConflict(conflict)
            } catch (ce: CancellationException) {
                throw ce
            } catch (_: Exception) {
                // Local conflict state still protects the diverged draft.
            }
            _uiState.update { state ->
                state.copy(activeConflict = conflict)
            }
        }
    }

    private fun isEditorLocked(state: NotesUiState, editor: NotesEditorSheetState): Boolean =
        editor.isSaving ||
            state.isResolvingConflict ||
            (!editor.isNewNote && state.deletingNoteId == editor.draft.noteId)

    private fun upsertRecord(records: List<NoteRecord>, record: NoteRecord): List<NoteRecord> {
        val index = records.indexOfFirst { it.noteId == record.noteId }
        return if (index >= 0) {
            records.toMutableList().apply { this[index] = record }
        } else {
            records + record
        }
    }

    private fun editorStateForRecord(
        record: NoteRecord,
        mode: NoteEditorMode,
    ): NotesEditorSheetState = NotesEditorSheetState(
        isNewNote = false,
        kind = record.kind,
        draft = NoteDraft(
            noteId = record.noteId,
            baseVersion = record.version,
            title = record.title,
            body = record.body,
            tags = record.tags,
            updatedAtMs = record.updatedAtMs,
            dirty = false,
        ),
        mode = mode,
    )

    companion object {
        fun factory(
            client: NotesClient,
            nowProvider: () -> Long = { System.currentTimeMillis() },
        ): ViewModelProvider.Factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(NotesViewModel::class.java)) {
                    "Unsupported ViewModel class: ${modelClass.name}"
                }
                return NotesViewModel(client = client, nowProvider = nowProvider) as T
            }
        }
    }
}
