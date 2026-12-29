package si.goat.mobile.features.threads.list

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
import kotlinx.coroutines.flow.dropWhile
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectThreadListUniFfi
import si.goat.mobile.core.ffi.RustThreadOrder
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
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
import si.goat.mobile.features.threads.launched.LaunchedSheets
import si.goat.mobile.features.threads.launched.LaunchedThreadsClient
import si.goat.mobile.features.threads.launched.ThreadsOnThisPhone
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.liveview.LiveViewHostRpc

internal const val THREADS_SEARCH_DEBOUNCE_MS = 250L

internal data class ThreadsSeamReloadKey(
    val connectedEnvironmentId: String?,
    val isOffline: Boolean,
    val hostConnectivity: List<Pair<String, Boolean>>,
) {
    companion object {
        fun from(snapshot: WorkspaceSnapshot): ThreadsSeamReloadKey = ThreadsSeamReloadKey(
            connectedEnvironmentId = (snapshot.connectionState as? CoreConnectionState.Connected)?.environmentId,
            isOffline = snapshot.isOffline,
            hostConnectivity = snapshot.hosts.map { it.id to it.isOnline },
        )
    }
}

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
    /** Puts threads under their projects. Without it there is no project view to choose. */
    private val projectSections: ProjectSectionsSource? = if (DirectThreadListUniFfi.hasProjectSections) SharedProjectSections() else null,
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
    private val launchedFlow: StateFlow<LaunchedThreadsClient?> = listClient?.launchedThreads ?: MutableStateFlow(null)

    private val threadsOnThisPhone = listClient?.let(::ThreadsOnThisPhone)
    private fun launched(): LaunchedThreadsClient? = launchedFlow.value ?: threadsOnThisPhone

    /** The sheets over the list: the threads of a coordinator, and an external job. */
    internal val sheets = LaunchedSheets(::launched, scope, clockEpochMs)
    private val priorityReads = ThreadsPriorityReads(scope, ::launched, partitionLocal, clockEpochMs, ::applyActionFeedback)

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
        launchedFlow.launchedSlices(),
        listClient?.mainListFill ?: MutableStateFlow(MainListFill()),
    ) { metadata, drafts, projects, launched, fill ->
        ThreadsPartitionSeamInputs(metadata, drafts, projects, launched, fill)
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
            seamInputs = inputs.seams.copy(metadata = metadataFlow.value, launched = inputs.seams.launched.keepingRowsOf(lastPartition)),
            hasPrioritySeam = listClient != null,
            availableActionCalls = actionsController.availableActionCalls,
            nowEpochMs = clockEpochMs(),
            projectOptionsCache = projectOptionsCache,
            holdTracker = priorityHoldTracker,
            wireLaunchPageSources = listClient?.currentLaunchPageSources().orEmpty(),
            liveWorkingGuard = liveWorkingGuard,
            botsFoldHold = botsFoldHold,
            projectSections = projectSections,
            homeId = hubIdFlow.value,
        ).also { projected ->
            lastPartition = projected.partition
            keepClosedProjects(projected.partition)
            settleBotsFold(projected.partition.entries)
            sheets.onList(projected.listedThreads())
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
        if (listClient != null) {
            // The first load below covers this version. One that came before the collector began is still a new one.
            val first = listClient.projectsVersion.value
            scope.launch { listClient.projectsVersion.dropWhile { it == first }.collectLatest { reloadProjects() } }
        }
        scope.launch {
            coreClient.workspace
                .map(ThreadsSeamReloadKey::from)
                .distinctUntilChanged()
                .collectLatest {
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

    fun setThreadOrder(order: RustThreadOrder) = filterStore.setThreadOrder(order)

    val canListByProject: Boolean get() = projectSections != null

    fun setByProject(byProject: Boolean) = filterStore.setByProject(byProject)

    /** A closed project starts short again when it is opened (web ThreadSidebarProjectsView.tsx). */
    internal fun toggleProject(header: ThreadListV2Entry.ProjectHeader) {
        val closed = lastPartition.closedProjects ?: return
        partitionLocal.update { it.copy(projectLimits = it.projectLimits - header.sectionKey) }
        filterStore.setClosedProjects(if (header.sectionKey in closed) closed - header.sectionKey else closed + header.sectionKey)
        if (!header.expanded && header.isAtLeast && header.groupIds.isNotEmpty()) listClient?.fillMore(header.groupIds)
    }

    internal fun showMoreOfProject(row: ThreadListV2Entry.ProjectMoreRow) {
        val more = ProjectMore.of(row)
        if (more.retries) listClient?.retryFill()
        if (more.addsRows) partitionLocal.update {
            it.copy(projectLimits = it.projectLimits + (row.sectionKey to (it.projectLimits[row.sectionKey] ?: THREAD_LIST_V2_SETTLED_INITIAL_COUNT) + PROJECT_THREAD_PAGE_COUNT))
        }
        more.reads?.let { listClient?.fillMore(it) }
    }

    internal fun showLessOfProject(sectionKey: String) = partitionLocal.update { it.copy(projectLimits = it.projectLimits - sectionKey) }

    /** The projects a long list closed at first stay closed while threads come in and the projects change places. */
    private fun keepClosedProjects(list: ThreadListV2PartitionResult) {
        if (filterStore.shelfPreferences.closedProjects == null) list.closedProjects?.takeIf { it.isNotEmpty() }?.let(filterStore::setClosedProjects)
    }

    /** RN `HomeScreen.tsx:644-646` (R5-05): collapsing Settled resets settled paging to initial count. */
    fun toggleSettledShelf() {
        val prefs = filterStore.shelfPreferences
        if (!prefs.preferencesLoaded) return
        if (prefs.settledShelfExpanded) resetSettledPaging()
        else if (lastPartition.settledTotalCount < THREAD_LIST_V2_SETTLED_INITIAL_COUNT) fillMore()
        filterStore.toggleSettledShelf()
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

    fun markAllPriorityRead() = runPriorityReadPlan(lastPartition.priorityMarkAllPlan)

    fun clearReadPriority() = runPriorityReadPlan(lastPartition.priorityClearReadPlan)

    fun acknowledgeThreadWoke(threadId: String) {
        val reads = sheets.noteRead(threadId)
        pacer.noteInteraction()
        scope.launch { for (read in reads) applyActionFeedback(read.send(clockEpochMs())) }
    }

    private fun runPriorityReadPlan(plan: PriorityReadPlan) {
        if (!plan.hasReads && plan.releaseKeys.isEmpty()) return
        pacer.noteInteraction()
        priorityReads.run(plan)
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
        if (listClient?.mainListFill?.value?.isActive == true && current.indexHasMore != true && !coreClient.workspace.value.threadPagination.hasMore) {
            loadMoreOfFill()
            return
        }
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

    /** The computers count their threads: more rows of what is here, and the next page where that ends. */
    private fun loadMoreOfFill() {
        val list = lastPartition
        if (list.hiddenSettledCount == 0 && list.fill.hasFailed) {
            listClient?.retryFill()
            return
        }
        partitionLocal.update { it.copy(settledLimit = it.settledLimit + PROJECT_THREAD_PAGE_COUNT) }
        if (list.hiddenSettledCount < PROJECT_THREAD_PAGE_COUNT) fillMore()
    }

    private fun fillMore() {
        if (lastPartition.fill.canLoadMore) listClient?.fillMore(lastPartition.fill.groupIds)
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
        val pinnedMove = if ((action == ThreadRowAction.MoveUp || action == ThreadRowAction.MoveDown) && entry.thread.isPinned) {
            val state = uiState.value
            pinnedRowMove(state.listItems, state.allThreads, state.metadataByThreadId, ThreadHostAccessStore.snapshot.value)
        } else {
            null
        }
        actionsController.performAction(
            action = action,
            entry = entry,
            metadata = metadataFlow.value[entry.thread.id],
            onCopyText = onCopyText,
            onNewThreadOnBranch = onNewThreadOnBranch,
            onOpenThread = onOpenThread,
            pinnedMove = pinnedMove,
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

    private suspend fun reloadProjects() {
        val loaded = (coreClient.loadPaletteProjects() as? CoreValueResult.Success)?.value.orEmpty()
        seams.update { if (it.projects == loaded) it else it.copy(projects = loaded) }
    }

    private suspend fun reloadClientSeams() {
        // The rest waits for answers of the computers, and the projects are here already.
        reloadProjects()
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
        seams.update { it.copy(terminals = loadedTerminals, shellSummaryCounts = loadedSummary) }
    }
}
