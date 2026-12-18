package si.goat.mobile.features.notes

import java.util.Locale
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/**
 * Presentation ViewModel for the Notes & Artifacts surface: deterministic search/tag/kind/pinned
 * filtering, markdown draft editing with preview toggle, `expected_version` conflict resolution,
 * and loading/empty/error/offline states.
 */
class NotesViewModel(
    private val client: NotesClient,
    private val nowProvider: () -> Long = { System.currentTimeMillis() },
) {
    private val _uiState = MutableStateFlow(NotesUiState())
    val uiState: StateFlow<NotesUiState> = _uiState.asStateFlow()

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

    // MARK: - Draft Editing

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
                editorState = NotesEditorSheetState(
                    isNewNote = false,
                    kind = record.kind,
                    draft = draft,
                    mode = NoteEditorMode.WRITE,
                ),
            )
        }
    }

    fun closeEditor() {
        _uiState.update { it.copy(editorState = null, activeConflict = null) }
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
            if (!editor.isNewNote) return@update state
            state.copy(editorState = editor.copy(kind = kind))
        }
    }

    fun setTagInput(input: String) {
        _uiState.update { state ->
            val editor = state.editorState ?: return@update state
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
        val current = _uiState.value.editorState ?: return false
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
        val current = _uiState.value.editorState ?: return
        val remaining = current.draft.tags.filterNot { it == tag }
        updateDraft(tags = remaining)
    }

    // MARK: - Save & Optimistic Concurrency Conflict Resolution

    suspend fun saveActiveDraft(): Boolean {
        val current = _uiState.value.editorState ?: return false
        if (current.isSaving) return false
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

                val currentMode = state.editorState?.mode
                val nextEditor = when (strategy) {
                    NoteConflictResolution.KEEP_LOCAL -> {
                        val updated = outcome.updatedRecord
                        if (updated != null && currentMode != null) {
                            editorStateForRecord(updated, mode = currentMode)
                        } else {
                            state.editorState
                        }
                    }

                    NoteConflictResolution.KEEP_REMOTE -> {
                        val remote = outcome.updatedRecord
                        if (remote != null && currentMode != null) {
                            editorStateForRecord(remote, mode = currentMode)
                        } else {
                            state.editorState
                        }
                    }

                    NoteConflictResolution.SAVE_AS_COPY -> {
                        val copy = outcome.createdCopy
                        if (copy != null && currentMode != null) {
                            editorStateForRecord(copy, mode = currentMode)
                        } else {
                            state.editorState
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

    suspend fun deleteNote(noteId: String): Boolean {
        return try {
            client.deleteNote(noteId = noteId)
            _uiState.update { state ->
                state.copy(
                    records = state.records.filterNot { it.noteId == noteId },
                    editorState = state.editorState?.takeUnless { it.draft.noteId == noteId },
                    activeConflict = state.activeConflict?.takeUnless { it.noteId == noteId },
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
                    editorState = state.editorState?.copy(validationError = error.errorDescription),
                )
            }
            false
        } catch (error: Exception) {
            _uiState.update { state ->
                state.copy(
                    editorState = state.editorState?.copy(
                        validationError = error.message ?: "Failed to delete note.",
                    ),
                )
            }
            false
        }
    }

    /** Applies an incoming remote note update and flags conflict immediately if a dirty draft diverged. */
    suspend fun receiveRemoteNote(record: NoteRecord) {
        val persisted = try {
            client.upsertRemoteNote(record)
        } catch (ce: CancellationException) {
            throw ce
        } catch (_: Exception) {
            record
        }
        _uiState.update { state ->
            state.copy(records = upsertRecord(state.records, persisted))
        }

        val current = _uiState.value.editorState ?: return
        if (current.isNewNote ||
            current.draft.noteId != persisted.noteId ||
            !current.draft.dirty ||
            persisted.version <= current.draft.baseVersion
        ) {
            return
        }

        val differs = current.draft.title != persisted.title ||
            current.draft.body != persisted.body ||
            current.draft.tags != persisted.tags
        if (differs) {
            try {
                client.saveNote(
                    noteId = persisted.noteId,
                    expectedVersion = current.draft.baseVersion,
                    title = current.draft.title,
                    body = current.draft.body,
                    tags = current.draft.tags,
                    nowMs = nowProvider(),
                )
            } catch (ce: CancellationException) {
                throw ce
            } catch (_: Exception) {
                // Expected RevisionConflict registers active conflict on client store.
            }
            _uiState.update { state ->
                state.copy(
                    activeConflict = NoteConflict(
                        noteId = persisted.noteId,
                        baseVersion = current.draft.baseVersion,
                        remoteVersion = persisted.version,
                        localTitle = current.draft.title,
                        localBody = current.draft.body,
                        localTags = current.draft.tags,
                        remoteTitle = persisted.title,
                        remoteBody = persisted.body,
                        remoteTags = persisted.tags,
                    ),
                )
            }
        }
    }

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
}
