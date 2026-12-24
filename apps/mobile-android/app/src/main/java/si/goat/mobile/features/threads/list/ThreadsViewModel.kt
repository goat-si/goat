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
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.liveview.LiveViewHostRpc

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

/** Tests on virtual time read the state right after a change; the tests of the interval pass it themselves. */
internal fun resolveDefaultThreadsProjectionIntervalMs(scope: CoroutineScope): Long {
    val interceptor = scope.coroutineContext[ContinuationInterceptor]
    val isTest = interceptor != null && interceptor::class.java.name.startsWith("kotlinx.coroutines.test.")
    return if (isTest) 0L else ThreadsProjectionPacer.MIN_INTERVAL_MS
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
    projectionIntervalMs: Long = resolveDefaultThreadsProjectionIntervalMs(scope),
) {
    private val pacer = ThreadsProjectionPacer(minIntervalMs = projectionIntervalMs)

    /** The groups and bot attention of the connected machines; null when this client has no live host. */
    internal val groupsHub: ThreadGroupsHub? = (coreClient as? LiveViewHostRpc)?.let { ThreadGroupsHub(it, scope) }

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
    /** Closes terminals from the list. The rows of a close leave the list and its count at once. */
    internal val terminalCloser = ThreadsTerminalCloser(
        coreClient = coreClient,
        scope = scope,
        roster = { (liveTerminalsFlow.value ?: seams.value.terminals).orEmpty() },
        onClosed = { closed -> seams.update { seam -> seam.copy(terminals = seam.terminals?.filterNot { it.key == closed }) } },
    )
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
        ThreadListSettingsStore.settings,
    ) { selectedMachineId, projectKey, shelves, groupingMode, settings ->
        ThreadsPartitionFilterInputs(selectedMachineId, projectKey, shelves, groupingMode, settings)
    }.distinctUntilChanged()

    private val partitionSeamFlow = combine(
        metadataFlow,
        draftsFlow,
        seams.map { it.projects }.distinctUntilChanged(),
    ) { metadata, drafts, projects ->
        ThreadsPartitionSeamInputs(metadata, drafts, projects)
    }

    private val indexProjectKey: String? get() = indexProjectKey(filterStore.selectedProjectKey)
    private val search = ThreadsSearchController(
        coreClient = coreClient,
        listClient = listClient,
        scope = scope,
        debounceMs = searchDebounceMs,
        chrome = chrome,
        partitionLocal = partitionLocal,
        pageRequest = { query ->
            ThreadsIndexPageRequest(
                environmentId = fleetSelectionStore.state.selectedMachineId,
                projectKey = indexProjectKey,
                searchQuery = query,
                limit = PROJECT_THREAD_PAGE_COUNT,
            )
        },
    )
    private val projectOptionsCache = ThreadsProjectOptionsCache()
    private val priorityHoldTracker = ThreadsPriorityHoldTracker()
    private val liveWorkingGuard = ThreadsLiveWorkingGuard()
    private val botsFoldHold = ThreadsBotsFoldHold()
    private var botsFoldRelease: Job? = null

    private val heavyProjectionFlow = pacer.pace(
        inputs = combine(workspaceSliceFlow, partitionFiltersFlow, partitionLocal, partitionSeamFlow, ::ThreadsProjectionInputs),
        urgentKey = ThreadsProjectionInputs::urgentKey,
    ) { inputs ->
        computeThreadsHeavyProjection(
            workspace = inputs.workspace,
            filters = inputs.filters,
            localState = inputs.localState,
            seamInputs = inputs.seams.copy(metadata = metadataFlow.value),
            hasPrioritySeam = listClient != null,
            availableActionCalls = actionsController.availableActionCalls,
            nowEpochMs = clockEpochMs(),
            projectOptionsCache = projectOptionsCache,
            holdTracker = priorityHoldTracker,
            wireLaunchPageSources = listClient?.currentLaunchPageSources().orEmpty(),
            liveWorkingGuard = liveWorkingGuard,
            botsFoldHold = botsFoldHold,
        ).also { projected ->
            lastPartition = projected.partition
            settleBotsFold(projected.partition.entries)
            maybeTriggerSavedLaunchReads(projected.partition.entries)
        }
    }.flowOn(computeDispatcher)

    private val terminalsAndSummaryFlow = combine(
        seams,
        liveTerminalsFlow,
        terminalCloser.state.map { it.closing }.distinctUntilChanged(),
    ) { seam, liveTerminals, closing ->
        (liveTerminals ?: seam.terminals)?.filterNot { it.key in closing } to seam.shellSummaryCounts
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
        started = pacer.whileVisible,
        initialValue = initialThreadsUiState(
            workspace = coreClient.workspace.value,
            filters = ThreadsFilterInputs(
                fleet = fleetSelectionStore.state,
                projectKey = filterStore.selectedProjectKey,
                tabFilter = tabFilterState.current,
                hubId = hubIdFlow.value,
                shelves = filterStore.shelfPreferences,
                settings = ThreadListSettingsStore.settings.value,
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
        search.open()
    }

    fun cancelSearch() = search.cancel()

    fun updateSearchQuery(query: String) = search.updateQuery(query)

    fun clearSearchQuery() = search.clearQuery()

    /** The Threads tab came on screen. Nothing is projected while no screen shows it. */
    fun screenShown() = pacer.screenShown()

    fun screenHidden() {
        pacer.screenHidden()
        botsFoldHold.forget()
    }

    /** Opens a draft of a new thread that works where [source] does, and settles its workspace with the host. */
    internal fun startThreadOnBranch(source: ThreadBranchDraft, store: NewTaskFlowStore, requestId: String) {
        source.writeTo(store, requestId)
        scope.launch { source.settleWorkspace(coreClient, store, requestId) }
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

    /** Projects again when a kept bot thread is due to leave. A fold that left opens closed (`BotCodingFold.tsx:46-47`). */
    private fun settleBotsFold(entries: List<ThreadListV2Entry>) {
        botsFoldRelease?.cancel()
        botsFoldRelease = botsFoldHold.nextReleaseMs?.let { waitMs ->
            scope.launch {
                delay(waitMs)
                partitionLocal.update { it.copy(botsFoldReleases = it.botsFoldReleases + 1) }
            }
        }
        if (partitionLocal.value.botsFoldExpanded && entries.none { it is ThreadListV2Entry.BotsFoldHeader }) {
            partitionLocal.update { it.copy(botsFoldExpanded = false) }
        }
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
        pacer.noteInteraction()
        scope.launch { applyActionFeedback(client.acknowledgeThreadWoke(threadId, clockEpochMs())) }
    }

    private fun runPriorityReadPlan(plan: PriorityReadPlan) {
        val client = listClient ?: return
        if (plan.markReadThreadIds.isEmpty() && plan.releaseKeys.isEmpty()) return
        pacer.noteInteraction()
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
                // Only the rows whose read failed come back; null: every read failed.
                val failedKeys = (result as? CoreActionResult.Rejected)?.failedThreadIds?.mapNotNullTo(HashSet()) { plan.restoreKeyByThreadId[it] }
                partitionLocal.update { state ->
                    val rolledBack = HashMap(state.priorityReleaseVersions)
                    for ((key, prev) in previousVersions) {
                        if (failedKeys != null && key !in failedKeys) continue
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
            if (!currentChrome.isSearchPending) search.search(currentChrome.searchQuery)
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
        pacer.noteInteraction()
        scope.launch { applyActionFeedback(coreClient.toggleThreadPin(threadId)) }
    }

    fun performRowAction(
        action: ThreadRowAction,
        entry: ThreadListV2Entry.ThreadRow,
        onCopyText: (String) -> Unit = {},
        onNewThreadOnBranch: ((environmentId: String, branch: String) -> Unit)? = null,
        onOpenThread: ((threadId: String) -> Unit)? = null,
    ) {
        pacer.noteInteraction()
        actionsController.performAction(
            action = action,
            entry = entry,
            metadata = metadataFlow.value[entry.thread.id],
            onCopyText = onCopyText,
            onNewThreadOnBranch = onNewThreadOnBranch,
            onOpenThread = onOpenThread,
        )
    }

    /** A change the person made elsewhere on this tab, such as a new pin order: its answer shows at once. */
    fun noteInteraction() = pacer.noteInteraction()

    fun submitRename(draftTitle: String) {
        pacer.noteInteraction()
        actionsController.submitRename(draftTitle)
    }

    fun dismissRename() = actionsController.dismissRename()

    fun confirmDelete() {
        pacer.noteInteraction()
        actionsController.confirmDelete()
    }

    fun dismissDelete() = actionsController.dismissDelete()

    fun submitCustomSnooze(wakeEpochMs: Long, wakeLabel: String? = null) {
        pacer.noteInteraction()
        actionsController.submitCustomSnooze(wakeEpochMs, wakeLabel)
    }

    fun dismissCustomSnooze() = actionsController.dismissCustomSnooze()

    fun undoLastAction() {
        pacer.noteInteraction()
        actionsController.undo()
    }

    fun dismissUndoNotice() = actionsController.dismissUndo()

    fun dismissActionAlert() = actionsController.dismissAlert()

    fun setRevealedSwipeRow(rowKey: String?) = actionsController.setRevealedSwipeRow(rowKey)

    fun setOpenMenuRow(rowKey: String?) = actionsController.setOpenMenuRow(rowKey)

    fun discardPendingDraft(draftKey: String) {
        pacer.noteInteraction()
        actionsController.discardPendingDraft(draftKey)
    }

    internal fun currentClockEpochMs(): Long = clockEpochMs()

    /** RN `HomeScreen.tsx:1048-1054` & `state/use-environment-pull-refresh.ts`. */
    fun pullRefresh() {
        if (chrome.value.isRefreshing) return
        pacer.noteInteraction()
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
