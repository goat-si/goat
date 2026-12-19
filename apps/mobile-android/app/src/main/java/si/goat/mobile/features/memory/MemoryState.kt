package si.goat.mobile.features.memory

import java.util.Locale

/** Load lifecycle state for the Memory v2 browser surface. */
sealed interface MemoryLoadState {
    data object Idle : MemoryLoadState
    data object Loading : MemoryLoadState
    data object Loaded : MemoryLoadState
    data class Offline(val message: String) : MemoryLoadState
    data class Failed(val message: String) : MemoryLoadState
}

/** Top-level bucket tab separating `Shared` memory from `Bot` memory. */
enum class MemoryBucketTab(val displayTitle: String) {
    SHARED("Shared"),
    BOT("Bot"),
    ;

    val id: String get() = displayTitle
}

/** Floating Undo Toast descriptor tied to the most recently queued memory mutation. */
data class MemoryUndoToastState(
    val mutationId: String,
    val entryId: String,
    val message: String,
    val isDelete: Boolean,
) {
    val id: String get() = mutationId
}

/** Sheet editing state for queueing a revision-guarded memory edit. */
data class MemoryEditDraftState(
    val entryId: String,
    val expectedRevision: String,
    val bucket: MemoryBucket,
    val scope: MemoryScope,
    val title: String,
    val content: String,
    val tagsText: String,
    val validationError: String? = null,
    val isSubmitting: Boolean = false,
) {
    val id: String get() = entryId
}

/** Immutable UI state exposed by [MemoryViewModel]. */
data class MemoryUiState(
    val loadState: MemoryLoadState = MemoryLoadState.Idle,
    val isRefreshing: Boolean = false,
    val entries: List<MemoryEntry> = emptyList(),
    val selectedBucketTab: MemoryBucketTab = MemoryBucketTab.SHARED,
    val selectedBotId: String? = null,
    val searchState: MemorySearchState = MemorySearchState(bucketFilter = MemoryBucket.Shared),
    val pendingMutations: List<PendingMemoryMutation> = emptyList(),
    val conflictedMutations: List<PendingMemoryMutation> = emptyList(),
    val activeEditDraft: MemoryEditDraftState? = null,
    val undoToast: MemoryUndoToastState? = null,
    val actionErrorMessage: String? = null,
    val isFlushingQueue: Boolean = false,
    val pendingDeleteEntry: MemoryEntry? = null,
    val showFlushConfirmation: Boolean = false,
) {
    /** Sorted distinct bot IDs present across all bot-scoped memory entries. */
    val knownBotIds: List<String>
        get() = entries
            .mapNotNull { (it.bucket as? MemoryBucket.Bot)?.botId }
            .toSet()
            .sorted()

    /**
     * Deterministically filtered entries matching active bucket (`Shared` vs `Bot`), scope, kind, and query.
     * Ordered by `updatedAtMs` descending, then `entryId` ascending (mirrors Rust `MemoryStore::list_entries`).
     */
    val filteredEntries: List<MemoryEntry>
        get() {
            val query = searchState.query.trim().lowercase(Locale.ROOT)
            return entries
                .filter { entry ->
                    when (selectedBucketTab) {
                        MemoryBucketTab.SHARED -> {
                            if (entry.bucket !is MemoryBucket.Shared) return@filter false
                        }

                        MemoryBucketTab.BOT -> {
                            val botBucket = entry.bucket as? MemoryBucket.Bot ?: return@filter false
                            if (selectedBotId != null && botBucket.botId != selectedBotId) {
                                return@filter false
                            }
                        }
                    }

                    if (searchState.scope != MemoryScope.ALL && entry.scope != searchState.scope) {
                        return@filter false
                    }
                    val requiredKind = searchState.kindFilter
                    if (requiredKind != null && entry.kind != requiredKind) {
                        return@filter false
                    }
                    if (query.isEmpty()) return@filter true
                    entry.title.lowercase(Locale.ROOT).contains(query) ||
                        entry.content.lowercase(Locale.ROOT).contains(query) ||
                        entry.tags.any { tag -> tag.lowercase(Locale.ROOT).contains(query) }
                }
                .sortedWith(
                    compareByDescending<MemoryEntry> { it.updatedAtMs }
                        .thenBy { it.entryId },
                )
        }

    val isIncompleteScan: Boolean
        get() = searchState.incomplete

    /** Honest warning copy whenever `searchState.incomplete == true`. */
    val incompleteScanMessage: String
        get() {
            val reason = searchState.incompleteReason?.trim()
            if (!reason.isNullOrEmpty()) {
                return "$reason Empty results do not prove absence."
            }
            return "Memory search scan did not finish across all stores. Empty results do not prove absence."
        }

    /** Honest empty state heading: NEVER claims "No memory exists" while `incomplete == true`. */
    val emptyStateTitle: String
        get() = when {
            searchState.incomplete -> "Memory scan incomplete"
            hasActiveFilters -> "No matching memories"
            else -> "No memories in this bucket"
        }

    val emptyStateSubtitle: String
        get() = when {
            searchState.incomplete -> incompleteScanMessage
            hasActiveFilters -> "Adjust your search query, scope, or entry type filters."
            selectedBucketTab == MemoryBucketTab.SHARED ->
                "Shared facts, rules, and preferences will appear here once recorded."
            else ->
                "Bot-scoped facts and episodes will appear here once recorded."
        }

    val hasActiveFilters: Boolean
        get() = searchState.query.trim().isNotEmpty() ||
            searchState.scope != MemoryScope.ALL ||
            searchState.kindFilter != null ||
            (selectedBucketTab == MemoryBucketTab.BOT && selectedBotId != null)

    val pendingQueueCount: Int
        get() = pendingMutations.size

    fun pendingMutation(entryId: String): PendingMemoryMutation? =
        pendingMutations.lastOrNull { it.entryId == entryId }
            ?: conflictedMutations.lastOrNull { it.entryId == entryId }
}
