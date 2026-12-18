package si.goat.mobile.ui.features.threads

import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.ThreadSummary

enum class ThreadGroupingMode(val label: String) {
    BY_PROJECT("Grouped"),
    FLAT("Flat"),
}

enum class ThreadStatusFilter(val label: String) {
    ACTIVE("Active"),
    RUNNING("Running"),
    NEEDS_ATTENTION("Needs you"),
    ARCHIVED("Archived"),
}

data class ThreadProjectGroup(
    val projectName: String,
    val threads: List<ThreadSummary>,
)

data class UndoArchiveState(
    val threadId: String,
    val title: String,
    val wasArchived: Boolean,
    val wasPinnedBeforeChange: Boolean = false,
)

data class ThreadsUiState(
    val connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
    val isLoading: Boolean = false,
    val searchQuery: String = "",
    val groupingMode: ThreadGroupingMode = ThreadGroupingMode.BY_PROJECT,
    val statusFilter: ThreadStatusFilter = ThreadStatusFilter.ACTIVE,
    val selectedMachine: String? = null,
    val ownedAgentsOnly: Boolean = false,
    val availableMachines: List<String> = emptyList(),
    val allThreads: List<ThreadSummary> = emptyList(),
    val flatThreads: List<ThreadSummary> = emptyList(),
    val projectGroups: List<ThreadProjectGroup> = emptyList(),
    val hasMorePages: Boolean = false,
    val isLoadingMore: Boolean = false,
    val undoArchive: UndoArchiveState? = null,
    val feedbackMessage: String? = null,
) {
    val hasActiveFilters: Boolean
        get() = searchQuery.isNotBlank() ||
            selectedMachine != null ||
            ownedAgentsOnly ||
            statusFilter != ThreadStatusFilter.ACTIVE
}

internal fun projectThreads(
    threads: List<ThreadSummary>,
    query: String,
    statusFilter: ThreadStatusFilter,
    selectedMachine: String?,
    ownedAgentsOnly: Boolean,
): List<ThreadSummary> {
    val normalized = query.trim().lowercase()
    return threads
        .filter { thread ->
            val matchesStatus = when (statusFilter) {
                ThreadStatusFilter.ACTIVE -> !thread.isArchived
                ThreadStatusFilter.RUNNING -> !thread.isArchived && thread.isRunning
                ThreadStatusFilter.NEEDS_ATTENTION -> !thread.isArchived && thread.needsAttention
                ThreadStatusFilter.ARCHIVED -> thread.isArchived
            }
            if (!matchesStatus) return@filter false
            if (selectedMachine != null && thread.environmentName != selectedMachine) return@filter false
            if (ownedAgentsOnly && !thread.isOwnedByMe) return@filter false
            if (normalized.isEmpty()) return@filter true
            thread.title.lowercase().contains(normalized) ||
                thread.projectName.lowercase().contains(normalized) ||
                thread.environmentName.lowercase().contains(normalized) ||
                thread.lastMessagePreview.lowercase().contains(normalized)
        }
        .sortedWith(
            compareByDescending<ThreadSummary> { it.isPinned }
                .thenByDescending { it.updatedEpochMs }
                .thenBy { it.title },
        )
}

internal fun groupThreadsByProject(threads: List<ThreadSummary>): List<ThreadProjectGroup> =
    threads
        .groupBy { it.projectName.ifBlank { "Workspace" } }
        .entries
        .sortedWith(
            compareByDescending<Map.Entry<String, List<ThreadSummary>>> { entry ->
                entry.value.any { it.isPinned }
            }.thenByDescending { entry ->
                entry.value.maxOfOrNull { it.updatedEpochMs } ?: 0L
            }.thenBy { it.key },
        )
        .map { (project, items) -> ThreadProjectGroup(projectName = project, threads = items) }
