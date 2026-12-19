package si.goat.mobile.ui.features.threads

import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.FleetMachine
import si.goat.mobile.core.ThreadSummary
import si.goat.mobile.core.ThreadsTerminalSummary

data class UndoArchiveState(
    val threadId: String,
    val title: String,
    val wasArchived: Boolean,
    val wasPinnedBeforeChange: Boolean = false,
)

/**
 * Threads tab presentation state matching RN `ThreadsTabHeader`, `ThreadListFilters`,
 * `ThreadsTerminalsView`, and `HomeScreen` empty/filtered states
 * (features/workspace/ThreadsTabHeader.tsx, features/home/ThreadListFilters.tsx,
 * features/workspace/ThreadsTerminalsView.tsx, features/home/home-empty-state.ts).
 */
data class ThreadsUiState(
    val connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
    val isOffline: Boolean = false,
    val isLoading: Boolean = false,
    val isLoadingConnections: Boolean = false,
    val hasLoadedShellSnapshot: Boolean = false,
    val isClientUnsupported: Boolean = false,
    val isSearchOpen: Boolean = false,
    val searchQuery: String = "",
    val isSearchPending: Boolean = false,
    val searchFailed: Boolean = false,
    val fleetMachines: List<FleetMachine> = emptyList(),
    val selectedMachineId: String? = null,
    val fleetPinnedIds: List<String> = emptyList(),
    val fleetRecentIds: List<String> = emptyList(),
    val fleetHubId: String? = null,
    val availableProjects: List<ThreadProjectOption> = emptyList(),
    val selectedProjectKey: String? = null,
    val terminalsSelected: Boolean = false,
    val runningTerminalsCount: Int? = null,
    val terminalRoster: List<ThreadsTerminalSummary> = emptyList(),
    val connectedTerminalMachines: List<FleetMachine> = emptyList(),
    val allThreads: List<ThreadSummary> = emptyList(),
    val flatThreads: List<ThreadSummary> = emptyList(),
    val hasMorePages: Boolean = false,
    val isLoadingMore: Boolean = false,
    val undoArchive: UndoArchiveState? = null,
    val feedbackMessage: String? = null,
    val hubFailoverActiveHubId: String? = null,
    val hubFailedOver: Boolean = false,
    val hubFailbackProbeId: String? = null,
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

    /** RN features/home/home-empty-state.ts input projection. */
    fun toCatalogEmptyInput(): ThreadsCatalogEmptyInput = toThreadsCatalogEmptyInput(
        connectionState = connectionState,
        isOffline = isOffline,
        isLoading = isLoading,
        hasConnections = fleetMachines.isNotEmpty(),
        hasLoadedShellSnapshot = hasLoadedShellSnapshot,
        isLoadingConnections = isLoadingConnections,
        isClientUnsupported = isClientUnsupported,
    )
}

internal fun projectThreads(
    threads: List<ThreadSummary>,
    query: String,
    selectedMachineId: String?,
    selectedProjectKey: String?,
    hostLabelsById: Map<String, String> = emptyMap(),
    messageMatchedThreadIds: Set<String>? = null,
): List<ThreadSummary> {
    val normalized = query.trim().lowercase()
    return threads
        .filter { thread ->
            if (thread.isArchived) return@filter false
            if (!threadMatchesMachine(thread, selectedMachineId, hostLabelsById)) return@filter false
            if (!threadMatchesProject(thread, selectedProjectKey)) return@filter false
            if (normalized.isEmpty()) return@filter true
            val localMatch = thread.title.lowercase().contains(normalized) ||
                thread.projectName.lowercase().contains(normalized) ||
                thread.environmentName.lowercase().contains(normalized) ||
                thread.lastMessagePreview.lowercase().contains(normalized)
            localMatch || (messageMatchedThreadIds != null && thread.id in messageMatchedThreadIds)
        }
        .sortedWith(
            compareByDescending<ThreadSummary> { it.isPinned }
                .thenByDescending { it.updatedEpochMs }
                .thenBy { it.title },
        )
}
