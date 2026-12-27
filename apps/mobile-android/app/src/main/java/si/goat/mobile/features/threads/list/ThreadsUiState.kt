package si.goat.mobile.features.threads.list

import si.goat.mobile.core.ffi.RustThreadOrder
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import si.goat.mobile.features.threads.ThreadsTerminalSummary

/**
 * Threads tab presentation state matching RN `ThreadsTabHeader`, `ThreadListFilters`,
 * `ThreadsTerminalsView`, `useThreadListV2`, `usePagedThreadList`, and `HomeScreen`
 * (`features/workspace/ThreadsTabHeader.tsx`, `features/home/ThreadListFilters.tsx`,
 * `features/threads/useThreadListV2.ts`, `usePagedThreadList.ts`, `features/home/HomeScreen.tsx`).
 */
data class ThreadsUiState(
    val connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
    val isOffline: Boolean = false,
    val isLoading: Boolean = false,
    val isLoadingConnections: Boolean = false,
    /** The list of a connected computer is still on its way. */
    val awaitsThreads: Boolean = false,
    val isProjectingInitial: Boolean = false,
    val hasLoadedShellSnapshot: Boolean = false,
    val isClientUnsupported: Boolean = false,
    /** Which side is the older one while [isClientUnsupported]: the computer, or else this app. */
    val isHostOutdated: Boolean = false,
    val isSearchOpen: Boolean = false,
    val searchQuery: String = "",
    val isSearchPending: Boolean = false,
    val searchFailed: Boolean = false,
    /** Names of the machines that did not answer the search, so its results may be incomplete. */
    val searchUnavailableHosts: List<String> = emptyList(),
    val fleetMachines: List<FleetMachine> = emptyList(),
    val selectedMachineId: String? = null,
    val fleetPinnedIds: List<String> = emptyList(),
    val fleetRecentIds: List<String> = emptyList(),
    val fleetHubId: String? = null,
    val availableProjects: List<ThreadProjectOption> = emptyList(),
    val selectedProjectKey: String? = null,
    val projectGrouping: ThreadProjectGrouping = ThreadProjectGrouping.Default,
    val terminalsSelected: Boolean = false,
    val runningTerminalsCount: Int? = null,
    val terminalRoster: List<ThreadsTerminalSummary> = emptyList(),
    val connectedTerminalMachines: List<FleetMachine> = emptyList(),
    val allThreads: List<ThreadSummary> = emptyList(),
    val flatThreads: List<ThreadSummary> = emptyList(),
    val listItems: List<ThreadListV2Entry> = emptyList(),
    val paging: ThreadListV2PagingState = ThreadListV2PagingState(),
    val hasMorePages: Boolean = false,
    val isLoadingMore: Boolean = false,
    val isRefreshing: Boolean = false,
    val shelfPreferencesLoaded: Boolean = true,
    val workingShelfExpanded: Boolean = false,
    val snoozedShelfExpanded: Boolean = false,
    val settledShelfExpanded: Boolean = false,
    val threadOrder: RustThreadOrder = RustThreadOrder.LAST_ACTIVITY,
    /** The list shows the threads by project. */
    val byProject: Boolean = false,
    val workingShelfEnabled: Boolean = true,
    val showGoatBotThreads: Boolean = false,
    val hasPrioritySeam: Boolean = false,
    val availableActionCalls: Set<ThreadListActionCall> = emptySet(),
    val metadataByThreadId: Map<String, ThreadListItemMetadata> = emptyMap(),
    val rowActions: ThreadsRowActionsUiState = ThreadsRowActionsUiState(),
    val shellSummaryCounts: Map<String, ThreadsShellMachineCounts> = emptyMap(),
    val feedbackMessage: String? = null,
    val hubFailoverActiveHubId: String? = null,
    val hubFailedOver: Boolean = false,
    val hubFailbackProbeId: String? = null,
    val unsentDraftCount: Int = 0,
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
        isLoading = isLoading || awaitsThreads,
        hasConnections = fleetMachines.isNotEmpty(),
        hasLoadedShellSnapshot = hasLoadedShellSnapshot,
        isLoadingConnections = isLoadingConnections,
        isClientUnsupported = isClientUnsupported,
    )
}
