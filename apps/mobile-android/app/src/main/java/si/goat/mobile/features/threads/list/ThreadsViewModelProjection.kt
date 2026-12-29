package si.goat.mobile.features.threads.list

import si.goat.mobile.features.settings.SettingsProjectGrouping
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.transport.FleetSelectionState
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadPageCursor
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.storage.ThreadsShelfPreferences
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.transport.fleetMachines

/**
 * Reference-equality memoizer for [buildThreadProjectOptions] owned sequentially by the
 * `Dispatchers.Default` projection pipeline. Avoids re-scanning 1,000 threads on shelf toggles,
 * paging, search, or metadata changes when projects, threads, hosts, and machine scope are unchanged.
 */
internal class ThreadsProjectOptionsCache {
    private var cachedProjects: List<PaletteProject>? = null
    private var cachedThreads: List<ThreadSummary>? = null
    private var cachedHosts: List<HostConnectionSummary>? = null
    private var cachedMachineId: String? = null
    private var cachedOptions: List<ThreadProjectOption> = emptyList()
    private var cachedGrouping: ThreadProjectGrouping = ThreadProjectGrouping.Default

    fun groupingFor(mode: SettingsProjectGrouping, projects: List<PaletteProject>): ThreadProjectGrouping {
        val cached = cachedGrouping
        return if (cached.mode == mode && cached.projects === projects) cached else ThreadProjectGrouping(mode, projects)
    }

    fun getOrCompute(
        paletteProjects: List<PaletteProject>,
        threads: List<ThreadSummary>,
        hosts: List<HostConnectionSummary>,
        selectedMachineId: String?,
        grouping: ThreadProjectGrouping = ThreadProjectGrouping.Default,
    ): List<ThreadProjectOption> {
        if (
            cachedProjects === paletteProjects &&
            cachedThreads === threads &&
            cachedHosts === hosts &&
            cachedMachineId == selectedMachineId &&
            cachedGrouping === grouping
        ) {
            return cachedOptions
        }
        val computed = buildThreadProjectOptions(
            paletteProjects = paletteProjects,
            threads = threads,
            hosts = hosts,
            selectedMachineId = selectedMachineId,
            grouping = grouping,
        )
        cachedGrouping = grouping
        cachedProjects = paletteProjects
        cachedThreads = threads
        cachedHosts = hosts
        cachedMachineId = selectedMachineId
        cachedOptions = computed
        return computed
    }
}

/**
 * Projection-local tracker for Priority shelf holds and release versions.
 * Replaces mutating `local: MutableStateFlow` inside `combine`, eliminating duplicate projections
 * while preserving exact hold/release/re-entry semantics.
 */
internal class ThreadsPriorityHoldTracker {
    private var heldRoots: Map<String, Boolean> = emptyMap()
    private var consumedReleaseVersions: Map<String, Long> = emptyMap()

    fun activeHoldsFor(searching: Boolean): Map<String, Boolean> =
        if (searching) emptyMap() else heldRoots

    fun activeReleasesFor(releaseVersions: Map<String, Long>): Set<String> {
        if (releaseVersions.isEmpty()) return emptySet()
        val active = HashSet<String>(releaseVersions.size)
        for ((key, version) in releaseVersions) {
            val consumed = consumedReleaseVersions[key] ?: 0L
            if (version > consumed) {
                active.add(key)
            }
        }
        return active
    }

    fun observeAfterPartition(
        searching: Boolean,
        nextPriorityRoots: Map<String, Boolean>,
        releaseVersions: Map<String, Long>,
    ) {
        if (searching) return
        heldRoots = nextPriorityRoots
        if (releaseVersions.isEmpty()) {
            if (consumedReleaseVersions.isNotEmpty()) consumedReleaseVersions = emptyMap()
            return
        }
        val nextConsumed = HashMap<String, Long>(consumedReleaseVersions.size + releaseVersions.size)
        for ((key, version) in consumedReleaseVersions) {
            if (key in releaseVersions) {
                nextConsumed[key] = version
            }
        }
        for ((key, version) in releaseVersions) {
            if (key !in nextPriorityRoots) {
                val prev = nextConsumed[key] ?: 0L
                if (version > prev) {
                    nextConsumed[key] = version
                }
            }
        }
        consumedReleaseVersions = nextConsumed
    }
}

internal fun emptyThreadListV2PartitionResult(): ThreadListV2PartitionResult =
    ThreadListV2PartitionResult(
        entries = emptyList(),
        visibleThreads = emptyList(),
        priorityRootKeys = emptyMap(),
        priorityMarkAllPlan = PriorityReadPlan(),
        priorityClearReadPlan = PriorityReadPlan(),
        hiddenSettledCount = 0,
        settledTotalCount = 0,
        paging = ThreadListV2PagingState(),
    )

/**
 * Lightweight initial UI state built synchronously without running 1,000-thread partitioning or
 * [buildThreadProjectOptions] on the caller (Main) thread.
 */
internal fun initialThreadsUiState(
    workspace: WorkspaceSnapshot,
    filters: ThreadsFilterInputs,
    chrome: ThreadsChromeState,
    seamInputs: ThreadsListSeamInputs,
    hasPrioritySeam: Boolean,
    availableActionCalls: Set<ThreadListActionCall>,
): ThreadsUiState {
    val machines = workspace.fleetMachines()
    val selectedMachineId = filters.fleet.selectedMachineId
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
    return ThreadsUiState(
        connectionState = workspace.connectionState,
        isOffline = workspace.isOffline,
        isLoading = workspace.isLoading,
        awaitsThreads = workspace.awaitsThreads,
        isLoadingConnections = workspace.connectionState is CoreConnectionState.Unbound && workspace.isLoading,
        isProjectingInitial = workspace.threads.isNotEmpty(),
        hasLoadedShellSnapshot = hasLoadedSnapshot,
        isSearchOpen = chrome.isSearchOpen,
        searchQuery = chrome.searchQuery,
        isSearchPending = chrome.isSearchPending,
        searchFailed = false,
        fleetMachines = machines,
        selectedMachineId = selectedMachineId,
        fleetPinnedIds = filters.fleet.pinnedIds,
        fleetRecentIds = filters.fleet.recentIds,
        fleetHubId = filters.hubId,
        availableProjects = emptyList(),
        selectedProjectKey = filters.projectKey,
        terminalsSelected = filters.tabFilter == ThreadsTabFilter.TERMINALS,
        runningTerminalsCount = runningTerminalsCount,
        terminalRoster = scopedTerminals,
        connectedTerminalMachines = connectedMachines,
        allThreads = workspace.threads,
        flatThreads = emptyList(),
        listItems = emptyList(),
        paging = ThreadListV2PagingState(),
        hasMorePages = workspace.threadPagination.hasMore,
        isLoadingMore = false,
        isRefreshing = chrome.isRefreshing,
        shelfPreferencesLoaded = filters.shelves.preferencesLoaded,
        workingShelfExpanded = filters.shelves.workingShelfExpanded,
        snoozedShelfExpanded = filters.shelves.snoozedShelfExpanded,
        settledShelfExpanded = filters.shelves.settledShelfExpanded,
        threadOrder = filters.shelves.threadOrder,
        workingShelfEnabled = filters.settings.workingSection,
        showGoatBotThreads = filters.settings.showGoatBotThreads,
        hasPrioritySeam = hasPrioritySeam,
        availableActionCalls = availableActionCalls,
        metadataByThreadId = seamInputs.metadata,
        rowActions = seamInputs.rowActions,
        shellSummaryCounts = seamInputs.seam.shellSummaryCounts,
        feedbackMessage = chrome.feedbackMessage,
        unsentDraftCount = seamInputs.drafts.size,
    )
}

internal fun computeThreadsHeavyProjection(
    workspace: ThreadsWorkspaceProjectionSlice,
    filters: ThreadsPartitionFilterInputs,
    localState: ThreadsPartitionLocalState,
    seamInputs: ThreadsPartitionSeamInputs,
    hasPrioritySeam: Boolean,
    availableActionCalls: Set<ThreadListActionCall>,
    nowEpochMs: Long,
    projectOptionsCache: ThreadsProjectOptionsCache,
    holdTracker: ThreadsPriorityHoldTracker,
    wireLaunchPageSources: List<LaunchPageSourceSnapshot> = emptyList(),
    liveWorkingGuard: ThreadsLiveWorkingGuard? = null,
    botsFoldHold: ThreadsBotsFoldHold = ThreadsBotsFoldHold(),
    projectSections: ProjectSectionsSource? = null,
    homeId: String? = null,
): ThreadsHeavyProjection {
    val (reconciledThreads, reconciledMetadata) = ThreadsLiveStatusReconciler.reconcileForProjection(
        threads = workspace.threads,
        metadata = seamInputs.metadata,
        workingGuard = liveWorkingGuard,
        nowEpochMs = nowEpochMs,
        isOffline = workspace.isOffline,
    )
    val effectiveWorkspace = if (reconciledThreads === workspace.threads) {
        workspace
    } else {
        workspace.copy(threads = reconciledThreads)
    }
    val hostLabelsById = effectiveWorkspace.hosts.associate { it.id to it.name }
    val onlineHostIds = buildSet {
        for (host in effectiveWorkspace.hosts) {
            if (host.isOnline) {
                add(host.id)
                addAll(host.nodeIds)
            }
        }
    }
    val offlineHostIds = buildSet {
        for (host in effectiveWorkspace.hosts) {
            if (!host.isOnline) {
                if (host.id !in onlineHostIds) add(host.id)
                for (nodeId in host.nodeIds) if (nodeId !in onlineHostIds) add(nodeId)
            }
        }
    }
    val selectedMachineId = filters.selectedMachineId
    val grouping = projectOptionsCache.groupingFor(filters.groupingMode, seamInputs.projects)
    val projectKey = filters.projectKey?.takeIf(grouping::fits)
    val projectOptions = projectOptionsCache.getOrCompute(
        paletteProjects = seamInputs.projects,
        // The host's own list: it stays the same object while nothing changed, which the cache relies on.
        threads = workspace.threads,
        hosts = effectiveWorkspace.hosts,
        selectedMachineId = selectedMachineId,
        grouping = grouping,
    )
    val effectiveProjectKey = projectKey?.let(::normalizeProjectKey)?.takeIf { key ->
        projectOptions.any { it.key == key }
    }
    val isDisjointScope = selectedMachineId != null && projectKey != null && effectiveProjectKey == null
    val hasMoreFromHost = localState.indexHasMore ?: effectiveWorkspace.threadPagination.hasMore
    val unloadedMoreCount = when {
        localState.indexHasMore != null -> localState.indexHiddenCount
        effectiveWorkspace.threadPagination.hasMore -> 1
        else -> 0
    }
    val searching = localState.debouncedSearchQuery.trim().isNotEmpty()
    val launchPages = deriveLaunchPagesIndex(effectiveWorkspace.threads, reconciledMetadata, wireLaunchPageSources)
    val partition = buildThreadListV2Partition(
        ThreadListV2Input(
            threads = effectiveWorkspace.threads,
            projectGrouping = grouping,
            metadataByThreadId = reconciledMetadata,
            pendingDrafts = seamInputs.drafts,
            selectedMachineId = selectedMachineId,
            selectedProjectKey = effectiveProjectKey,
            hostLabelsById = hostLabelsById,
            hostCount = effectiveWorkspace.hosts.size,
            onlineHostIds = onlineHostIds,
            offlineHostIds = offlineHostIds,
            hasHostCatalog = true,
            searchQuery = localState.debouncedSearchQuery,
            messageMatchesByThreadId = localState.searchMatchesByThreadId,
            nowEpochMs = nowEpochMs,
            shelfPreferencesLoaded = filters.shelves.preferencesLoaded,
            workingShelfEnabled = filters.settings.workingSection,
            showGoatBotThreads = filters.settings.showGoatBotThreads,
            workingShelfExpanded = filters.shelves.workingShelfExpanded,
            snoozedShelfExpanded = filters.shelves.snoozedShelfExpanded,
            settledShelfExpanded = filters.shelves.settledShelfExpanded,
            threadOrder = filters.shelves.threadOrder,
            settledLimit = localState.settledLimit,
            launched = seamInputs.launched,
            priorityHolds = holdTracker.activeHoldsFor(searching),
            priorityReleases = holdTracker.activeReleasesFor(localState.priorityReleaseVersions),
            hasPrioritySeam = hasPrioritySeam,
            unloadedMoreCount = unloadedMoreCount,
            hasUnloadedMorePages = hasMoreFromHost,
            isLoadingMore = localState.isLoadingMore,
            isLoadMoreFailed = localState.isLoadMoreFailed,
            isSearchPending = false,
            isSearchFailed = localState.searchFailed,
            searchHasMore = localState.searchHasMore,
            searchHiddenCount = localState.searchHiddenCount,
            isDisjointScope = isDisjointScope,
            bots = effectiveWorkspace.bots,
            botsFoldExpanded = localState.botsFoldExpanded,
            heldBotThreadIds = botsFoldHold.observe(effectiveWorkspace.threads, reconciledMetadata, nowEpochMs),
            launchPages = launchPages,
            fill = seamInputs.fill,
            projectView = projectSections?.takeIf { filters.shelves.byProject }?.let { 
                ProjectViewInput(it, filters.shelves.closedProjects, localState.projectLimits, homeId ?: effectiveWorkspace.hosts.firstOrNull()?.id)
            },
        ),
    )
    holdTracker.observeAfterPartition(
        searching = searching,
        nextPriorityRoots = partition.priorityRootKeys,
        releaseVersions = localState.priorityReleaseVersions,
    )
    val fleetMachines = effectiveWorkspace.hosts.map { host ->
        si.goat.mobile.core.transport.FleetMachine(
            id = host.id,
            label = host.name,
            status = host.fleetStatus ?: if (host.isOnline) {
                si.goat.mobile.core.transport.FleetStatus.ONLINE
            } else {
                si.goat.mobile.core.transport.FleetStatus.OFFLINE
            },
            waitingCount = host.waitingCount,
            runningCount = host.runningCount,
            displayUrl = host.endpointSummary,
        )
    }
    return ThreadsHeavyProjection(
        workspace = effectiveWorkspace,
        fleetMachines = fleetMachines,
        selectedMachineId = selectedMachineId,
        selectedProjectKey = projectKey,
        shelves = filters.shelves,
        settings = filters.settings,
        projectGrouping = grouping,
        availableProjects = projectOptions,
        metadataByThreadId = reconciledMetadata,
        partition = partition,
        hasMorePages = hasMoreFromHost,
        isLoadingMore = localState.isLoadingMore,
        searchFailed = localState.searchFailed,
        searchUnavailableHosts = localState.searchUnavailableHosts,
        hasPrioritySeam = hasPrioritySeam,
        availableActionCalls = availableActionCalls,
    )
}

internal fun combineHeavyProjectionWithChrome(
    heavy: ThreadsHeavyProjection,
    chrome: ThreadsChromeState,
    fleet: FleetSelectionState,
    tabFilter: ThreadsTabFilter,
    hubId: String?,
    terminals: List<ThreadsTerminalSummary>?,
    shellSummaryCounts: Map<String, ThreadsShellMachineCounts>,
    rowActions: ThreadsRowActionsUiState,
): ThreadsUiState {
    val ws = heavy.workspace
    val machines = heavy.fleetMachines
    val selectedMachineId = heavy.selectedMachineId
    val connectedMachines = connectedMachinesForTerminals(machines, selectedMachineId)
    val connectedIds = connectedMachines.mapTo(HashSet()) { it.id }
    val scopedTerminals = terminals.orEmpty().filter { terminal ->
        terminal.environmentId in connectedIds &&
            terminalMatchesMachine(selectedMachineId, terminal.environmentId, terminal.threadId)
    }
    val runningTerminalsCount = terminals?.let {
        countRunningTerminals(scopedTerminals.map { t -> t.status })
    }
    val hasLoadedSnapshot = ws.connectionState is CoreConnectionState.Connected &&
        !ws.isLoading &&
        !ws.isOffline
    val paging = if (heavy.partition.paging.isSearchScope && chrome.isSearchPending) {
        heavy.partition.paging.copy(isLoading = true, canLoadMore = true)
    } else {
        heavy.partition.paging
    }
    return ThreadsUiState(
        connectionState = ws.connectionState,
        isOffline = ws.isOffline,
        isLoading = ws.isLoading,
        awaitsThreads = ws.awaitsThreads,
        isLoadingConnections = ws.connectionState is CoreConnectionState.Unbound && ws.isLoading,
        isProjectingInitial = false,
        hasLoadedShellSnapshot = hasLoadedSnapshot,
        isSearchOpen = chrome.isSearchOpen,
        searchQuery = chrome.searchQuery,
        isSearchPending = chrome.isSearchPending,
        searchFailed = heavy.searchFailed,
        searchUnavailableHosts = heavy.searchUnavailableHosts,
        fleetMachines = machines,
        selectedMachineId = selectedMachineId,
        fleetPinnedIds = fleet.pinnedIds,
        fleetRecentIds = fleet.recentIds,
        fleetHubId = hubId,
        availableProjects = heavy.availableProjects,
        selectedProjectKey = heavy.selectedProjectKey,
        projectGrouping = heavy.projectGrouping,
        terminalsSelected = tabFilter == ThreadsTabFilter.TERMINALS,
        runningTerminalsCount = runningTerminalsCount,
        terminalRoster = scopedTerminals,
        connectedTerminalMachines = connectedMachines,
        allThreads = ws.threads,
        flatThreads = heavy.partition.visibleThreads,
        listItems = heavy.partition.entries,
        paging = paging,
        hasMorePages = heavy.hasMorePages,
        isLoadingMore = heavy.isLoadingMore,
        isRefreshing = chrome.isRefreshing,
        shelfPreferencesLoaded = heavy.shelves.preferencesLoaded,
        workingShelfExpanded = heavy.shelves.workingShelfExpanded,
        snoozedShelfExpanded = heavy.shelves.snoozedShelfExpanded,
        settledShelfExpanded = heavy.shelves.settledShelfExpanded,
        threadOrder = heavy.shelves.threadOrder,
        byProject = heavy.shelves.byProject,
        workingShelfEnabled = heavy.settings.workingSection,
        showGoatBotThreads = heavy.settings.showGoatBotThreads,
        hasPrioritySeam = heavy.hasPrioritySeam,
        availableActionCalls = heavy.availableActionCalls,
        metadataByThreadId = heavy.metadataByThreadId,
        rowActions = rowActions,
        shellSummaryCounts = shellSummaryCounts,
        feedbackMessage = chrome.feedbackMessage,
        unsentDraftCount = heavy.partition.unsentDraftCount,
    )
}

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
    val effectiveProjectKey = filters.projectKey?.let(::normalizeProjectKey)?.takeIf { key ->
        projectOptions.any { it.key == key }
    }
    val isDisjointScope = selectedMachineId != null && filters.projectKey != null && effectiveProjectKey == null
    val hasMoreFromHost = localState.indexHasMore ?: workspace.threadPagination.hasMore
    val unloadedMoreCount = when {
        localState.indexHasMore != null -> localState.indexHiddenCount
        workspace.threadPagination.hasMore -> 1
        else -> 0
    }
    val effectiveQuery = localState.debouncedSearchQuery
    val (reconciledThreads, reconciledMetadata) = ThreadsLiveStatusReconciler.reconcileForProjection(
        threads = workspace.threads,
        metadata = seamInputs.metadata,
        nowEpochMs = nowEpochMs,
        isOffline = workspace.isOffline,
    )
    val launchPages = deriveLaunchPagesIndex(reconciledThreads, reconciledMetadata)
    val partition = buildThreadListV2Partition(
        ThreadListV2Input(
            threads = reconciledThreads,
            metadataByThreadId = reconciledMetadata,
            pendingDrafts = seamInputs.drafts,
            selectedMachineId = selectedMachineId,
            selectedProjectKey = effectiveProjectKey,
            hostLabelsById = hostLabelsById,
            hostCount = workspace.hosts.size,
            searchQuery = effectiveQuery,
            messageMatchesByThreadId = localState.searchMatchesByThreadId,
            nowEpochMs = nowEpochMs,
            shelfPreferencesLoaded = filters.shelves.preferencesLoaded,
            workingShelfEnabled = filters.settings.workingSection,
            showGoatBotThreads = filters.settings.showGoatBotThreads,
            workingShelfExpanded = filters.shelves.workingShelfExpanded,
            snoozedShelfExpanded = filters.shelves.snoozedShelfExpanded,
            settledShelfExpanded = filters.shelves.settledShelfExpanded,
            threadOrder = filters.shelves.threadOrder,
            settledLimit = localState.settledLimit,
            priorityHolds = if (effectiveQuery.trim().isEmpty()) localState.priorityHolds else emptyMap(),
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
            bots = workspace.bots,
            botsFoldExpanded = localState.botsFoldExpanded,
            launchPages = launchPages,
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
        awaitsThreads = workspace.awaitsThreads,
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
        allThreads = reconciledThreads,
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
        threadOrder = filters.shelves.threadOrder,
        workingShelfEnabled = filters.settings.workingSection,
        showGoatBotThreads = filters.settings.showGoatBotThreads,
        hasPrioritySeam = hasPrioritySeam,
        availableActionCalls = availableActionCalls,
        metadataByThreadId = reconciledMetadata,
        rowActions = seamInputs.rowActions,
        shellSummaryCounts = seamInputs.seam.shellSummaryCounts,
        feedbackMessage = localState.feedbackMessage,
        unsentDraftCount = partition.unsentDraftCount,
    )
    return ThreadsUiProjection(uiState = uiState, partition = partition)
}
