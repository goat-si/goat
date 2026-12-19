package si.goat.mobile.ui.features.threads

import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.FleetMachine
import si.goat.mobile.core.ThreadSummary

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

/**
 * Threads tab presentation state matching RN `ThreadsTabHeader` and `ThreadListFilters`
 * (features/workspace/ThreadsTabHeader.tsx, features/home/ThreadListFilters.tsx).
 */
data class ThreadsUiState(
    val connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
    val isOffline: Boolean = false,
    val isLoading: Boolean = false,
    val isSearchOpen: Boolean = false,
    val searchQuery: String = "",
    val fleetMachines: List<FleetMachine> = emptyList(),
    val selectedMachineId: String? = null,
    val fleetPinnedIds: List<String> = emptyList(),
    val fleetRecentIds: List<String> = emptyList(),
    val fleetHubId: String? = null,
    val availableProjects: List<ThreadProjectOption> = emptyList(),
    val selectedProjectKey: String? = null,
    val terminalsSelected: Boolean = false,
    val runningTerminalsCount: Int? = null,
    val allThreads: List<ThreadSummary> = emptyList(),
    val flatThreads: List<ThreadSummary> = emptyList(),
    val hasMorePages: Boolean = false,
    val isLoadingMore: Boolean = false,
    val undoArchive: UndoArchiveState? = null,
    val feedbackMessage: String? = null,
) {
    val selectedMachineLabel: String?
        get() = fleetMachines.find { it.id == selectedMachineId }?.label

    val selectedProject: ThreadProjectOption?
        get() = selectedProjectKey?.let { key ->
            availableProjects.find { it.key == normalizeProjectKey(key) }
        }

    /** RN HomeScreen.tsx:261: hide Terminals chip while searching unless already selected. */
    val showsTerminalsChip: Boolean
        get() = !(isSearchOpen && !terminalsSelected)

    /** RN ThreadListFilters.tsx:344: hide project control while Terminals is selected. */
    val showsProjectsControl: Boolean
        get() = !terminalsSelected

    /** RN ThreadListFilters.tsx:443: Reset shows only when a machine or visible project is selected. */
    val showsResetFilters: Boolean
        get() = showThreadFilterReset(
            machine = selectedMachineId,
            project = selectedProjectKey,
            terminalsSelected = terminalsSelected,
        )

    val hasActiveFilters: Boolean
        get() = searchQuery.isNotBlank() || selectedMachineId != null || selectedProjectKey != null
}

/**
 * Surfaces an inline cached-data warning + `"Retry"` action whenever Threads still holds cached
 * items while the underlying connection is `Error`, `AuthExpired`, `Disconnected`, or
 * `Reconnecting`. Replaced by RN empty states in the next task.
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
 * Presentation mapping for the empty/error Threads state. Replaced by RN home-empty-state in the next task.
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
    selectedMachineId: String?,
    selectedProjectKey: String?,
    hostLabelsById: Map<String, String> = emptyMap(),
): List<ThreadSummary> {
    val normalized = query.trim().lowercase()
    return threads
        .filter { thread ->
            if (thread.isArchived) return@filter false
            if (!threadMatchesMachine(thread, selectedMachineId, hostLabelsById)) return@filter false
            if (!threadMatchesProject(thread, selectedProjectKey)) return@filter false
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
