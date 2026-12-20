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
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.FleetHubClient
import si.goat.mobile.core.FleetSelectionStore
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.InMemoryFleetKeyValueStore
import si.goat.mobile.core.PendingThreadDraft
import si.goat.mobile.core.ThreadListItemMetadata
import si.goat.mobile.core.ThreadsFilterStore
import si.goat.mobile.core.ThreadsIndexPageRequest
import si.goat.mobile.core.ThreadsListActionsClient
import si.goat.mobile.core.ThreadsListClient
import si.goat.mobile.core.ThreadsTerminalClient
import si.goat.mobile.core.WorkspaceSnapshot

class ThreadsViewModel(
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val fleetSelectionStore: FleetSelectionStore = FleetSelectionStore(InMemoryFleetKeyValueStore()),
    private val filterStore: ThreadsFilterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()),
    private val tabFilterState: ThreadsTabFilterState = ThreadsTabFilterState(),
    private val clockEpochMs: () -> Long = System::currentTimeMillis,
    initialSearchOpen: Boolean = false,
    initialSearchQuery: String = "",
) {
    private val local = MutableStateFlow(
        ThreadsLocalState(isSearchOpen = initialSearchOpen, searchQuery = initialSearchQuery),
    )
    private val seams = MutableStateFlow(ThreadsSeamSnapshot())
    private val listClient: ThreadsListClient? = coreClient as? ThreadsListClient
    private val terminalClient: ThreadsTerminalClient? = coreClient as? ThreadsTerminalClient
    private val liveTerminalsFlow: StateFlow<List<si.goat.mobile.core.ThreadsTerminalSummary>?> =
        terminalClient?.threadsTerminals ?: MutableStateFlow(null)
    private val actionsController = ThreadsRowActionsController(
        actionsClient = coreClient as? ThreadsListActionsClient,
        scope = scope,
        clockEpochMs = clockEpochMs,
    )
    private val hubIdFlow: StateFlow<String?> = (coreClient as? FleetHubClient)?.fleetHubId ?: MutableStateFlow(null)
    private val metadataFlow: StateFlow<Map<String, ThreadListItemMetadata>> =
        listClient?.threadsListMetadata ?: MutableStateFlow(emptyMap())
    private val draftsFlow: StateFlow<List<PendingThreadDraft>> =
        listClient?.pendingThreadDrafts ?: MutableStateFlow(emptyList())
    private var messageSearchJob: Job? = null
    private var lastPartition: ThreadListV2PartitionResult = ThreadListV2PartitionResult(
        entries = emptyList(),
        visibleThreads = emptyList(),
        priorityRootKeys = emptyMap(),
        priorityMarkAllPlan = PriorityReadPlan(emptyList(), emptyList()),
        priorityClearReadPlan = PriorityReadPlan(emptyList(), emptyList()),
        hiddenSettledCount = 0,
        settledTotalCount = 0,
        paging = ThreadListV2PagingState(),
    )

    private val filtersCombined = combine(
        fleetSelectionStore.stateFlow,
        filterStore.selectedProjectKeyFlow,
        tabFilterState.filterFlow,
        hubIdFlow,
        filterStore.shelfPreferencesFlow,
    ) { fleet, projectKey, tabFilter, hubId, shelves ->
        ThreadsFilterInputs(fleet, projectKey, tabFilter, hubId, shelves)
    }

    private val listSeamCombined = combine(
        metadataFlow,
        draftsFlow,
        seams,
        actionsController.state,
        liveTerminalsFlow,
    ) { metadata, drafts, seam, rowActions, liveTerminals ->
        val mergedSeam = if (liveTerminals != null) seam.copy(terminals = liveTerminals) else seam
        ThreadsListSeamInputs(metadata, drafts, mergedSeam, rowActions)
    }

    val uiState: StateFlow<ThreadsUiState> = combine(
        coreClient.workspace,
        filtersCombined,
        local,
        listSeamCombined,
    ) { workspace, filters, localState, seamInputs ->
        projectAndObserveHolds(workspace, filters, localState, seamInputs)
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = projectAndObserveHolds(
            workspace = coreClient.workspace.value,
            filters = ThreadsFilterInputs(
                fleet = fleetSelectionStore.state,
                projectKey = filterStore.selectedProjectKey,
                tabFilter = tabFilterState.current,
                hubId = hubIdFlow.value,
                shelves = filterStore.shelfPreferences,
            ),
            localState = local.value,
            seamInputs = ThreadsListSeamInputs(
                metadataFlow.value,
                draftsFlow.value,
                liveTerminalsFlow.value?.let { seams.value.copy(terminals = it) } ?: seams.value,
                actionsController.state.value,
            ),
        ),
    )

    init {
        scope.launch { coreClient.workspace.collect { reloadClientSeams() } }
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
                searchHasMore = false,
                searchHiddenCount = 0,
                searchMatchesByThreadId = emptyMap(),
            )
        }
    }

    fun updateSearchQuery(query: String) {
        messageSearchJob?.cancel()
        messageSearchJob = null
        val trimmed = query.trim()
        val envIds = coreClient.workspace.value.hosts.filter { it.isOnline }.map { it.id }
        if (trimmed.isEmpty() || envIds.isEmpty()) {
            local.update {
                it.copy(
                    searchQuery = query,
                    isSearchPending = false,
                    searchFailed = false,
                    searchHasMore = false,
                    searchHiddenCount = 0,
                    searchMatchesByThreadId = emptyMap(),
                )
            }
            return
        }
        local.update {
            it.copy(
                searchQuery = query,
                isSearchPending = true,
                searchFailed = false,
                searchHasMore = false,
                searchHiddenCount = 0,
                searchMatchesByThreadId = emptyMap(),
            )
        }
        messageSearchJob = scope.launch { executeSearch(query, trimmed, envIds) }
    }

    private suspend fun executeSearch(query: String, trimmed: String, envIds: List<String>) {
        try {
            if (listClient != null) {
                val res = listClient.loadThreadsIndexPage(
                    ThreadsIndexPageRequest(
                        environmentId = fleetSelectionStore.state.selectedMachineId,
                        projectKey = filterStore.selectedProjectKey,
                        searchQuery = trimmed,
                        limit = PROJECT_THREAD_PAGE_COUNT,
                    ),
                )
                local.update { current ->
                    if (current.searchQuery != query) current
                    else when (res) {
                        is CoreValueResult.Success -> current.copy(
                            isSearchPending = false,
                            searchFailed = false,
                            searchHasMore = res.value.hasMore,
                            searchHiddenCount = res.value.hiddenCount,
                            searchMatchesByThreadId = res.value.messageMatches.associateBy { it.threadId },
                        )
                        is CoreValueResult.Failure -> current.copy(
                            isSearchPending = false,
                            searchFailed = !res.isUnavailable,
                            searchHasMore = false,
                            searchHiddenCount = 0,
                            searchMatchesByThreadId = emptyMap(),
                        )
                    }
                }
                return
            }
            val result = coreClient.searchThreadMessages(envIds, trimmed)
            local.update { current ->
                if (current.searchQuery != query) current
                else when (result) {
                    is CoreValueResult.Success -> current.copy(
                        isSearchPending = false,
                        searchFailed = false,
                        searchMatchesByThreadId = result.value.associateBy { it.threadId },
                    )
                    is CoreValueResult.Failure -> current.copy(
                        isSearchPending = false,
                        searchFailed = !result.isUnavailable,
                        searchMatchesByThreadId = emptyMap(),
                    )
                }
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (_: Throwable) {
            local.update { current ->
                if (current.searchQuery != query) current
                else current.copy(isSearchPending = false, searchFailed = true, searchMatchesByThreadId = emptyMap())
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
                searchHasMore = false,
                searchHiddenCount = 0,
                searchMatchesByThreadId = emptyMap(),
            )
        }
    }

    fun selectMachine(machineId: String?) {
        val changed = fleetSelectionStore.state.selectedMachineId != machineId
        fleetSelectionStore.select(machineId)
        if (changed) {
            resetSettledPaging(clearIndexCache = true)
            refreshIndexPageScope()
        }
    }

    fun togglePinMachine(machineId: String) = fleetSelectionStore.togglePin(machineId)

    fun setFleetHub(machineId: String) {
        val hubClient = coreClient as? FleetHubClient ?: return
        scope.launch { applyActionFeedback(hubClient.setFleetHub(machineId)) }
    }

    fun selectProject(projectKey: String?) {
        val changed = filterStore.selectedProjectKey != projectKey
        filterStore.selectProject(projectKey)
        if (changed) {
            resetSettledPaging(clearIndexCache = true)
            refreshIndexPageScope()
        }
    }

    fun toggleTerminals() {
        tabFilterState.toggle()
        if (tabFilterState.current == ThreadsTabFilter.TERMINALS && terminalClient != null) {
            scope.launch {
                val loaded = (terminalClient.loadThreadsTerminals() as? CoreValueResult.Success)?.value
                if (loaded != null) {
                    seams.update { it.copy(terminals = loaded) }
                }
            }
        }
    }

    fun resetThreadFilters() {
        fleetSelectionStore.select(null)
        if (tabFilterState.current != ThreadsTabFilter.TERMINALS) filterStore.selectProject(null)
        resetSettledPaging(clearIndexCache = true)
        refreshIndexPageScope()
    }

    fun toggleWorkingShelf() = filterStore.toggleWorkingShelf()

    fun toggleSnoozedShelf() = filterStore.toggleSnoozedShelf()

    /** RN `HomeScreen.tsx:644-646` (R5-05): collapsing Settled resets settled paging to initial count. */
    fun toggleSettledShelf() {
        val prefs = filterStore.shelfPreferences
        if (!prefs.preferencesLoaded) return
        if (prefs.settledShelfExpanded) resetSettledPaging()
        filterStore.toggleSettledShelf()
    }

    fun toggleLaunchGroup(parentKey: String, expanded: Boolean) =
        filterStore.toggleLaunchGroup(parentKey, expanded)

    fun showMoreLaunchChildren(parentKey: String) {
        local.update { state ->
            val current = state.launchGroupLimits[parentKey] ?: THREAD_LIST_V2_LAUNCH_PAGE
            state.copy(launchGroupLimits = state.launchGroupLimits + (parentKey to current + THREAD_LIST_V2_LAUNCH_PAGE))
        }
    }

    fun markAllPriorityRead() = runPriorityReadPlan(lastPartition.priorityMarkAllPlan)

    fun clearReadPriority() = runPriorityReadPlan(lastPartition.priorityClearReadPlan)

    fun acknowledgeThreadWoke(threadId: String) {
        val client = listClient ?: return
        scope.launch { applyActionFeedback(client.acknowledgeThreadWoke(threadId, clockEpochMs())) }
    }

    private fun runPriorityReadPlan(plan: PriorityReadPlan) {
        val client = listClient ?: return
        if (plan.markReadThreadIds.isEmpty() && plan.releaseKeys.isEmpty()) return
        local.update { it.copy(priorityReleases = it.priorityReleases + plan.releaseKeys) }
        if (plan.markReadThreadIds.isEmpty()) return
        scope.launch {
            val result = client.markThreadsRead(plan.markReadThreadIds, clockEpochMs())
            if (result !is CoreActionResult.Accepted) {
                local.update { state ->
                    state.copy(
                        priorityReleases = state.priorityReleases - plan.releaseKeys.toSet(),
                        feedbackMessage = when (result) {
                            is CoreActionResult.Unavailable -> result.reason
                            is CoreActionResult.Rejected -> result.message
                            else -> state.feedbackMessage
                        },
                    )
                }
            }
        }
    }

    /** RN `usePagedThreadList.ts:227-260` (R5-05): handles Show more, Retry, and search paging. */
    fun loadMore() {
        val current = local.value
        if (current.searchQuery.trim().isNotEmpty()) {
            if (!current.isSearchPending) updateSearchQuery(current.searchQuery)
            return
        }
        if (current.isLoadingMore) return
        val targetLimit = if (current.isLoadMoreFailed) current.settledLimit else current.settledLimit + PROJECT_THREAD_PAGE_COUNT
        scope.launch {
            local.update { it.copy(settledLimit = targetLimit, isLoadingMore = true, isLoadMoreFailed = false) }
            try {
                if (listClient != null) {
                    val res = listClient.loadThreadsIndexPage(
                        ThreadsIndexPageRequest(
                            environmentId = fleetSelectionStore.state.selectedMachineId,
                            projectKey = filterStore.selectedProjectKey,
                            limit = targetLimit,
                            includeSettled = filterStore.shelfPreferences.settledShelfExpanded,
                        ),
                    )
                    local.update {
                        when (res) {
                            is CoreValueResult.Success -> it.copy(
                                isLoadingMore = false,
                                isLoadMoreFailed = false,
                                indexHasMore = res.value.hasMore,
                                indexHiddenCount = res.value.hiddenCount,
                                feedbackMessage = null,
                            )
                            is CoreValueResult.Failure -> it.copy(isLoadingMore = false, isLoadMoreFailed = true)
                        }
                    }
                    return@launch
                }
                val accepted = coreClient.loadMoreThreads() is CoreActionResult.Accepted
                local.update { it.copy(isLoadingMore = false, isLoadMoreFailed = !accepted) }
            } catch (ce: CancellationException) {
                throw ce
            } catch (_: Throwable) {
                local.update { it.copy(isLoadingMore = false, isLoadMoreFailed = true) }
            }
        }
    }

    fun showLess() = resetSettledPaging()

    private fun resetSettledPaging(clearIndexCache: Boolean = false) {
        local.update {
            it.copy(
                settledLimit = THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
                isLoadMoreFailed = false,
                indexHasMore = if (clearIndexCache) null else it.indexHasMore,
                indexHiddenCount = if (clearIndexCache) 0 else it.indexHiddenCount,
            )
        }
    }

    private fun refreshIndexPageScope() {
        val client = listClient ?: return
        scope.launch {
            val page = client.loadThreadsIndexPage(
                ThreadsIndexPageRequest(
                    environmentId = fleetSelectionStore.state.selectedMachineId,
                    projectKey = filterStore.selectedProjectKey,
                    limit = THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
                ),
            )
            if (page is CoreValueResult.Success) {
                local.update { it.copy(indexHasMore = page.value.hasMore, indexHiddenCount = page.value.hiddenCount) }
            }
        }
    }

    fun togglePin(threadId: String) {
        scope.launch { applyActionFeedback(coreClient.toggleThreadPin(threadId)) }
    }

    fun performRowAction(
        action: ThreadRowAction,
        entry: ThreadListV2Entry.ThreadRow,
        onCopyText: (String) -> Unit = {},
        onNewThreadOnBranch: ((environmentId: String, branch: String) -> Unit)? = null,
        onOpenThread: ((threadId: String) -> Unit)? = null,
    ) = actionsController.performAction(
        action = action,
        entry = entry,
        metadata = metadataFlow.value[entry.thread.id],
        onCopyText = onCopyText,
        onNewThreadOnBranch = onNewThreadOnBranch,
        onOpenThread = onOpenThread,
    )

    fun submitRename(draftTitle: String) = actionsController.submitRename(draftTitle)

    fun dismissRename() = actionsController.dismissRename()

    fun confirmDelete() = actionsController.confirmDelete()

    fun dismissDelete() = actionsController.dismissDelete()

    fun submitCustomSnooze(wakeEpochMs: Long, wakeLabel: String? = null) =
        actionsController.submitCustomSnooze(wakeEpochMs, wakeLabel)

    fun dismissCustomSnooze() = actionsController.dismissCustomSnooze()

    fun undoLastAction() = actionsController.undo()

    fun dismissUndoNotice() = actionsController.dismissUndo()

    fun dismissActionAlert() = actionsController.dismissAlert()

    fun setRevealedSwipeRow(rowKey: String?) = actionsController.setRevealedSwipeRow(rowKey)

    fun setOpenMenuRow(rowKey: String?) = actionsController.setOpenMenuRow(rowKey)

    fun discardPendingDraft(draftKey: String) = actionsController.discardPendingDraft(draftKey)

    internal fun currentClockEpochMs(): Long = clockEpochMs()

    /** RN `HomeScreen.tsx:1048-1054` & `state/use-environment-pull-refresh.ts`. */
    fun pullRefresh() {
        if (local.value.isRefreshing) return
        scope.launch {
            local.update { it.copy(isRefreshing = true) }
            try {
                performRefresh()
            } finally {
                local.update { it.copy(isRefreshing = false) }
            }
        }
    }

    fun refresh() {
        scope.launch { performRefresh() }
    }

    private suspend fun performRefresh() {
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

    fun dismissFeedback() = local.update { it.copy(feedbackMessage = null) }

    private fun applyActionFeedback(result: CoreActionResult) {
        when (result) {
            CoreActionResult.Accepted -> local.update { it.copy(feedbackMessage = null) }
            is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
            is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
            is CoreActionResult.QueuedOffline -> Unit
        }
    }

    private suspend fun reloadClientSeams() {
        val loadedProjects = (coreClient.loadPaletteProjects() as? CoreValueResult.Success)?.value.orEmpty()
        val loadedTerminals = ((coreClient as? ThreadsTerminalClient)?.loadThreadsTerminals() as? CoreValueResult.Success)?.value
        val loadedSummary = (listClient?.loadShellSummaryCounts() as? CoreValueResult.Success)?.value.orEmpty()
        if (listClient != null && local.value.indexHasMore == null) {
            val page = listClient.loadThreadsIndexPage(
                ThreadsIndexPageRequest(
                    environmentId = fleetSelectionStore.state.selectedMachineId,
                    projectKey = filterStore.selectedProjectKey,
                    limit = THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
                ),
            )
            if (page is CoreValueResult.Success) {
                local.update { it.copy(indexHasMore = page.value.hasMore, indexHiddenCount = page.value.hiddenCount) }
            }
        }
        seams.value = ThreadsSeamSnapshot(loadedProjects, loadedTerminals, loadedSummary)
    }

    private fun projectAndObserveHolds(
        workspace: WorkspaceSnapshot,
        filters: ThreadsFilterInputs,
        localState: ThreadsLocalState,
        seamInputs: ThreadsListSeamInputs,
    ): ThreadsUiState {
        val projected = projectThreadsUiState(
            workspace = workspace,
            filters = filters,
            localState = localState,
            seamInputs = seamInputs,
            hasPrioritySeam = listClient != null,
            availableActionCalls = actionsController.availableActionCalls,
            nowEpochMs = clockEpochMs(),
        )
        lastPartition = projected.partition
        if (localState.searchQuery.trim().isEmpty() && projected.partition.priorityRootKeys != localState.priorityHolds) {
            val nextHolds = projected.partition.priorityRootKeys
            val prunedReleases = localState.priorityReleases.filterTo(HashSet()) { it in nextHolds }
            local.update { it.copy(priorityHolds = nextHolds, priorityReleases = prunedReleases) }
        }
        return projected.uiState
    }
}
