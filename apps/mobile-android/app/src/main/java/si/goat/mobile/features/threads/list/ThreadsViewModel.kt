package si.goat.mobile.features.threads.list

import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.ContinuationInterceptor
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsTerminalClient

internal const val THREADS_SEARCH_DEBOUNCE_MS = 250L

private data class ThreadsSeamReloadKey(
    val connectionState: CoreConnectionState,
    val isOffline: Boolean,
    val hostConnectivity: List<Pair<String, Boolean>>,
)

private data class ThreadsOverlayInputs(
    val chrome: ThreadsChromeState,
    val fleet: si.goat.mobile.core.transport.FleetSelectionState,
    val tabFilter: ThreadsTabFilter,
    val hubId: String?,
    val terminals: List<si.goat.mobile.features.threads.ThreadsTerminalSummary>?,
    val shellSummaryCounts: Map<String, si.goat.mobile.features.threads.ThreadsShellMachineCounts>,
    val rowActions: ThreadsRowActionsUiState,
)

internal fun resolveDefaultThreadsComputeDispatcher(scope: CoroutineScope): CoroutineDispatcher {
    val interceptor = scope.coroutineContext[ContinuationInterceptor]
    if (interceptor is CoroutineDispatcher &&
        interceptor::class.java.name.startsWith("kotlinx.coroutines.test.")
    ) {
        return interceptor
    }
    return Dispatchers.Default
}

internal fun resolveDefaultThreadsSearchDebounceMs(scope: CoroutineScope): Long {
    val interceptor = scope.coroutineContext[ContinuationInterceptor]
    if (interceptor != null && interceptor::class.java.name.contains("UnconfinedTestDispatcher")) {
        return 0L
    }
    return THREADS_SEARCH_DEBOUNCE_MS
}

class ThreadsViewModel(
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val fleetSelectionStore: FleetSelectionStore = FleetSelectionStore(InMemoryFleetKeyValueStore()),
    private val filterStore: ThreadsFilterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()),
    private val tabFilterState: ThreadsTabFilterState = ThreadsTabFilterState(),
    private val clockEpochMs: () -> Long = System::currentTimeMillis,
    initialSearchOpen: Boolean = false,
    initialSearchQuery: String = "",
    private val computeDispatcher: CoroutineDispatcher = resolveDefaultThreadsComputeDispatcher(scope),
    private val searchDebounceMs: Long = resolveDefaultThreadsSearchDebounceMs(scope),
) {
    private val chrome = MutableStateFlow(
        ThreadsChromeState(isSearchOpen = initialSearchOpen, searchQuery = initialSearchQuery),
    )
    private val partitionLocal = MutableStateFlow(
        ThreadsPartitionLocalState(debouncedSearchQuery = initialSearchQuery),
    )
    private val seams = MutableStateFlow(ThreadsSeamSnapshot())
    private val listClient: ThreadsListClient? = coreClient as? ThreadsListClient
    private val terminalClient: ThreadsTerminalClient? = coreClient as? ThreadsTerminalClient
    private val liveTerminalsFlow: StateFlow<List<si.goat.mobile.features.threads.ThreadsTerminalSummary>?> =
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
    private val priorityReleaseSeq = AtomicLong(0L)
    private val initialLaunchReadKeys = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()
    private var messageSearchJob: Job? = null

    @Volatile
    private var lastPartition: ThreadListV2PartitionResult = emptyThreadListV2PartitionResult()

    private val workspaceSliceFlow = coreClient.workspace
        .map(ThreadsWorkspaceProjectionSlice::from)
        .distinctUntilChanged()

    private val partitionFiltersFlow = combine(
        fleetSelectionStore.stateFlow.map { it.selectedMachineId }.distinctUntilChanged(),
        filterStore.selectedProjectKeyFlow,
        filterStore.shelfPreferencesFlow,
        ThreadProjectGroupingSetting.mode,
    ) { selectedMachineId, projectKey, shelves, groupingMode ->
        ThreadsPartitionFilterInputs(selectedMachineId, projectKey, shelves, groupingMode)
    }.distinctUntilChanged()

    private val partitionSeamFlow = combine(
        metadataFlow,
        draftsFlow,
        seams.map { it.projects }.distinctUntilChanged(),
    ) { metadata, drafts, projects ->
        ThreadsPartitionSeamInputs(metadata, drafts, projects)
    }

    private val indexProjectKey: String? get() = indexProjectKey(filterStore.selectedProjectKey)
    private val projectOptionsCache = ThreadsProjectOptionsCache()
    private val priorityHoldTracker = ThreadsPriorityHoldTracker()
    private val liveWorkingGuard = ThreadsLiveWorkingGuard()

    private val heavyProjectionFlow = combine(
        workspaceSliceFlow,
        partitionFiltersFlow,
        partitionLocal,
        partitionSeamFlow,
    ) { workspace, filters, localState, seamInputs ->
        computeThreadsHeavyProjection(
            workspace = workspace,
            filters = filters,
            localState = localState,
            seamInputs = seamInputs.copy(metadata = metadataFlow.value),
            hasPrioritySeam = listClient != null,
            availableActionCalls = actionsController.availableActionCalls,
            nowEpochMs = clockEpochMs(),
            projectOptionsCache = projectOptionsCache,
            holdTracker = priorityHoldTracker,
            wireLaunchPageSources = listClient?.currentLaunchPageSources().orEmpty(),
            liveWorkingGuard = liveWorkingGuard,
        ).also { projected ->
            lastPartition = projected.partition
            maybeTriggerSavedLaunchReads(projected.partition.entries)
        }
    }.flowOn(computeDispatcher)

    private val terminalsAndSummaryFlow = combine(
        seams,
        liveTerminalsFlow,
    ) { seam, liveTerminals ->
        (liveTerminals ?: seam.terminals) to seam.shellSummaryCounts
    }.distinctUntilChanged()

    private val overlayCoreFlow = combine(
        chrome,
        fleetSelectionStore.stateFlow,
        tabFilterState.filterFlow,
        hubIdFlow,
        actionsController.state,
    ) { chromeState, fleet, tabFilter, hubId, rowActions ->
        ThreadsOverlayInputs(
            chrome = chromeState,
            fleet = fleet,
            tabFilter = tabFilter,
            hubId = hubId,
            terminals = null,
            shellSummaryCounts = emptyMap(),
            rowActions = rowActions,
        )
    }

    private val overlayInputsFlow = combine(
        overlayCoreFlow,
        terminalsAndSummaryFlow,
    ) { coreOverlay, (terminals, summaryCounts) ->
        coreOverlay.copy(terminals = terminals, shellSummaryCounts = summaryCounts)
    }

    val uiState: StateFlow<ThreadsUiState> = combine(
        heavyProjectionFlow,
        overlayInputsFlow,
    ) { heavy, overlay ->
        combineHeavyProjectionWithChrome(
            heavy = heavy,
            chrome = overlay.chrome,
            fleet = overlay.fleet,
            tabFilter = overlay.tabFilter,
            hubId = overlay.hubId,
            terminals = overlay.terminals,
            shellSummaryCounts = overlay.shellSummaryCounts,
            rowActions = overlay.rowActions,
        )
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = initialThreadsUiState(
            workspace = coreClient.workspace.value,
            filters = ThreadsFilterInputs(
                fleet = fleetSelectionStore.state,
                projectKey = filterStore.selectedProjectKey,
                tabFilter = tabFilterState.current,
                hubId = hubIdFlow.value,
                shelves = filterStore.shelfPreferences,
            ),
            chrome = chrome.value,
            seamInputs = ThreadsListSeamInputs(
                metadata = metadataFlow.value,
                drafts = draftsFlow.value,
                seam = liveTerminalsFlow.value?.let { seams.value.copy(terminals = it) } ?: seams.value,
                rowActions = actionsController.state.value,
            ),
            hasPrioritySeam = listClient != null,
            availableActionCalls = actionsController.availableActionCalls,
        ),
    )

    init {
        scope.launch {
            // Pages loaded for the previous grouping's project say nothing about this one's.
            ThreadProjectGroupingSetting.mode.drop(1).collect {
                resetSettledPaging(clearIndexCache = true)
                refreshIndexPageScope()
            }
        }
        scope.launch {
            coreClient.workspace
                .map { snapshot ->
                    ThreadsSeamReloadKey(
                        connectionState = snapshot.connectionState,
                        isOffline = snapshot.isOffline,
                        hostConnectivity = snapshot.hosts.map { it.id to it.isOnline },
                    )
                }
                .distinctUntilChanged()
                .collectLatest {
                    initialLaunchReadKeys.clear()
                    liveWorkingGuard.clear()
                    reloadClientSeams()
                }
        }
    }

    /** RN features/workspace/ThreadsTabHeader.tsx:46-61 — open resets Terminals to all. */
    fun openSearch() {
        tabFilterState.set(ThreadsTabFilter.ALL)
        chrome.update { it.copy(isSearchOpen = true) }
    }

    /** RN features/workspace/ThreadsTabHeader.tsx:62-66. */
    fun cancelSearch() {
        messageSearchJob?.cancel()
        messageSearchJob = null
        chrome.update {
            it.copy(
                isSearchOpen = false,
                searchQuery = "",
                isSearchPending = false,
            )
        }
        partitionLocal.update {
            it.copy(
                debouncedSearchQuery = "",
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
        if (trimmed.isEmpty()) {
            chrome.update { it.copy(searchQuery = query, isSearchPending = false) }
            partitionLocal.update {
                it.copy(
                    debouncedSearchQuery = "",
                    searchFailed = false,
                    searchHasMore = false,
                    searchHiddenCount = 0,
                    searchMatchesByThreadId = emptyMap(),
                )
            }
            return
        }
        chrome.update {
            it.copy(
                searchQuery = query,
                isSearchPending = envIds.isNotEmpty(),
            )
        }
        if (searchDebounceMs <= 0L) {
            partitionLocal.update {
                it.copy(
                    debouncedSearchQuery = query,
                    searchFailed = false,
                    searchHasMore = false,
                    searchHiddenCount = 0,
                    searchMatchesByThreadId = emptyMap(),
                )
            }
            if (envIds.isNotEmpty()) {
                messageSearchJob = scope.launch { executeSearchRpc(query, trimmed, envIds) }
            }
            return
        }
        messageSearchJob = scope.launch {
            delay(searchDebounceMs)
            if (chrome.value.searchQuery != query) return@launch
            val liveEnvIds = coreClient.workspace.value.hosts.filter { it.isOnline }.map { it.id }
            partitionLocal.update {
                it.copy(
                    debouncedSearchQuery = query,
                    searchFailed = false,
                    searchHasMore = false,
                    searchHiddenCount = 0,
                    searchMatchesByThreadId = emptyMap(),
                )
            }
            if (liveEnvIds.isEmpty()) {
                chrome.update { current ->
                    if (current.searchQuery != query) current else current.copy(isSearchPending = false)
                }
                return@launch
            }
            executeSearchRpc(query, trimmed, liveEnvIds)
        }
    }

    private fun triggerSearchImmediately(query: String) {
        messageSearchJob?.cancel()
        messageSearchJob = null
        val trimmed = query.trim()
        val envIds = coreClient.workspace.value.hosts.filter { it.isOnline }.map { it.id }
        if (trimmed.isEmpty() || envIds.isEmpty()) {
            chrome.update { it.copy(isSearchPending = false) }
            return
        }
        chrome.update { it.copy(isSearchPending = true) }
        partitionLocal.update {
            it.copy(
                debouncedSearchQuery = query,
                searchFailed = false,
                searchHasMore = false,
                searchHiddenCount = 0,
                searchMatchesByThreadId = emptyMap(),
            )
        }
        messageSearchJob = scope.launch { executeSearchRpc(query, trimmed, envIds) }
    }

    private suspend fun executeSearchRpc(query: String, trimmed: String, envIds: List<String>) {
        try {
            if (listClient != null) {
                val res = listClient.loadThreadsIndexPage(
                    ThreadsIndexPageRequest(
                        environmentId = fleetSelectionStore.state.selectedMachineId,
                        projectKey = indexProjectKey,
                        searchQuery = trimmed,
                        limit = PROJECT_THREAD_PAGE_COUNT,
                    ),
                )
                if (chrome.value.searchQuery != query) return
                when (res) {
                    is CoreValueResult.Success -> {
                        partitionLocal.update { current ->
                            if (chrome.value.searchQuery != query) current
                            else current.copy(
                                searchFailed = false,
                                searchHasMore = res.value.hasMore,
                                searchHiddenCount = res.value.hiddenCount,
                                searchMatchesByThreadId = res.value.messageMatches.associateBy { it.threadId },
                            )
                        }
                    }
                    is CoreValueResult.Failure -> {
                        partitionLocal.update { current ->
                            if (chrome.value.searchQuery != query) current
                            else current.copy(
                                searchFailed = !res.isUnavailable,
                                searchHasMore = false,
                                searchHiddenCount = 0,
                                searchMatchesByThreadId = emptyMap(),
                            )
                        }
                    }
                }
                chrome.update { current ->
                    if (current.searchQuery != query) current else current.copy(isSearchPending = false)
                }
                return
            }
            val result = coreClient.searchThreadMessages(envIds, trimmed)
            if (chrome.value.searchQuery != query) return
            when (result) {
                is CoreValueResult.Success -> {
                    partitionLocal.update { current ->
                        if (chrome.value.searchQuery != query) current
                        else current.copy(
                            searchFailed = false,
                            searchMatchesByThreadId = result.value.associateBy { it.threadId },
                        )
                    }
                }
                is CoreValueResult.Failure -> {
                    partitionLocal.update { current ->
                        if (chrome.value.searchQuery != query) current
                        else current.copy(
                            searchFailed = !result.isUnavailable,
                            searchMatchesByThreadId = emptyMap(),
                        )
                    }
                }
            }
            chrome.update { current ->
                if (current.searchQuery != query) current else current.copy(isSearchPending = false)
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (_: Throwable) {
            if (chrome.value.searchQuery != query) return
            partitionLocal.update { current ->
                if (chrome.value.searchQuery != query) current
                else current.copy(searchFailed = true, searchMatchesByThreadId = emptyMap())
            }
            chrome.update { current ->
                if (current.searchQuery != query) current else current.copy(isSearchPending = false)
            }
        }
    }

    /** RN features/workspace/ThreadsTabHeader.tsx:110-113 — clears query while search stays open. */
    fun clearSearchQuery() {
        messageSearchJob?.cancel()
        messageSearchJob = null
        chrome.update { it.copy(searchQuery = "", isSearchPending = false) }
        partitionLocal.update {
            it.copy(
                debouncedSearchQuery = "",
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

    fun toggleLaunchGroup(parentKey: String, expanded: Boolean) {
        if (expanded) {
            partitionLocal.update { s -> if (parentKey in s.launchGroupLimits) s.copy(launchGroupLimits = s.launchGroupLimits - parentKey) else s }
        } else {
            initialLaunchReadKeys.add(parentKey)
            val g = lastPartition.entries.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().firstOrNull { it.parentKey == parentKey }
            if (g != null && opensWithLaunchRead(g.loaded) && listClient != null) {
                scope.launch { listClient.loadLaunchChildrenPage(parentKey, THREAD_LIST_V2_LAUNCH_PAGE) }
            }
        }
        filterStore.toggleLaunchGroup(parentKey, expanded)
    }

    fun toggleBotsFold() = partitionLocal.update { it.copy(botsFoldExpanded = !it.botsFoldExpanded) }

    fun showMoreLaunchChildren(parentKey: String) {
        val nextLimit = (partitionLocal.value.launchGroupLimits[parentKey] ?: THREAD_LIST_V2_LAUNCH_PAGE) + THREAD_LIST_V2_LAUNCH_PAGE
        partitionLocal.update { it.copy(launchGroupLimits = it.launchGroupLimits + (parentKey to nextLimit)) }
        val g = lastPartition.entries.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().firstOrNull { it.parentKey == parentKey }
        if (g != null && g.loaded < nextLimit && listClient != null) {
            scope.launch { listClient.loadLaunchChildrenPage(parentKey, nextLimit) }
        }
    }

    private fun maybeTriggerSavedLaunchReads(entries: List<ThreadListV2Entry>) {
        val client = listClient ?: return
        val keys = expandedLaunchGroupKeysNeedingRead(entries, initialLaunchReadKeys)
        if (keys.isNotEmpty()) {
            scope.launch { keys.forEach { key -> client.loadLaunchChildrenPage(key, THREAD_LIST_V2_LAUNCH_PAGE) } }
        }
    }

    internal fun launchGroupLimitForTest(parentKey: String): Int =
        partitionLocal.value.launchGroupLimits[parentKey] ?: THREAD_LIST_V2_LAUNCH_PAGE

    fun markAllPriorityRead() = runPriorityReadPlan(lastPartition.priorityMarkAllPlan)

    fun clearReadPriority() = runPriorityReadPlan(lastPartition.priorityClearReadPlan)

    fun acknowledgeThreadWoke(threadId: String) {
        val client = listClient ?: return
        scope.launch { applyActionFeedback(client.acknowledgeThreadWoke(threadId, clockEpochMs())) }
    }

    private fun runPriorityReadPlan(plan: PriorityReadPlan) {
        val client = listClient ?: return
        if (plan.markReadThreadIds.isEmpty() && plan.releaseKeys.isEmpty()) return
        val releaseVersion = priorityReleaseSeq.incrementAndGet()
        val previousVersions = HashMap<String, Long?>(plan.releaseKeys.size)
        partitionLocal.update { state ->
            val updated = HashMap(state.priorityReleaseVersions)
            for (key in plan.releaseKeys) {
                previousVersions[key] = updated[key]
                updated[key] = releaseVersion
            }
            state.copy(priorityReleaseVersions = updated)
        }
        if (plan.markReadThreadIds.isEmpty()) return
        scope.launch {
            val result = client.markThreadsRead(plan.markReadThreadIds, clockEpochMs())
            if (result !is CoreActionResult.Accepted) {
                partitionLocal.update { state ->
                    val rolledBack = HashMap(state.priorityReleaseVersions)
                    for ((key, prev) in previousVersions) {
                        if (rolledBack[key] == releaseVersion) {
                            if (prev == null) rolledBack.remove(key) else rolledBack[key] = prev
                        }
                    }
                    state.copy(priorityReleaseVersions = rolledBack)
                }
                chrome.update { state ->
                    state.copy(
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
        val currentChrome = chrome.value
        if (currentChrome.searchQuery.trim().isNotEmpty()) {
            if (!currentChrome.isSearchPending) triggerSearchImmediately(currentChrome.searchQuery)
            return
        }
        val current = partitionLocal.value
        if (current.isLoadingMore) return
        val targetLimit = if (current.isLoadMoreFailed) current.settledLimit else current.settledLimit + PROJECT_THREAD_PAGE_COUNT
        scope.launch {
            partitionLocal.update { it.copy(settledLimit = targetLimit, isLoadingMore = true, isLoadMoreFailed = false) }
            try {
                if (listClient != null) {
                    val res = listClient.loadThreadsIndexPage(
                        ThreadsIndexPageRequest(
                            environmentId = fleetSelectionStore.state.selectedMachineId,
                            projectKey = indexProjectKey,
                            limit = targetLimit,
                            includeSettled = filterStore.shelfPreferences.settledShelfExpanded,
                        ),
                    )
                    when (res) {
                        is CoreValueResult.Success -> {
                            partitionLocal.update {
                                it.copy(
                                    isLoadingMore = false,
                                    isLoadMoreFailed = false,
                                    indexHasMore = res.value.hasMore,
                                    indexHiddenCount = res.value.hiddenCount,
                                )
                            }
                            chrome.update { it.copy(feedbackMessage = null) }
                        }
                        is CoreValueResult.Failure -> {
                            partitionLocal.update { it.copy(isLoadingMore = false, isLoadMoreFailed = true) }
                        }
                    }
                    return@launch
                }
                val accepted = coreClient.loadMoreThreads() is CoreActionResult.Accepted
                partitionLocal.update { it.copy(isLoadingMore = false, isLoadMoreFailed = !accepted) }
            } catch (ce: CancellationException) {
                throw ce
            } catch (_: Throwable) {
                partitionLocal.update { it.copy(isLoadingMore = false, isLoadMoreFailed = true) }
            }
        }
    }

    fun showLess() = resetSettledPaging()

    private fun resetSettledPaging(clearIndexCache: Boolean = false) {
        partitionLocal.update {
            it.copy(
                settledLimit = THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
                isLoadMoreFailed = false,
                indexHasMore = if (clearIndexCache) null else it.indexHasMore,
                indexHiddenCount = if (clearIndexCache) 0 else it.indexHiddenCount,
            )
        }
    }

    private fun refreshIndexPageScope(limit: Int = THREAD_LIST_V2_SETTLED_INITIAL_COUNT) {
        val client = listClient ?: return
        scope.launch {
            val page = client.loadThreadsIndexPage(
                ThreadsIndexPageRequest(
                    environmentId = fleetSelectionStore.state.selectedMachineId,
                    projectKey = indexProjectKey,
                    limit = limit,
                ),
            )
            if (page is CoreValueResult.Success) {
                partitionLocal.update { it.copy(indexHasMore = page.value.hasMore, indexHiddenCount = page.value.hiddenCount) }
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
        if (chrome.value.isRefreshing) return
        scope.launch {
            chrome.update { it.copy(isRefreshing = true) }
            try {
                performRefresh()
            } finally {
                chrome.update { it.copy(isRefreshing = false) }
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
                    chrome.update { it.copy(feedbackMessage = null) }
                    reloadClientSeams()
                }
                is CoreActionResult.QueuedOffline -> chrome.update { it.copy(feedbackMessage = result.message) }
                is CoreActionResult.Unavailable -> chrome.update { it.copy(feedbackMessage = result.reason) }
                is CoreActionResult.Rejected -> chrome.update { it.copy(feedbackMessage = result.message) }
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (t: Throwable) {
            val detail = t.message?.trim()?.takeIf { it.isNotEmpty() } ?: "Unable to refresh threads."
            chrome.update { it.copy(feedbackMessage = detail) }
        }
    }

    fun dismissFeedback() = chrome.update { it.copy(feedbackMessage = null) }

    private fun applyActionFeedback(result: CoreActionResult) {
        when (result) {
            CoreActionResult.Accepted -> chrome.update { it.copy(feedbackMessage = null) }
            is CoreActionResult.Unavailable -> chrome.update { it.copy(feedbackMessage = result.reason) }
            is CoreActionResult.Rejected -> chrome.update { it.copy(feedbackMessage = result.message) }
            is CoreActionResult.QueuedOffline -> Unit
        }
    }

    private suspend fun reloadClientSeams() {
        val loadedProjects = (coreClient.loadPaletteProjects() as? CoreValueResult.Success)?.value.orEmpty()
        val loadedTerminals = ((coreClient as? ThreadsTerminalClient)?.loadThreadsTerminals() as? CoreValueResult.Success)?.value
        val loadedSummary = (listClient?.loadShellSummaryCounts() as? CoreValueResult.Success)?.value.orEmpty()
        if (listClient != null && partitionLocal.value.indexHasMore == null) {
            val page = listClient.loadThreadsIndexPage(
                ThreadsIndexPageRequest(
                    environmentId = fleetSelectionStore.state.selectedMachineId,
                    projectKey = indexProjectKey,
                    limit = THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
                ),
            )
            if (page is CoreValueResult.Success) {
                partitionLocal.update { it.copy(indexHasMore = page.value.hasMore, indexHiddenCount = page.value.hiddenCount) }
            }
        }
        seams.value = ThreadsSeamSnapshot(loadedProjects, loadedTerminals, loadedSummary)
    }
}
