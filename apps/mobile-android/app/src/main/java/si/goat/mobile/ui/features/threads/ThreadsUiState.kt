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

data class ThreadsEmptyPresentation(
    val headline: String,
    val detail: String,
    val isLoading: Boolean = false,
    val isError: Boolean = false,
    val showRetry: Boolean = false,
    val showPairing: Boolean = false,
    val retryIsPrimary: Boolean = false,
)

data class ThreadsConnectionBanner(
    val message: String,
    val isDanger: Boolean,
    val isWarning: Boolean,
    val actionLabel: String = "Retry",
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

/**
 * Surfaces an inline cached-data warning + `"Retry"` action whenever Threads still holds cached
 * items while the underlying connection is `Error`, `AuthExpired`, `Disconnected`, or
 * `Reconnecting` (C-Gate R1 P1).
 */
internal fun resolveThreadsConnectionBanner(
    connectionState: CoreConnectionState,
): ThreadsConnectionBanner? = when (connectionState) {
    is CoreConnectionState.Error -> ThreadsConnectionBanner(
        message = "Connection interrupted · showing cached threads. ${connectionState.message}",
        isDanger = true,
        isWarning = false,
    )
    is CoreConnectionState.AuthExpired -> ThreadsConnectionBanner(
        message = "Session expired on ${connectionState.environmentName} · ${connectionState.message}",
        isDanger = true,
        isWarning = false,
    )
    CoreConnectionState.Disconnected -> ThreadsConnectionBanner(
        message = "Host disconnected · showing cached threads.",
        isDanger = false,
        isWarning = true,
    )
    is CoreConnectionState.Reconnecting -> ThreadsConnectionBanner(
        message = "Reconnecting to ${connectionState.targetLabel} (attempt ${connectionState.attempt})...",
        isDanger = false,
        isWarning = true,
    )
    is CoreConnectionState.Connected,
    is CoreConnectionState.Connecting,
    is CoreConnectionState.Unbound,
    -> null
}

/**
 * Pure presentation mapping for the empty/error Threads state (Audit-N1 P0-6).
 * Always surfaces `Error` / `AuthExpired` + `"Retry"` even when `isLoading == true`.
 */
internal fun resolveThreadsEmptyPresentation(
    connectionState: CoreConnectionState,
    isLoading: Boolean,
): ThreadsEmptyPresentation = when (connectionState) {
    is CoreConnectionState.Error -> ThreadsEmptyPresentation(
        headline = "Connection interrupted",
        detail = connectionState.message,
        isLoading = isLoading,
        isError = true,
        showRetry = true,
        showPairing = true,
        retryIsPrimary = true,
    )
    is CoreConnectionState.AuthExpired -> ThreadsEmptyPresentation(
        headline = "Session expired on ${connectionState.environmentName}",
        detail = connectionState.message,
        isLoading = isLoading,
        isError = true,
        showRetry = true,
        showPairing = true,
        retryIsPrimary = false,
    )
    is CoreConnectionState.Unbound -> if (isLoading) {
        ThreadsEmptyPresentation(
            headline = "Loading threads",
            detail = "Fetching recent conversations across paired environments.",
            isLoading = true,
        )
    } else {
        ThreadsEmptyPresentation(
            headline = "No host connected",
            detail = connectionState.reason,
            showPairing = true,
        )
    }
    CoreConnectionState.Disconnected -> ThreadsEmptyPresentation(
        headline = "Connect a host to view threads",
        detail = "Pair a desktop machine or sign in to resume recent conversations and queued runs.",
        isLoading = isLoading,
        showRetry = true,
        showPairing = true,
        retryIsPrimary = false,
    )
    is CoreConnectionState.Connecting -> ThreadsEmptyPresentation(
        headline = "Connecting to ${connectionState.targetLabel}",
        detail = "Fetching recent conversations across paired environments.",
        isLoading = true,
    )
    is CoreConnectionState.Reconnecting -> ThreadsEmptyPresentation(
        headline = "Reconnecting to ${connectionState.targetLabel}",
        detail = "Restoring connection to sync recent conversations.",
        isLoading = true,
        showRetry = true,
        retryIsPrimary = true,
    )
    is CoreConnectionState.Connected -> if (isLoading) {
        ThreadsEmptyPresentation(
            headline = "Loading threads",
            detail = "Fetching recent conversations across paired environments.",
            isLoading = true,
        )
    } else {
        ThreadsEmptyPresentation(
            headline = "No threads in ${connectionState.environmentName}",
            detail = "Start a new thread to run tasks and stream live output.",
            showPairing = true,
        )
    }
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
