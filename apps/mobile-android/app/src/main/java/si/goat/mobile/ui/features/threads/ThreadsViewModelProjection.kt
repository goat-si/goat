package si.goat.mobile.ui.features.threads

import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.FleetSelectionState
import si.goat.mobile.core.PaletteProject
import si.goat.mobile.core.PendingThreadDraft
import si.goat.mobile.core.ThreadListActionCall
import si.goat.mobile.core.ThreadListItemMetadata
import si.goat.mobile.core.ThreadMessageSearchMatch
import si.goat.mobile.core.ThreadsShelfPreferences
import si.goat.mobile.core.ThreadsShellMachineCounts
import si.goat.mobile.core.ThreadsTerminalSummary
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.core.fleetMachines

internal data class ThreadsLocalState(
    val isSearchOpen: Boolean = false,
    val searchQuery: String = "",
    val isSearchPending: Boolean = false,
    val searchFailed: Boolean = false,
    val searchHasMore: Boolean = false,
    val searchHiddenCount: Int = 0,
    val searchMatchesByThreadId: Map<String, ThreadMessageSearchMatch> = emptyMap(),
    val settledLimit: Int = THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
    val launchGroupLimits: Map<String, Int> = emptyMap(),
    val priorityHolds: Map<String, Boolean> = emptyMap(),
    val priorityReleases: Set<String> = emptySet(),
    val isLoadingMore: Boolean = false,
    val isLoadMoreFailed: Boolean = false,
    val indexHasMore: Boolean? = null,
    val indexHiddenCount: Int = 0,
    val isRefreshing: Boolean = false,
    val feedbackMessage: String? = null,
)

internal data class ThreadsSeamSnapshot(
    val projects: List<PaletteProject> = emptyList(),
    val terminals: List<ThreadsTerminalSummary>? = null,
    val shellSummaryCounts: Map<String, ThreadsShellMachineCounts> = emptyMap(),
)

internal data class ThreadsFilterInputs(
    val fleet: FleetSelectionState,
    val projectKey: String?,
    val tabFilter: ThreadsTabFilter,
    val hubId: String?,
    val shelves: ThreadsShelfPreferences,
)

internal data class ThreadsListSeamInputs(
    val metadata: Map<String, ThreadListItemMetadata>,
    val drafts: List<PendingThreadDraft>,
    val seam: ThreadsSeamSnapshot,
    val rowActions: ThreadsRowActionsUiState = ThreadsRowActionsUiState(),
)

internal data class ThreadsUiProjection(
    val uiState: ThreadsUiState,
    val partition: ThreadListV2PartitionResult,
)

internal fun projectThreadsUiState(
    workspace: WorkspaceSnapshot,
    filters: ThreadsFilterInputs,
    localState: ThreadsLocalState,
    seamInputs: ThreadsListSeamInputs,
    hasPrioritySeam: Boolean,
    availableActionCalls: Set<ThreadListActionCall> = emptySet(),
    nowEpochMs: Long,
): ThreadsUiProjection {
    val machines = workspace.fleetMachines()
    val hostLabelsById = workspace.hosts.associate { it.id to it.name }
    val selectedMachineId = filters.fleet.selectedMachineId
    val projectOptions = buildThreadProjectOptions(
        paletteProjects = seamInputs.seam.projects,
        threads = workspace.threads,
        hosts = workspace.hosts,
        selectedMachineId = selectedMachineId,
    )
    val effectiveProjectKey = filters.projectKey?.takeIf { key ->
        projectOptions.any { it.key == normalizeProjectKey(key) }
    }
    val isDisjointScope = selectedMachineId != null && filters.projectKey != null && effectiveProjectKey == null
    val hasMoreFromHost = localState.indexHasMore ?: workspace.threadPagination.hasMore
    val unloadedMoreCount = when {
        localState.indexHasMore != null -> localState.indexHiddenCount
        workspace.threadPagination.hasMore -> 1
        else -> 0
    }
    val partition = buildThreadListV2Partition(
        ThreadListV2Input(
            threads = workspace.threads,
            metadataByThreadId = seamInputs.metadata,
            pendingDrafts = seamInputs.drafts,
            selectedMachineId = selectedMachineId,
            selectedProjectKey = effectiveProjectKey,
            hostLabelsById = hostLabelsById,
            hostCount = workspace.hosts.size,
            searchQuery = localState.searchQuery,
            messageMatchesByThreadId = localState.searchMatchesByThreadId,
            nowEpochMs = nowEpochMs,
            shelfPreferencesLoaded = filters.shelves.preferencesLoaded,
            workingShelfEnabled = filters.shelves.workingShelfEnabled,
            workingShelfExpanded = filters.shelves.workingShelfExpanded,
            snoozedShelfExpanded = filters.shelves.snoozedShelfExpanded,
            settledShelfExpanded = filters.shelves.settledShelfExpanded,
            settledLimit = localState.settledLimit,
            launchGroupsExpanded = filters.shelves.launchGroupsExpanded,
            launchGroupLimits = localState.launchGroupLimits,
            priorityHolds = if (localState.searchQuery.trim().isEmpty()) localState.priorityHolds else emptyMap(),
            priorityReleases = localState.priorityReleases,
            hasPrioritySeam = hasPrioritySeam,
            unloadedMoreCount = unloadedMoreCount,
            hasUnloadedMorePages = hasMoreFromHost,
            isLoadingMore = localState.isLoadingMore,
            isLoadMoreFailed = localState.isLoadMoreFailed,
            isSearchPending = localState.isSearchPending,
            isSearchFailed = localState.searchFailed,
            searchHasMore = localState.searchHasMore,
            searchHiddenCount = localState.searchHiddenCount,
            isDisjointScope = isDisjointScope,
        ),
    )

    val connectedMachines = connectedMachinesForTerminals(machines, selectedMachineId)
    val connectedIds = connectedMachines.mapTo(HashSet()) { it.id }
    val scopedTerminals = seamInputs.seam.terminals.orEmpty().filter { terminal ->
        terminal.environmentId in connectedIds &&
            terminalMatchesMachine(selectedMachineId, terminal.environmentId, terminal.threadId)
    }
    val runningTerminalsCount = seamInputs.seam.terminals?.let {
        countRunningTerminals(scopedTerminals.map { t -> t.status })
    }
    val hasLoadedSnapshot = workspace.connectionState is CoreConnectionState.Connected &&
        !workspace.isLoading &&
        !workspace.isOffline
    val uiState = ThreadsUiState(
        connectionState = workspace.connectionState,
        isOffline = workspace.isOffline,
        isLoading = workspace.isLoading,
        isLoadingConnections = workspace.connectionState is CoreConnectionState.Unbound && workspace.isLoading,
        hasLoadedShellSnapshot = hasLoadedSnapshot,
        isSearchOpen = localState.isSearchOpen,
        searchQuery = localState.searchQuery,
        isSearchPending = localState.isSearchPending,
        searchFailed = localState.searchFailed,
        fleetMachines = machines,
        selectedMachineId = selectedMachineId,
        fleetPinnedIds = filters.fleet.pinnedIds,
        fleetRecentIds = filters.fleet.recentIds,
        fleetHubId = filters.hubId,
        availableProjects = projectOptions,
        selectedProjectKey = filters.projectKey,
        terminalsSelected = filters.tabFilter == ThreadsTabFilter.TERMINALS,
        runningTerminalsCount = runningTerminalsCount,
        terminalRoster = scopedTerminals,
        connectedTerminalMachines = connectedMachines,
        allThreads = workspace.threads,
        flatThreads = partition.visibleThreads,
        listItems = partition.entries,
        paging = partition.paging,
        hasMorePages = hasMoreFromHost,
        isLoadingMore = localState.isLoadingMore,
        isRefreshing = localState.isRefreshing,
        shelfPreferencesLoaded = filters.shelves.preferencesLoaded,
        workingShelfExpanded = filters.shelves.workingShelfExpanded,
        snoozedShelfExpanded = filters.shelves.snoozedShelfExpanded,
        settledShelfExpanded = filters.shelves.settledShelfExpanded,
        workingShelfEnabled = filters.shelves.workingShelfEnabled,
        hasPrioritySeam = hasPrioritySeam,
        availableActionCalls = availableActionCalls,
        metadataByThreadId = seamInputs.metadata,
        rowActions = seamInputs.rowActions,
        shellSummaryCounts = seamInputs.seam.shellSummaryCounts,
        feedbackMessage = localState.feedbackMessage,
    )
    return ThreadsUiProjection(uiState = uiState, partition = partition)
}
