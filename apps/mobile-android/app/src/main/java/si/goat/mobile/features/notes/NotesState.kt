package si.goat.mobile.features.notes

import java.util.Locale

/** Load lifecycle state for the Notes & Artifacts catalog surface. */
sealed interface NotesLoadState {
    data object Idle : NotesLoadState
    data object Loading : NotesLoadState
    data object Loaded : NotesLoadState
    data class Offline(val message: String) : NotesLoadState
    data class Failed(val message: String) : NotesLoadState
}

/** Active mode inside the Markdown editor pane. */
enum class NoteEditorMode(val displayTitle: String) {
    WRITE("Write"),
    PREVIEW("Preview"),
    ;

    val id: String get() = displayTitle
}

/** Filter option across `All`, `Notes`, and `Artifacts`. */
enum class NoteKindFilterOption(val displayTitle: String) {
    ALL("All"),
    NOTES("Notes"),
    ARTIFACTS("Artifacts"),
    ;

    val id: String get() = displayTitle

    val itemKind: NoteItemKind?
        get() = when (this) {
            ALL -> null
            NOTES -> NoteItemKind.NOTE
            ARTIFACTS -> NoteItemKind.ARTIFACT
        }

    companion object {
        fun from(kind: NoteItemKind?): NoteKindFilterOption = when (kind) {
            null -> ALL
            NoteItemKind.NOTE -> NOTES
            NoteItemKind.ARTIFACT -> ARTIFACTS
        }
    }
}

/** Sheet/pane editing state for either creating a new note or editing an existing note draft. */
data class NotesEditorSheetState(
    val isNewNote: Boolean,
    val kind: NoteItemKind,
    val draft: NoteDraft,
    val mode: NoteEditorMode = NoteEditorMode.WRITE,
    val tagInput: String = "",
    val isSaving: Boolean = false,
    val validationError: String? = null,
) {
    val id: String
        get() = if (isNewNote) "new-${kind.rawValue}" else draft.noteId
}

/** Immutable UI state exposed by [NotesViewModel]. */
data class NotesUiState(
    val loadState: NotesLoadState = NotesLoadState.Idle,
    val isRefreshing: Boolean = false,
    val records: List<NoteRecord> = emptyList(),
    val filter: NoteFilter = NoteFilter(),
    val editorState: NotesEditorSheetState? = null,
    val activeConflict: NoteConflict? = null,
    val lastConflictOutcome: NoteConflictOutcome? = null,
    val bannerMessage: String? = null,
    val isResolvingConflict: Boolean = false,
    val deletingNoteId: String? = null,
    val pendingDeleteNote: NoteRecord? = null,
    val showDiscardDraftDialog: Boolean = false,
) {
    /**
     * Deterministic ordering matching Rust `NotesStore::filtered_notes`:
     * pinned first, then `updatedAtMs` descending, then `noteId` ascending.
     */
    val filteredNotes: List<NoteRecord>
        get() {
            val query = filter.query.trim().lowercase(Locale.ROOT)
            val requiredTags = NotesValidation.normalizeTagsLossy(filter.requiredTags)

            return records
                .filter { note ->
                    if (filter.pinnedOnly && !note.pinned) return@filter false
                    val requiredKind = filter.kind
                    if (requiredKind != null && note.kind != requiredKind) return@filter false
                    if (!requiredTags.all { required -> note.tags.contains(required) }) return@filter false
                    if (query.isEmpty()) return@filter true
                    note.title.lowercase(Locale.ROOT).contains(query) ||
                        note.body.lowercase(Locale.ROOT).contains(query) ||
                        note.tags.any { tag -> tag.lowercase(Locale.ROOT).contains(query) }
                }
                .sortedWith(
                    compareByDescending<NoteRecord> { it.pinned }
                        .thenByDescending { it.updatedAtMs }
                        .thenBy { it.noteId },
                )
        }

    /** All unique normalized tags across the catalog sorted ascending. */
    val allTags: List<String>
        get() = records.asSequence().flatMap { it.tags.asSequence() }.toSet().sorted()

    val hasActiveFilters: Boolean
        get() = filter.query.trim().isNotEmpty() ||
            filter.requiredTags.isNotEmpty() ||
            filter.kind != null ||
            filter.pinnedOnly

    val selectedKindOption: NoteKindFilterOption
        get() = NoteKindFilterOption.from(filter.kind)
}
