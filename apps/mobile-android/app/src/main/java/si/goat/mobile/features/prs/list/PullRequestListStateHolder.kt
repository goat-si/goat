package si.goat.mobile.features.prs.list

import si.goat.mobile.features.prs.data.PullRequestLiveSubscriptionStore
import si.goat.mobile.features.prs.data.PullRequestRefreshSignals
import si.goat.mobile.features.prs.data.recordChangedRefreshEpochs
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.supervisorScope
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestListEntry
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.RustWave2PrStoreAdapter
import java.util.concurrent.atomic.AtomicLong

/**
 * Plain-Kotlin state holder porting `usePullRequestList.ts`, `usePullRequestListControls.ts`,
 * and `PullRequestsScreen.tsx` state orchestration.
 */
class PullRequestListStateHolder(
    private val coreClient: GoatCoreClient,
    private val preferencesStore: PullRequestListPreferencesStore,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
    private val diskCache: PullRequestListDiskCache? = PullRequestListDiskCache.attachedTo(coreClient),
) {
    private val _uiState = MutableStateFlow(PullRequestListUiState())
    val uiState: StateFlow<PullRequestListUiState> = _uiState.asStateFlow()
    internal val prStore: RustWave2PrStoreAdapter = RustWave2PrStoreAdapter.create()
    private val storeSeq = AtomicLong(1L)
    private val scopeGeneration = AtomicLong(0L)
    private val loadMoreGeneration = AtomicLong(0L)
    private val statsGeneration = AtomicLong(0L)

    private var started = false
    private var environmentsLoaded = false
    private var environmentsError: String? = null
    private var environments: List<PullRequestEnvironment> = emptyList()
    private var prefsState: PullRequestListPreferencesState = preferencesStore.state.value

    private var searchOpen = false
    private var typedQuery = ""
    private var debouncedQuery = ""
    private var debounceJob: Job? = null

    private var activeScopeKey = ""
    private var loadJob: Job? = null
    private var refreshJob: Job? = null
    private var loadMoreJob: Job? = null
    private var statsJob: Job? = null
    private var liveSubscriptionJob: Job? = null
    private var liveEpochsSeeded = false
    private val seenRefreshEpochByEnv = mutableMapOf<String, Long>()
    private var actionPending = false

    private val pagesByEnv = LinkedHashMap<String, PullRequestListPages>()
    private val errorsByEnv = LinkedHashMap<String, EnvironmentPullRequestListError>()
    private val statsCacheByEnv = LinkedHashMap<String, PullRequestStatsCache>()
    private val knownProjects = LinkedHashMap<String, PullRequestProjectOption>()
    private val stateMutex = Mutex()
    private var facetMemory = FacetMemory()
    private var selectedSavedViewId: String? = null
    private var savedViewsBusy = false
    private var isPending = true
    private var refreshing = false
    private var loadingMore = false
    private var loadMoreError: String? = null
    private var busyRowKey: String? = null
    private var actionError: Pair<String, String>? = null
    private var savedViewAlert: Pair<String, String>? = null

    fun start() {
        if (started) return
        started = true
        scope.launch(dispatcher) {
            preferencesStore.state.collect { next ->
                val prevPrefs = prefsState.preferences
                prefsState = next
                if (environmentsLoaded && prevPrefs != next.preferences) {
                    reloadForCurrentScope(resetPages = true)
                } else {
                    publish()
                }
            }
        }
        scope.launch(dispatcher) {
            refreshEnvironmentsAndReload()
        }
        // S7-10: react to fleet/host connection changes so newly connected/disconnected environments update live.
        scope.launch(dispatcher) {
            coreClient.workspace
                .map { ws -> ws.hosts.map { it.id to it.isOnline }.sortedBy { it.first } }
                .distinctUntilChanged()
                .drop(1)
                .collect {
                    if (environmentsLoaded) {
                        refreshEnvironmentsAndReload()
                    }
                }
        }
        // A write elsewhere (merge, close, edit, review) changes rows this list shows.
        scope.launch(dispatcher) {
            PullRequestRefreshSignals.anyChange.collect { if (environmentsLoaded) reloadForCurrentScope(resetPages = true) }
        }
        startLiveSubscriptions()
    }

    fun startLiveSubscriptions() {
        if (liveSubscriptionJob?.isActive == true) return
        if (!liveEpochsSeeded) {
            seenRefreshEpochByEnv.putAll(PullRequestLiveSubscriptionStore.refreshEpochByEnv.value)
            liveEpochsSeeded = true
        }
        liveSubscriptionJob = scope.launch(dispatcher) {
            PullRequestLiveSubscriptionStore.refreshEpochByEnv.collect { epochs ->
                val targetEnvs = environments.mapTo(mutableSetOf()) { it.id }
                if (recordChangedRefreshEpochs(epochs, targetEnvs, seenRefreshEpochByEnv) && environmentsLoaded) {
                    reloadForCurrentScope(resetPages = true)
                }
            }
        }
    }

    fun stopLiveSubscriptions() { liveSubscriptionJob?.cancel(); liveSubscriptionJob = null }

    private suspend fun refreshEnvironmentsAndReload() {
        when (val res = coreClient.loadPullRequestEnvironments()) {
            is CoreValueResult.Success -> {
                environments = res.value.sortedBy { it.id }
                environmentsError = null
            }
            is CoreValueResult.Failure -> {
                environments = emptyList()
                environmentsError = res.message
            }
        }
        environmentsLoaded = true
        reloadForCurrentScope(resetPages = true)
    }

    fun resolveOpenTarget(target: si.goat.mobile.features.prs.data.PullRequestTarget): si.goat.mobile.features.prs.data.PullRequestTarget =
        PullRequestEnvironmentFallbackResolver.resolveFallbackTarget(
            target = target,
            catalog = coreClient.newTaskCatalog.value,
            prEnvironments = environments,
            extraProjects = knownProjects.values.toList(),
        ) ?: target

    fun setEnvironmentId(environmentId: String?) {
        scope.launch(dispatcher) {
            preferencesStore.updateListFilters { it.copy(environmentId = environmentId) }
        }
    }

    fun updateControls(next: PullRequestListControls) {
        val envId = resolvedEnvironmentId()
        val current = currentControls(envId)
        val activeTyped = if (searchOpen) typedQuery else ""
        val change = PullRequestQuery.applyFilterChange(activeTyped, current.filters, next.filters)
        if (change.query != activeTyped) {
            typedQuery = change.query
            debouncedQuery = change.query.trim()
            debounceJob?.cancel()
        }
        val updatedControls = next.copy(filters = change.filters)
        scope.launch(dispatcher) {
            preferencesStore.updateListFilters { prefs ->
                prefs.copy(controls = prefs.controls + (envId.orEmpty() to updatedControls))
            }
        }
    }

    fun resetFilters(includeEnvironment: Boolean) {
        val envId = resolvedEnvironmentId()
        scope.launch(dispatcher) {
            preferencesStore.updateListFilters { prefs ->
                val targetEnv = if (includeEnvironment) null else envId
                prefs.copy(
                    environmentId = targetEnv,
                    controls = prefs.controls + (targetEnv.orEmpty() to DEFAULT_PR_LIST_CONTROLS),
                )
            }
        }
    }

    fun openSearch() {
        if (searchOpen) return
        searchOpen = true
        publish()
    }

    fun closeSearch() {
        if (!searchOpen && typedQuery.isEmpty()) return
        searchOpen = false
        typedQuery = ""
        val queryChanged = debouncedQuery.isNotEmpty()
        debouncedQuery = ""
        debounceJob?.cancel()
        if (queryChanged) reloadForCurrentScope(resetPages = true) else publish()
    }

    fun updateQuery(next: String) {
        typedQuery = next.take(PULL_REQUEST_VIEW_FIELD_MAX_LENGTH)
        debounceJob?.cancel()
        publish()
        debounceJob = scope.launch(dispatcher) {
            delay(SEARCH_DEBOUNCE_MS)
            val trimmed = typedQuery.trim()
            if (trimmed != debouncedQuery) {
                debouncedQuery = trimmed
                reloadForCurrentScope(resetPages = true)
            }
        }
    }

    fun clearQuery() = updateQuery("")

    /** Pull-to-refresh: calls `invalidatePullRequests` on each connected target, then reloads. */
    fun refresh() {
        if (refreshing || !environmentsLoaded) return
        val targets = currentTargets()
        if (targets.isEmpty()) return
        loadJob?.cancel()
        loadMoreJob?.cancel()
        statsJob?.cancel()
        refreshJob?.cancel()
        val gen = scopeGeneration.incrementAndGet()
        loadMoreGeneration.incrementAndGet()
        statsGeneration.incrementAndGet()
        loadMoreError = null
        loadingMore = false
        refreshing = true
        val scopeKey = activeScopeKey
        publish()
        refreshJob = scope.launch(dispatcher) {
            try {
                val connected = targets.filter { it.environment.connected }
                val semaphore = Semaphore(MAX_CONCURRENT_HOST_RPCS)
                supervisorScope {
                    connected.map { target ->
                        async {
                            semaphore.withPermit {
                                try {
                                    coreClient.invalidatePullRequests(target.environment.id, ref = null)
                                } catch (cancelled: CancellationException) {
                                    throw cancelled
                                } catch (_: Throwable) {
                                    // Still attempt listPullRequests / isolate invalidate failure to this host.
                                }
                                val response = listSafely(target.environment.id, target.input, "Couldn't load pull requests.")
                                stateMutex.withLock {
                                    if (gen == scopeGeneration.get() && activeScopeKey == scopeKey) {
                                        applyTargetResponse(target, response, resetExisting = true)
                                        if (response is CoreValueResult.Success && response.value.entries.isNotEmpty()) {
                                            isPending = false
                                        }
                                        publish()
                                    }
                                }
                            }
                        }
                    }.awaitAll()
                }
                if (gen == scopeGeneration.get() && activeScopeKey == scopeKey) {
                    stateMutex.withLock {
                        if (gen == scopeGeneration.get() && activeScopeKey == scopeKey) {
                            refreshing = false
                            isPending = false
                            publish()
                        }
                    }
                    hydrateVisibleStats(_uiState.value.entries.take(INITIAL_STATS_WINDOW))
                }
            } finally {
                withContext(NonCancellable) {
                    stateMutex.withLock {
                        if (gen == scopeGeneration.get() && activeScopeKey == scopeKey && (refreshing || isPending)) {
                            refreshing = false
                            isPending = false
                            publish()
                        }
                    }
                }
            }
        }
    }

    fun loadMore(retry: Boolean = false) {
        if (loadingMore || refreshing || (!retry && loadMoreError != null)) return
        val continuations = currentTargets().filter { it.environment.connected }.mapNotNull { target ->
            val pages = pagesByEnv[target.environment.id] ?: return@mapNotNull null
            val nextInput = PullRequestListLogic.nextPullRequestListInput(pages, target.input) ?: return@mapNotNull null
            Triple(target, pages, nextInput)
        }
        if (continuations.isEmpty()) return
        val scopeKey = activeScopeKey
        val scopeGen = scopeGeneration.get()
        val gen = loadMoreGeneration.incrementAndGet()
        loadingMore = true
        loadMoreError = null
        publish()
        loadMoreJob?.cancel()
        loadMoreJob = scope.launch(dispatcher) {
            try {
                val errors = mutableListOf<String>()
                val semaphore = Semaphore(MAX_CONCURRENT_HOST_RPCS)
                supervisorScope {
                    continuations.map { ctx ->
                        async {
                            semaphore.withPermit {
                                val response = listSafely(ctx.first.environment.id, ctx.third, "Couldn't load more pull requests.")
                                stateMutex.withLock {
                                    if (scopeGen != scopeGeneration.get() || gen != loadMoreGeneration.get() || activeScopeKey != scopeKey) {
                                        return@withLock
                                    }
                                    val (target, pages, nextInput) = ctx
                                    when (response) {
                                        is CoreValueResult.Failure -> errors.add(response.message)
                                        is CoreValueResult.Success -> {
                                            if (response.value.errors.isNotEmpty()) {
                                                errors.add(response.value.errors.joinToString("\n") { it.message })
                                            } else {
                                                val currentPages = pagesByEnv[target.environment.id] ?: pages
                                                val nextPages = PullRequestListLogic.appendPullRequestListPage(currentPages, response.value, nextInput)
                                                pagesByEnv[target.environment.id] = nextPages
                                                recordStatsTimestamps(target.environment.id, nextPages.entries)
                                                recordKnownProjects(target.environment.id, nextPages.entries)
                                                if (
                                                    !nextInput.cursors.isNullOrEmpty() &&
                                                    nextPages.nextCursors.isNotEmpty() &&
                                                    nextInput.cursors == nextPages.nextCursors
                                                ) {
                                                    errors.add("Couldn't advance the list. Try again.")
                                                }
                                            }
                                        }
                                    }
                                    publish()
                                }
                            }
                        }
                    }.awaitAll()
                }
                if (scopeGen == scopeGeneration.get() && gen == loadMoreGeneration.get() && activeScopeKey == scopeKey) {
                    stateMutex.withLock {
                        if (scopeGen == scopeGeneration.get() && gen == loadMoreGeneration.get() && activeScopeKey == scopeKey) {
                            loadingMore = false
                            loadMoreError = errors.joinToString("\n").ifEmpty { null }
                            publish()
                        }
                    }
                }
            } finally {
                withContext(NonCancellable) {
                    stateMutex.withLock {
                        if (scopeGen == scopeGeneration.get() && gen == loadMoreGeneration.get() && activeScopeKey == scopeKey && loadingMore) {
                            loadingMore = false
                            publish()
                        }
                    }
                }
            }
        }
    }

    fun onVisibleEntriesChanged(visible: List<EnvironmentPullRequestListEntry>) {
        hydrateVisibleStats(visible)
    }

    suspend fun applySavedView(view: PullRequestSavedView): Boolean {
        savedViewsBusy = true
        publish()
        val result = preferencesStore.applySavedView(view)
        savedViewsBusy = false
        if (result.isFailure) {
            savedViewAlert = "Could not apply PR view" to "The device could not save your filters. Try again."
            publish()
            return false
        }
        selectedSavedViewId = view.id
        val trimmed = view.query.trim()
        searchOpen = trimmed.isNotEmpty()
        typedQuery = trimmed
        debouncedQuery = trimmed
        debounceJob?.cancel()
        reloadForCurrentScope(resetPages = true)
        return true
    }

    suspend fun saveCurrentView(rawName: String): String? {
        val error = pullRequestViewNameError(rawName, prefsState.savedViews)
        if (error != null) return error
        val id = UUID.randomUUID().toString()
        val viewScope = currentViewScope()
        val newView = PullRequestSavedView(id, rawName.trim(), viewScope.environmentId, viewScope.controls, viewScope.query)
        if (persistSavedViews { it + newView }) {
            selectedSavedViewId = id
            publish()
        }
        return null
    }

    suspend fun renameSavedView(view: PullRequestSavedView, rawName: String): String? {
        val error = pullRequestViewNameError(rawName, prefsState.savedViews, editingId = view.id)
        if (error != null) return error
        val trimmed = rawName.trim()
        if (persistSavedViews { cur -> cur.map { if (it.id == view.id) it.copy(name = trimmed) else it } }) {
            selectedSavedViewId = view.id
            publish()
        }
        return null
    }

    suspend fun updateSavedView(view: PullRequestSavedView) {
        val viewScope = currentViewScope()
        persistSavedViews { cur ->
            cur.map {
                if (it.id == view.id) {
                    it.copy(environmentId = viewScope.environmentId, controls = viewScope.controls, query = viewScope.query)
                } else {
                    it
                }
            }
        }
    }

    suspend fun deleteSavedView(view: PullRequestSavedView) {
        if (persistSavedViews { cur -> cur.filterNot { it.id == view.id } } && selectedSavedViewId == view.id) {
            selectedSavedViewId = null
            publish()
        }
    }

    suspend fun clearUnreadableSavedViews() {
        if (persistSavedViews { emptyList() }) {
            selectedSavedViewId = null
            publish()
        }
    }

    fun dismissSavedViewAlert() {
        savedViewAlert = null
        publish()
    }

    fun dismissActionError() {
        actionError = null
        publish()
    }

    fun quickActionsFor(
        item: EnvironmentPullRequestListEntry,
        canOpenDetail: Boolean,
        canOpenReviewers: Boolean,
    ): List<PullRequestRowQuickAction> =
        PullRequestListActions.quickActionsFor(item, environments, canOpenDetail, canOpenReviewers)

    fun performStateAction(item: EnvironmentPullRequestListEntry, action: PullRequestAction) {
        if (actionPending) return
        val terminology = ChangeRequestTerminology.forProvider(item.entry.provider)
        actionPending = true
        busyRowKey = PullRequestListLogic.scopedPullRequestListKey(item)
        publish()
        scope.launch(dispatcher) {
            val env = environments.firstOrNull { it.id == item.environmentId }
            val outcome = PullRequestListActions.executeStateAction(coreClient, env, item, action)
            if (outcome.isSuccess) {
                pagesByEnv[item.environmentId]?.let { pages ->
                    pagesByEnv[item.environmentId] = PullRequestListLogic.patchPullRequestListEntry(
                        pages = pages,
                        target = item.entry,
                        observedAt = System.currentTimeMillis(),
                    ) { row ->
                        when (action) {
                            PullRequestAction.CLOSE -> row.copy(state = PullRequestState.CLOSED)
                            PullRequestAction.REOPEN -> row.copy(state = PullRequestState.OPEN)
                            PullRequestAction.DRAFT -> row.copy(isDraft = true)
                            PullRequestAction.READY -> row.copy(isDraft = false)
                            else -> row
                        }
                    }
                }
                publish()
                reloadForCurrentScope(resetPages = false)
            } else {
                actionError = "Couldn't update this ${terminology.singular}" to
                    (outcome.exceptionOrNull()?.message ?: "Try again.")
            }
            actionPending = false
            busyRowKey = null
            publish()
        }
    }

    suspend fun verifyRequestReviewAvailable(item: EnvironmentPullRequestListEntry): Boolean {
        if (actionPending) return false
        val terminology = ChangeRequestTerminology.forProvider(item.entry.provider)
        actionPending = true
        busyRowKey = PullRequestListLogic.scopedPullRequestListKey(item)
        publish()
        val env = environments.firstOrNull { it.id == item.environmentId }
        val outcome = PullRequestListActions.verifyRequestReview(coreClient, env, item)
        if (outcome.isFailure) {
            actionError = "Couldn't update this ${terminology.singular}" to
                (outcome.exceptionOrNull()?.message ?: "Try again.")
        }
        actionPending = false
        busyRowKey = null
        publish()
        return outcome.isSuccess
    }

    private fun currentViewScope(): PullRequestSavedViewScope {
        val envId = resolvedEnvironmentId()
        return PullRequestSavedViewScope(envId, currentControls(envId), if (searchOpen) typedQuery else "")
    }

    private suspend fun persistSavedViews(
        transform: (List<PullRequestSavedView>) -> List<PullRequestSavedView>,
    ): Boolean {
        savedViewsBusy = true
        publish()
        val result = preferencesStore.updateSavedViews(transform)
        savedViewsBusy = false
        if (result.isFailure) {
            savedViewAlert = "Could not save PR views" to "The device could not save your views. Try again."
            publish()
            return false
        }
        publish()
        return true
    }

    private fun reloadForCurrentScope(resetPages: Boolean) {
        val targets = currentTargets()
        val newScopeKey = targets.joinToString("|") { "${it.environment.id}:${it.input}" }
        val scopeChanged = newScopeKey != activeScopeKey
        activeScopeKey = newScopeKey
        loadJob?.cancel()
        loadMoreJob?.cancel()
        refreshJob?.cancel()
        statsJob?.cancel()
        val gen = scopeGeneration.incrementAndGet()
        loadMoreGeneration.incrementAndGet()
        statsGeneration.incrementAndGet()
        loadingMore = false
        loadMoreError = null
        refreshing = false
        if (resetPages || scopeChanged) {
            pagesByEnv.clear()
            errorsByEnv.clear()
        }
        val connectedTargets = targets.filter { it.environment.connected }
        if (targets.isEmpty() || (connectedTargets.isEmpty() && diskCache == null)) {
            isPending = false
            publish()
            return
        }
        isPending = pagesByEnv.isEmpty()
        publish()
        loadJob = scope.launch(dispatcher) {
            try {
                showSavedPages(targets, gen)
                val semaphore = Semaphore(MAX_CONCURRENT_HOST_RPCS)
                supervisorScope {
                    connectedTargets.map { target ->
                        async {
                            semaphore.withPermit {
                                val response = listSafely(target.environment.id, target.input, "Couldn't load pull requests.")
                                stateMutex.withLock {
                                    if (gen == scopeGeneration.get() && activeScopeKey == newScopeKey) {
                                        applyTargetResponse(target, response, resetExisting = resetPages)
                                        if (response is CoreValueResult.Success && response.value.entries.isNotEmpty()) {
                                            isPending = false
                                        }
                                        publish()
                                    }
                                }
                            }
                        }
                    }.awaitAll()
                }
                if (gen == scopeGeneration.get() && activeScopeKey == newScopeKey) {
                    stateMutex.withLock {
                        if (gen == scopeGeneration.get() && activeScopeKey == newScopeKey) {
                            isPending = false
                            publish()
                        }
                    }
                    hydrateVisibleStats(_uiState.value.entries.take(INITIAL_STATS_WINDOW))
                }
            } finally {
                withContext(NonCancellable) {
                    stateMutex.withLock {
                        if (gen == scopeGeneration.get() && activeScopeKey == newScopeKey && isPending) {
                            isPending = false
                            publish()
                        }
                    }
                }
            }
        }
    }

    private suspend fun listSafely(
        environmentId: String,
        input: PullRequestListInput,
        fallbackMessage: String,
    ): CoreValueResult<PullRequestListResult> = try {
        coreClient.listPullRequests(environmentId, input)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        CoreValueResult.Failure(error.message?.takeIf { it.isNotBlank() } ?: fallbackMessage)
    }

    /** Fills machines without rows from the lists saved on this device; a host's answer replaces its saved page. */
    private suspend fun showSavedPages(targets: List<PullRequestListTarget>, gen: Long) {
        val cache = diskCache ?: return
        for (target in targets.filter { it.environment.id !in pagesByEnv }) {
            val saved = cache.load(target.environment.id, target.input) ?: continue
            stateMutex.withLock {
                if (gen != scopeGeneration.get()) return
                pagesByEnv[target.environment.id] = PullRequestListLogic.pullRequestListHead(null, saved)
                recordKnownProjects(target.environment.id, saved.entries)
                if (saved.entries.isNotEmpty()) isPending = false
                publish()
            }
        }
    }

    private fun applyTargetResponse(
        target: PullRequestListTarget,
        response: CoreValueResult<PullRequestListResult>,
        resetExisting: Boolean,
    ) {
        val environmentId = target.environment.id
        when (response) {
            is CoreValueResult.Success -> {
                diskCache?.let { cache -> scope.launch(dispatcher) { cache.save(environmentId, target.input, response.value) } }
                errorsByEnv.remove(environmentId)
                val previous = if (resetExisting) null else pagesByEnv[environmentId]
                val next = PullRequestListLogic.pullRequestListHead(previous, response.value)
                pagesByEnv[environmentId] = next
                val seq = storeSeq.getAndIncrement()
                next.entries.forEach { prStore.upsertListEntry(it, seq) }
                recordStatsTimestamps(environmentId, next.entries)
                recordKnownProjects(environmentId, next.entries)
            }
            is CoreValueResult.Failure -> {
                if (diskCache != null && PullRequestListDiskCache.isReadRefusal(response.message)) {
                    pagesByEnv.remove(environmentId)
                    scope.launch(dispatcher) { diskCache.forget(environmentId) }
                }
                errorsByEnv[environmentId] = EnvironmentPullRequestListError(
                    environmentId = environmentId,
                    projectTitle = "",
                    message = response.message,
                    unreachable = response.isUnavailable,
                )
            }
        }
    }

    private fun recordStatsTimestamps(environmentId: String, entries: List<PullRequestListEntry>) {
        val current = statsCacheByEnv[environmentId] ?: PullRequestStatsCache()
        statsCacheByEnv[environmentId] = PullRequestListLogic.withListedPullRequests(current, entries)
    }

    private fun recordKnownProjects(environmentId: String, entries: List<PullRequestListEntry>) {
        for (entry in entries) {
            val key = "$environmentId:${entry.projectId}"
            if (!knownProjects.containsKey(key)) {
                knownProjects[key] = PullRequestProjectOption(
                    id = entry.projectId,
                    title = entry.projectTitle,
                    environmentId = environmentId,
                    canonicalRepoKey = "${entry.host}/${entry.repository}",
                )
            }
        }
    }

    private fun hydrateVisibleStats(visible: List<EnvironmentPullRequestListEntry>) {
        val byEnv = visible
            .filter { it.entry.additions + it.entry.deletions == 0 }
            .groupBy { it.environmentId }
            .filterKeys { envId -> environments.any { it.id == envId && it.connected } }
        if (byEnv.isEmpty()) return
        val scopeKey = activeScopeKey
        val scopeGen = scopeGeneration.get()
        val gen = statsGeneration.incrementAndGet()
        statsJob?.cancel()
        statsJob = scope.launch(dispatcher) {
            val semaphore = Semaphore(MAX_CONCURRENT_HOST_RPCS)
            supervisorScope {
                byEnv.entries.map { (envId, rows) ->
                    async {
                        semaphore.withPermit {
                            val refs = rows.map {
                                PullRequestRef(envId, it.entry.projectId, it.entry.repository, it.entry.number, it.entry.host)
                            }
                            val res = try {
                                coreClient.loadPullRequestListStats(envId, refs)
                            } catch (cancelled: CancellationException) {
                                throw cancelled
                            } catch (_: Throwable) {
                                return@withPermit
                            }
                            if (res is CoreValueResult.Success && res.value.isNotEmpty()) {
                                stateMutex.withLock {
                                    if (scopeGen == scopeGeneration.get() && gen == statsGeneration.get() && activeScopeKey == scopeKey) {
                                        val current = statsCacheByEnv[envId] ?: PullRequestStatsCache()
                                        statsCacheByEnv[envId] = PullRequestListLogic.withAnsweredPullRequestStats(current, res.value)
                                        publish()
                                    }
                                }
                            }
                        }
                    }
                }.awaitAll()
            }
        }
    }

    private fun resolvedEnvironmentId(): String? {
        val saved = prefsState.preferences.environmentId
        return if (saved != null && environments.any { it.id == saved }) saved else null
    }

    private fun currentControls(environmentId: String?): PullRequestListControls {
        val saved = prefsState.preferences.controlsFor(environmentId)
        return PullRequestListLogic.withoutScratchProjectScope(saved, knownProjects.values.toList())
    }

    private fun currentTargets(): List<PullRequestListTarget> {
        val envId = resolvedEnvironmentId()
        val controls = currentControls(envId)
        val input = PullRequestListLogic.pullRequestListInput(controls, if (searchOpen) debouncedQuery else "")
        return environments
            .filter { (envId == null || it.id == envId) && (controls.projectEnvironmentId == null || it.id == controls.projectEnvironmentId) }
            .sortedBy { it.id }
            .map { PullRequestListTarget(it, input) }
    }

    private fun publish() {
        val envId = resolvedEnvironmentId()
        val projected = projectPullRequestListUiState(
            environments = environments, environmentsError = environmentsError,
            selectedEnvironmentId = envId, controls = currentControls(envId), targets = currentTargets(),
            pagesByEnv = pagesByEnv, errorsByEnv = errorsByEnv, statsCacheByEnv = statsCacheByEnv,
            knownProjects = knownProjects.values, previousFacets = facetMemory, prefsState = prefsState,
            previousSelectedSavedViewId = selectedSavedViewId, searchOpen = searchOpen,
            typedQuery = typedQuery, debouncedQuery = debouncedQuery, savedViewsBusy = savedViewsBusy,
            isPending = isPending, refreshing = refreshing, loadingMore = loadingMore,
            loadMoreError = loadMoreError, busyRowKey = busyRowKey, actionError = actionError,
            savedViewAlert = savedViewAlert,
        )
        facetMemory = projected.facetMemory
        selectedSavedViewId = projected.selectedSavedViewId
        _uiState.value = projected.uiState
    }

    companion object {
        private const val SEARCH_DEBOUNCE_MS = 180L
        private const val INITIAL_STATS_WINDOW = 8
        private const val MAX_CONCURRENT_HOST_RPCS = 4
    }
}
