package si.goat.mobile.ui.features.threads

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.FleetHubClient
import si.goat.mobile.core.FleetSelectionState
import si.goat.mobile.core.FleetSelectionStore
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.InMemoryFleetKeyValueStore
import si.goat.mobile.core.PaletteProject
import si.goat.mobile.core.ThreadSummary
import si.goat.mobile.core.ThreadsFilterStore
import si.goat.mobile.core.ThreadsTerminalClient
import si.goat.mobile.core.ThreadsTerminalSummary
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.core.fleetMachines

class ThreadsViewModel(
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val fleetSelectionStore: FleetSelectionStore = FleetSelectionStore(InMemoryFleetKeyValueStore()),
    private val filterStore: ThreadsFilterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()),
    private val tabFilterState: ThreadsTabFilterState = ThreadsTabFilterState(),
    initialSearchOpen: Boolean = false,
    initialSearchQuery: String = "",
) {
    private data class LocalThreadsState(
        val isSearchOpen: Boolean = false,
        val searchQuery: String = "",
        val isSearchPending: Boolean = false,
        val searchFailed: Boolean = false,
        val messageMatchedThreadIds: Set<String>? = null,
        val isLoadingMore: Boolean = false,
        val undoArchive: UndoArchiveState? = null,
        val feedbackMessage: String? = null,
    )

    private data class SeamSnapshot(
        val projects: List<PaletteProject> = emptyList(),
        val terminals: List<ThreadsTerminalSummary>? = null,
    )

    private val local = MutableStateFlow(
        LocalThreadsState(
            isSearchOpen = initialSearchOpen,
            searchQuery = initialSearchQuery,
        ),
    )
    private val seams = MutableStateFlow(SeamSnapshot())
    private val hubIdFlow: StateFlow<String?> = (coreClient as? FleetHubClient)?.fleetHubId
        ?: MutableStateFlow(null)
    private var messageSearchJob: Job? = null

    private val filtersCombined = combine(
        fleetSelectionStore.stateFlow,
        filterStore.selectedProjectKeyFlow,
        tabFilterState.filterFlow,
        hubIdFlow,
    ) { fleet, projectKey, tabFilter, hubId ->
        FilterInputs(fleet, projectKey, tabFilter, hubId)
    }

    val uiState: StateFlow<ThreadsUiState> = combine(
        coreClient.workspace,
        filtersCombined,
        local,
        seams,
    ) { workspace, filters, localState, seamState ->
        buildUiState(workspace, filters, localState, seamState)
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = buildUiState(
            workspace = coreClient.workspace.value,
            filters = FilterInputs(
                fleet = fleetSelectionStore.state,
                projectKey = filterStore.selectedProjectKey,
                tabFilter = tabFilterState.current,
                hubId = hubIdFlow.value,
            ),
            localState = local.value,
            seamState = seams.value,
        ),
    )

    init {
        scope.launch {
            coreClient.workspace.collect {
                reloadClientSeams()
            }
        }
    }

    /** RN features/workspace/ThreadsTabHeader.tsx:46-61 — open resets Terminals to all. */
    fun openSearch() {
        tabFilterState.set(ThreadsTabFilter.ALL)
        local.update { it.copy(isSearchOpen = true) }
    }

    /** RN features/workspace/ThreadsTabHeader.tsx:62-66. */
    fun cancelSearch() {
        messageSearchJob?.cancel()
        messageSearchJob = null
        local.update {
            it.copy(
                isSearchOpen = false,
                searchQuery = "",
                isSearchPending = false,
                searchFailed = false,
                messageMatchedThreadIds = null,
            )
        }
    }

    fun updateSearchQuery(query: String) {
        messageSearchJob?.cancel()
        messageSearchJob = null
        val trimmed = query.trim()
        val envIds = coreClient.workspace.value.hosts
            .filter { it.isOnline }
            .map { it.id }
        if (trimmed.isEmpty() || envIds.isEmpty()) {
            local.update {
                it.copy(
                    searchQuery = query,
                    isSearchPending = false,
                    searchFailed = false,
                    messageMatchedThreadIds = null,
                )
            }
            return
        }
        local.update {
            it.copy(
                searchQuery = query,
                isSearchPending = true,
                searchFailed = false,
                messageMatchedThreadIds = null,
            )
        }
        messageSearchJob = scope.launch {
            try {
                when (val result = coreClient.searchThreadMessages(envIds, trimmed)) {
                    is CoreValueResult.Success -> {
                        val matched = result.value.mapTo(HashSet()) { it.threadId }
                        local.update { current ->
                            if (current.searchQuery != query) current
                            else current.copy(
                                isSearchPending = false,
                                searchFailed = false,
                                messageMatchedThreadIds = matched,
                            )
                        }
                    }

                    is CoreValueResult.Failure -> {
                        local.update { current ->
                            if (current.searchQuery != query) current
                            else current.copy(
                                isSearchPending = false,
                                searchFailed = !result.isUnavailable,
                                messageMatchedThreadIds = null,
                            )
                        }
                    }
                }
            } catch (ce: CancellationException) {
                throw ce
            } catch (_: Throwable) {
                local.update { current ->
                    if (current.searchQuery != query) current
                    else current.copy(
                        isSearchPending = false,
                        searchFailed = true,
                        messageMatchedThreadIds = null,
                    )
                }
            }
        }
    }

    /** RN features/workspace/ThreadsTabHeader.tsx:110-113 — clears query while search stays open. */
    fun clearSearchQuery() {
        messageSearchJob?.cancel()
        messageSearchJob = null
        local.update {
            it.copy(
                searchQuery = "",
                isSearchPending = false,
                searchFailed = false,
                messageMatchedThreadIds = null,
            )
        }
    }

    /** RN features/home/home-list-options.ts:92-94 — writes to shared FleetSelectionStore. */
    fun selectMachine(machineId: String?) {
        fleetSelectionStore.select(machineId)
    }

    fun togglePinMachine(machineId: String) {
        fleetSelectionStore.togglePin(machineId)
    }

    fun setFleetHub(machineId: String) {
        val hubClient = coreClient as? FleetHubClient ?: return
        scope.launch {
            when (val result = hubClient.setFleetHub(machineId)) {
                CoreActionResult.Accepted -> local.update { it.copy(feedbackMessage = null) }
                is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                is CoreActionResult.QueuedOffline -> Unit
            }
        }
    }

    /** RN features/home/home-list-options.ts:95-97 — persisted in device preferences. */
    fun selectProject(projectKey: String?) {
        filterStore.selectProject(projectKey)
    }

    /** RN features/workspace/ThreadsTerminalsView.tsx:53 — process-scoped toggle. */
    fun toggleTerminals() {
        tabFilterState.toggle()
    }

    /** RN features/home/ThreadListFilters.tsx:448-451 — resets machine and visible project filter. */
    fun resetThreadFilters() {
        fleetSelectionStore.select(null)
        if (tabFilterState.current != ThreadsTabFilter.TERMINALS) {
            filterStore.selectProject(null)
        }
    }

    fun resetFilters() {
        messageSearchJob?.cancel()
        messageSearchJob = null
        local.update {
            it.copy(
                searchQuery = "",
                isSearchPending = false,
                searchFailed = false,
                messageMatchedThreadIds = null,
            )
        }
        fleetSelectionStore.select(null)
        filterStore.selectProject(null)
    }

    fun togglePin(threadId: String) {
        scope.launch {
            when (val result = coreClient.toggleThreadPin(threadId)) {
                CoreActionResult.Accepted -> local.update { it.copy(feedbackMessage = null) }
                is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                is CoreActionResult.QueuedOffline -> Unit
            }
        }
    }

    fun setArchived(thread: ThreadSummary, archived: Boolean) {
        scope.launch {
            when (val result = coreClient.setThreadArchived(thread.id, archived)) {
                CoreActionResult.Accepted -> local.update {
                    it.copy(
                        undoArchive = UndoArchiveState(
                            threadId = thread.id,
                            title = thread.title,
                            wasArchived = archived,
                            wasPinnedBeforeChange = thread.isPinned,
                        ),
                        feedbackMessage = null,
                    )
                }
                is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                is CoreActionResult.QueuedOffline -> Unit
            }
        }
    }

    fun undoLastArchiveChange() {
        val pending = local.value.undoArchive ?: return
        scope.launch {
            when (val result = coreClient.setThreadArchived(pending.threadId, !pending.wasArchived)) {
                CoreActionResult.Accepted -> {
                    if (pending.wasArchived && pending.wasPinnedBeforeChange) {
                        val restored = coreClient.workspace.value.threads.find { it.id == pending.threadId }
                        if (restored != null && !restored.isPinned) {
                            coreClient.toggleThreadPin(pending.threadId)
                        }
                    }
                    local.update { it.copy(undoArchive = null, feedbackMessage = null) }
                }
                is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                is CoreActionResult.QueuedOffline -> Unit
            }
        }
    }

    fun dismissUndoArchive() {
        local.update { it.copy(undoArchive = null) }
    }

    fun loadMore() {
        if (local.value.isLoadingMore) return
        scope.launch {
            local.update { it.copy(isLoadingMore = true) }
            when (val result = coreClient.loadMoreThreads()) {
                CoreActionResult.Accepted -> local.update {
                    it.copy(isLoadingMore = false, feedbackMessage = null)
                }
                is CoreActionResult.Unavailable -> local.update {
                    it.copy(isLoadingMore = false, feedbackMessage = result.reason)
                }
                is CoreActionResult.Rejected -> local.update {
                    it.copy(isLoadingMore = false, feedbackMessage = result.message)
                }
                is CoreActionResult.QueuedOffline -> local.update { it.copy(isLoadingMore = false) }
            }
        }
    }

    fun refresh() {
        scope.launch {
            try {
                when (val result = coreClient.refreshWorkspace()) {
                    CoreActionResult.Accepted -> {
                        local.update { it.copy(feedbackMessage = null) }
                        reloadClientSeams()
                    }
                    is CoreActionResult.QueuedOffline -> local.update { it.copy(feedbackMessage = result.message) }
                    is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                    is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                }
            } catch (ce: CancellationException) {
                throw ce
            } catch (t: Throwable) {
                val detail = t.message?.trim()?.takeIf { it.isNotEmpty() } ?: "Unable to refresh threads."
                local.update { it.copy(feedbackMessage = detail) }
            }
        }
    }

    fun dismissFeedback() {
        local.update { it.copy(feedbackMessage = null) }
    }

    private suspend fun reloadClientSeams() {
        val loadedProjects = when (val result = coreClient.loadPaletteProjects()) {
            is CoreValueResult.Success -> result.value
            is CoreValueResult.Failure -> emptyList()
        }
        val loadedTerminals = when (val terminalClient = coreClient as? ThreadsTerminalClient) {
            null -> null
            else -> when (val result = terminalClient.loadThreadsTerminals()) {
                is CoreValueResult.Success -> result.value
                is CoreValueResult.Failure -> null
            }
        }
        seams.value = SeamSnapshot(projects = loadedProjects, terminals = loadedTerminals)
    }

    private fun buildUiState(
        workspace: WorkspaceSnapshot,
        filters: FilterInputs,
        localState: LocalThreadsState,
        seamState: SeamSnapshot,
    ): ThreadsUiState {
        val machines = workspace.fleetMachines()
        val hostLabelsById = workspace.hosts.associate { it.id to it.name }
        val selectedMachineId = filters.fleet.selectedMachineId
        val projectOptions = buildThreadProjectOptions(
            paletteProjects = seamState.projects,
            threads = workspace.threads,
            hosts = workspace.hosts,
            selectedMachineId = selectedMachineId,
        )
        val effectiveProjectKey = filters.projectKey?.takeIf { key ->
            projectOptions.any { it.key == normalizeProjectKey(key) }
        }
        val filtered = projectThreads(
            threads = workspace.threads,
            query = localState.searchQuery,
            selectedMachineId = selectedMachineId,
            selectedProjectKey = effectiveProjectKey,
            hostLabelsById = hostLabelsById,
            messageMatchedThreadIds = localState.messageMatchedThreadIds,
        )
        val connectedMachines = connectedMachinesForTerminals(machines, selectedMachineId)
        val connectedIds = connectedMachines.mapTo(HashSet()) { it.id }
        val scopedTerminals = seamState.terminals.orEmpty().filter { terminal ->
            terminal.environmentId in connectedIds &&
                terminalMatchesMachine(selectedMachineId, terminal.environmentId, terminal.threadId)
        }
        val runningTerminalsCount = seamState.terminals?.let {
            countRunningTerminals(scopedTerminals.map { t -> t.status })
        }
        val hasLoadedSnapshot = workspace.connectionState is CoreConnectionState.Connected &&
            !workspace.isLoading &&
            !workspace.isOffline
        return ThreadsUiState(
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
            flatThreads = filtered,
            hasMorePages = workspace.threadPagination.hasMore,
            isLoadingMore = localState.isLoadingMore,
            undoArchive = localState.undoArchive,
            feedbackMessage = localState.feedbackMessage,
        )
    }

    private data class FilterInputs(
        val fleet: FleetSelectionState,
        val projectKey: String?,
        val tabFilter: ThreadsTabFilter,
        val hubId: String?,
    )
}
