package si.goat.mobile.features.usage

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import java.time.ZoneId
import java.util.UUID
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.supervisorScope
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.loadScopedUsageLedger
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

sealed interface UsageScope {
    data object Connected : UsageScope
    data object Fleet : UsageScope
    data class Machine(val nodeId: String, val name: String) : UsageScope
}

enum class UsageContentPhase {
    LOADING,
    READY,
    EMPTY_MESSAGE,
    ERROR_MESSAGE,
}

data class UsageScreenUiState(
    val tab: UsageTab = UsageTab.LIMITS,
    val availableTabs: List<UsageTab> = listOf(UsageTab.LIMITS, UsageTab.USAGE),
    val range: UsageRange = UsageRange.DAYS_7,
    val metric: UsageMetric = UsageMetric.TOKENS,
    val chartKind: UsageChartKind = UsageChartKind.BAR,
    val longRangeView: UsageLongRangeView = UsageLongRangeView.HEATMAP,
    val selectedColumnKey: String? = null,
    val selectedHeatmapDay: String? = null,
    val selectedEnvironmentIds: Set<String>? = null,
    val scope: UsageScope = UsageScope.Connected,
    val snapshot: UsageSnapshotData? = null,
    val scopedLedger: ScopedUsageLedgerData? = null,
    val isLoading: Boolean = false,
    val isSummaryRefreshing: Boolean = false,
    val isScopedRefreshing: Boolean = false,
    val isNotAttached: Boolean = false,
    val errorMessage: String? = null,
    val scopedErrorMessage: String? = null,
    val resettingAccountKey: String? = null,
    val resetCreditFeedback: String? = null,
    val resetCreditIsError: Boolean = false,
    val enablingCursorEnvId: String? = null,
    val nowEpochMs: Long = 0L,
    val zoneId: ZoneId = ZoneId.of("UTC"),
) {
    val environments: List<UsageEnvironmentSummary>
        get() = snapshot?.environments.orEmpty()

    val visiblePeers: List<UsagePeerMachine>
        get() {
            val peers = snapshot?.peers.orEmpty()
            return when (val currentScope = scope) {
                is UsageScope.Machine -> peers.filter { it.nodeId == currentScope.nodeId }
                UsageScope.Connected, UsageScope.Fleet ->
                    if (selectedEnvironmentIds == null) peers else emptyList()
            }
        }

    /**
     * Peers rendered as full cards on Limits: in all-environments scope, renders only peers with actual
     * limit readings so 20 empty/offline fleet peers never flood the screen (iOS Build 19 `seq 847` parity);
     * preserves single-machine inspection when [scope] is [UsageScope.Machine].
     */
    val visibleLimitPeers: List<UsagePeerMachine>
        get() = if (scope is UsageScope.Machine) visiblePeers else visiblePeers.filter { it.hasLimitReadings }

    /** Empty/offline peers folded into a single compact disclosure summary in all-environments scope. */
    val collapsedEmptyLimitPeers: List<UsagePeerMachine>
        get() = if (scope is UsageScope.Machine) emptyList() else visiblePeers.filterNot { it.hasLimitReadings }

    val showEnvironmentFilter: Boolean
        get() = environments.size > 1 || snapshot?.peers?.isNotEmpty() == true

    val allEnvironmentsSelected: Boolean
        get() = selectedEnvironmentIds == null ||
            (environments.isNotEmpty() && environments.all { it.environmentId in selectedEnvironmentIds })

    val isRefreshing: Boolean
        get() = when (tab) {
            UsageTab.FLEET -> false
            UsageTab.LIMITS -> isSummaryRefreshing
            UsageTab.USAGE -> if (scope == UsageScope.Connected) isSummaryRefreshing else isScopedRefreshing
        }

    val hasVisibleDirectEnvironment: Boolean
        get() = when (val currentScope = scope) {
            is UsageScope.Machine -> environments.any { it.connected && it.localNodeId == currentScope.nodeId }
            UsageScope.Connected, UsageScope.Fleet -> {
                val selected = if (selectedEnvironmentIds == null) {
                    environments
                } else {
                    environments.filter { it.environmentId in selectedEnvironmentIds }
                }
                selected.any { it.connected }
            }
        }

    val canPullToRefresh: Boolean
        get() = when (tab) {
            UsageTab.FLEET -> false
            UsageTab.LIMITS -> hasVisibleDirectEnvironment
            UsageTab.USAGE -> when (scope) {
                UsageScope.Connected -> {
                    val selected = if (selectedEnvironmentIds == null) environments else environments.filter { it.environmentId in selectedEnvironmentIds }
                    !isNotAttached && (selected.any { it.canReadDiagnostics } || snapshot == null)
                }
                UsageScope.Fleet, is UsageScope.Machine ->
                    environments.any { it.connected && it.canReadDiagnostics }
            }
        }

    val showHeatmap: Boolean
        get() = heatmapRangeOf(range) != null && longRangeView == UsageLongRangeView.HEATMAP

    val effectiveChartKindOptions: List<UsageChartKind>
        get() = listOf(UsageChartKind.BAR, UsageChartKind.LINE)

    val activeSummaryForTokens: UsageEnvironmentSummary?
        get() = when (scope) {
            UsageScope.Connected -> {
                val selected = if (selectedEnvironmentIds == null) environments else environments.filter { it.environmentId in selectedEnvironmentIds }
                selected.firstOrNull { it.hasSummary && it.canReadDiagnostics && it.contractMismatch == null }
            }
            UsageScope.Fleet, is UsageScope.Machine -> scopedLedger?.summary
        }

    val mergedSeries: MergedUsageSeries?
        get() = when (scope) {
            UsageScope.Connected -> {
                val snap = snapshot ?: return null
                mergeUsageEnvironments(snap.environments, selectedEnvironmentIds, range, snap.window, metric, zoneId)
            }
            UsageScope.Fleet, is UsageScope.Machine -> {
                val summary = scopedLedger?.summary ?: return null
                val window = usageRangeWindow(range, nowEpochMs, zoneId)
                mergeUsageEnvironments(listOf(summary), null, range, window, metric, zoneId)
            }
        }

    val limitGroups: List<UsageLimitGroup>
        get() {
            val envs = snapshot?.environments.orEmpty()
            return when (val currentScope = scope) {
                is UsageScope.Machine -> {
                    val directEnv = envs.firstOrNull { it.localNodeId == currentScope.nodeId }
                    if (directEnv != null) deduplicateLimitGroups(listOf(directEnv), null) else emptyList()
                }
                UsageScope.Connected, UsageScope.Fleet -> deduplicateLimitGroups(envs, selectedEnvironmentIds)
            }
        }

    val tokensEmptyOrErrorMessage: String?
        get() {
            if (isNotAttached) return errorMessage ?: GoatCoreClient.USAGE_NOT_ATTACHED_REASON
            val currentScope = scope
            if (currentScope != UsageScope.Connected) {
                scopedErrorMessage?.takeIf { it.isNotBlank() }?.let { return it }
                val ledger = scopedLedger ?: return null
                return when (ledger.status) {
                    ScopedLedgerResultStatus.UNSUPPORTED -> "${ledger.viaHostLabel} does not support fleet usage ledgers yet."
                    ScopedLedgerResultStatus.FAILED -> "Could not load usage from ${ledger.viaHostLabel}."
                    ScopedLedgerResultStatus.READY -> when {
                        ledger.summary == null && currentScope is UsageScope.Machine ->
                            "No usage reported for ${currentScope.name}."
                        ledger.summary == null -> "No fleet usage recorded for this period."
                        mergedSeries?.isEmpty == true -> "No usage recorded for this period."
                        else -> null
                    }
                }
            }
            if (!errorMessage.isNullOrBlank() && snapshot == null) return errorMessage
            val snap = snapshot ?: return null
            if (selectedEnvironmentIds != null && selectedEnvironmentIds.isEmpty()) return "Select an environment to see usage."
            if (snap.environments.isEmpty()) return "Connect an environment to see usage."
            val selected = if (selectedEnvironmentIds == null) snap.environments else snap.environments.filter { it.environmentId in selectedEnvironmentIds }
            if (selected.isNotEmpty() && selected.all { it.contractMismatch != null }) {
                val first = selected.first()
                return UsageFormatting.formatContractMismatch(first.label, first.contractMismatch!!)
            }
            if (selected.isNotEmpty() && selected.all { !it.canReadDiagnostics }) {
                return "Diagnostics access is required to read usage on the selected environment."
            }
            return if (mergedSeries?.isEmpty == true) "No usage recorded for this period." else null
        }

    val limitsEmptyMessage: String?
        get() {
            if (isNotAttached) return errorMessage ?: GoatCoreClient.USAGE_NOT_ATTACHED_REASON
            if (!errorMessage.isNullOrBlank() && snapshot == null) return errorMessage
            val snap = snapshot ?: return null
            if (limitGroups.isNotEmpty() ||
                visibleLimitPeers.isNotEmpty() ||
                collapsedEmptyLimitPeers.isNotEmpty() ||
                snap.limitNotices.isNotEmpty() ||
                snap.limitRefreshFailedLabels.isNotEmpty() ||
                mergedSeries?.cursorKeychainEnvs?.isNotEmpty() == true ||
                mergedSeries?.externalUsageLinks?.isNotEmpty() == true
            ) {
                return null
            }
            return if (selectedEnvironmentIds != null && selectedEnvironmentIds.isEmpty()) {
                "Select an environment to see limits."
            } else {
                "No provider on the selected environments reports subscription limits."
            }
        }

    val tokensContentPhase: UsageContentPhase
        get() = when {
            isLoading && scope == UsageScope.Connected && snapshot == null -> UsageContentPhase.LOADING
            isLoading && scope != UsageScope.Connected && scopedLedger == null -> UsageContentPhase.LOADING
            isNotAttached -> UsageContentPhase.ERROR_MESSAGE
            scope != UsageScope.Connected &&
                (!scopedErrorMessage.isNullOrBlank() || scopedLedger?.status == ScopedLedgerResultStatus.FAILED) ->
                UsageContentPhase.ERROR_MESSAGE
            scope == UsageScope.Connected && !errorMessage.isNullOrBlank() && snapshot == null ->
                UsageContentPhase.ERROR_MESSAGE
            tokensEmptyOrErrorMessage != null && (mergedSeries == null || mergedSeries?.isEmpty == true) ->
                UsageContentPhase.EMPTY_MESSAGE
            else -> UsageContentPhase.READY
        }

    val limitsContentPhase: UsageContentPhase
        get() = when {
            isLoading && snapshot == null -> UsageContentPhase.LOADING
            isNotAttached -> UsageContentPhase.ERROR_MESSAGE
            !errorMessage.isNullOrBlank() && snapshot == null -> UsageContentPhase.ERROR_MESSAGE
            limitsEmptyMessage != null -> UsageContentPhase.EMPTY_MESSAGE
            else -> UsageContentPhase.READY
        }
}

/**
 * Lifecycle-aware [ViewModel] for Usage (`Fleet`, `Remaining`, `Tokens & cost`).
 *
 * Re-reads [clock] on every `load()`, `selectRange()`, and `refresh()` so midnight rollovers
 * never query a stale calendar window. Session controls are intentionally not persisted.
 */
class UsageViewModel(
    private val coreClient: GoatCoreClient,
    private val initialTabParam: String? = null,
    private val clock: () -> Long = { System.currentTimeMillis() },
    private val zoneId: ZoneId = ZoneId.systemDefault(),
    autoLoad: Boolean = true,
) : ViewModel() {

    private var explicitTabChoice: UsageTab? = null
    private val requestGeneration = AtomicLong(0L)
    private val scopedGeneration = AtomicLong(0L)

    /** What the last load answered, so a live thread change rebuilds the Fleet rows without asking again. */
    @Volatile
    private var fleetSource: Pair<UsageSnapshotData, UsageFleetOverview?>? = null
    private var activeLoadJob: Job? = null
    private var activeScopedJob: Job? = null

    private val _uiState = MutableStateFlow(
        UsageScreenUiState(
            tab = resolveUsageTab(null, initialTabParam, pairedFleetVisible = false, fleetVisible = false),
            availableTabs = listOf(UsageTab.LIMITS, UsageTab.USAGE),
            nowEpochMs = clock(),
            zoneId = zoneId,
        ),
    )
    val uiState: StateFlow<UsageScreenUiState> = _uiState.asStateFlow()

    init {
        if (autoLoad) load(refresh = false)
    }

    fun load(refresh: Boolean = false) {
        activeLoadJob?.cancel()
        val gen = requestGeneration.incrementAndGet()
        val now = clock()
        val window = usageRangeWindow(_uiState.value.range, now, zoneId)
        _uiState.update { current ->
            current.copy(
                nowEpochMs = now,
                isLoading = !refresh && current.snapshot == null,
                isSummaryRefreshing = refresh,
                isNotAttached = false,
                errorMessage = null,
            )
        }
        activeLoadJob = viewModelScope.launch {
            try {
                val snapshotBefore = _uiState.value
                val result = runCancellableValue("Could not load usage telemetry.") {
                    if (refresh && snapshotBefore.tab == UsageTab.LIMITS && snapshotBefore.snapshot != null) {
                        val envIds = when (val currentScope = snapshotBefore.scope) {
                            is UsageScope.Machine -> snapshotBefore.environments
                                .firstOrNull { it.connected && it.localNodeId == currentScope.nodeId }
                                ?.let { setOf(it.environmentId) }
                            UsageScope.Connected, UsageScope.Fleet -> snapshotBefore.selectedEnvironmentIds
                        }
                        // S10-05: Trigger live `refresh_providers` with bounded concurrency + supervisor isolation
                        // so one slow/offline host never stalls or cancels the other 19 hosts.
                        val liveRpc = coreClient as? LiveViewHostRpc
                        if (liveRpc != null) {
                            val refreshTargets = (envIds ?: snapshotBefore.environments
                                .filter { it.connected }
                                .map { it.environmentId }
                                .toSet())
                            if (refreshTargets.isNotEmpty()) {
                                val semaphore = Semaphore(MAX_CONCURRENT_HOST_RPCS)
                                supervisorScope {
                                    refreshTargets.map { envId ->
                                        async {
                                            semaphore.withPermit {
                                                try {
                                                    liveRpc.performLiveViewRpc(
                                                        environmentId = envId,
                                                        method = "refresh_providers",
                                                        params = JSONObject().put("refreshModels", false),
                                                        clientRequestId = "crq-${UUID.randomUUID()}",
                                                    )
                                                } catch (cancelled: CancellationException) {
                                                    throw cancelled
                                                } catch (_: Throwable) {
                                                    // Isolate per-host failure so sibling hosts still refresh.
                                                }
                                            }
                                        }
                                    }.awaitAll()
                                }
                            }
                        }
                        coreClient.refreshUsageLimits(environmentIds = envIds)
                    } else {
                        coreClient.loadUsageSummary(window = window, environmentIds = null, refresh = refresh)
                    }
                }
                if (gen != requestGeneration.get()) return@launch
                when (result) {
                    is CoreValueResult.Success -> {
                        val rawSnap = result.value
                        val fleetResult = if (
                            rawSnap.environments.isNotEmpty() &&
                            (rawSnap.fleetOverview.machines.isEmpty() || rawSnap.fleetOverview.machines.all { it.threads.isEmpty() })
                        ) {
                            when (val fleetRes = runCancellableValue("Fleet overview unavailable.") { coreClient.loadFleetUsageSnapshot() }) {
                                is CoreValueResult.Success -> fleetRes.value
                                is CoreValueResult.Failure -> null
                            }
                        } else {
                            null
                        }
                        if (gen != requestGeneration.get()) return@launch
                        fleetSource = rawSnap to fleetResult
                        val snap = UsageFleetHydrator.hydrateUsageSnapshot(
                            base = rawSnap,
                            fleetResult = fleetResult,
                            workspace = coreClient.workspace.value,
                            catalog = coreClient.newTaskCatalog.value,
                        )
                        val pairedVisible = pairedFleetVisible(snap.environments)
                        val fleetVisible = showsFleetTab(snap.environments, snap.peers)
                        val tabs = if (fleetVisible) {
                            listOf(UsageTab.FLEET, UsageTab.LIMITS, UsageTab.USAGE)
                        } else {
                            listOf(UsageTab.LIMITS, UsageTab.USAGE)
                        }
                        val resolvedTab = resolveUsageTab(explicitTabChoice, initialTabParam, pairedVisible, fleetVisible)
                        _uiState.update {
                            it.copy(
                                tab = resolvedTab,
                                availableTabs = tabs,
                                snapshot = snap,
                                isLoading = it.waitsForScopedLedger(),
                                isSummaryRefreshing = false,
                                isNotAttached = false,
                                errorMessage = null,
                            )
                        }
                    }
                    is CoreValueResult.Failure -> _uiState.update {
                        it.copy(
                            isLoading = it.waitsForScopedLedger(),
                            isSummaryRefreshing = false,
                            isNotAttached = result.isUnavailable,
                            errorMessage = result.message,
                        )
                    }
                }
            } finally {
                if (gen == requestGeneration.get()) {
                    _uiState.update { it.copy(isLoading = it.waitsForScopedLedger(), isSummaryRefreshing = false) }
                }
            }
        }
    }

    /** Keeps the Fleet rows current while the tab is on screen. The caller's scope ends it when the tab is left. */
    suspend fun followFleetThreads() {
        coreClient.workspace.collect { workspace ->
            val (base, fleet) = fleetSource ?: return@collect
            val live = UsageFleetHydrator.hydrateUsageSnapshot(
                base = UsageFleetHydrator.withLiveWorkspace(base, workspace),
                fleetResult = UsageFleetHydrator.withLiveWorkspace(fleet, workspace),
                workspace = workspace,
                catalog = coreClient.newTaskCatalog.value,
            )
            _uiState.update { current ->
                val shown = current.snapshot ?: return@update current
                if (shown.fleetOverview == live.fleetOverview) current else current.copy(snapshot = shown.copy(fleetOverview = live.fleetOverview))
            }
            delay(FLEET_FOLLOW_INTERVAL_MS)
        }
    }

    fun selectTab(tab: UsageTab) {
        explicitTabChoice = tab
        _uiState.update { current ->
            val envs = current.environments
            val peers = current.snapshot?.peers.orEmpty()
            current.copy(tab = resolveUsageTab(tab, initialTabParam, pairedFleetVisible(envs), showsFleetTab(envs, peers)))
        }
    }

    fun selectRange(range: UsageRange) {
        val now = clock()
        val current = _uiState.value
        val nextWindow = usageRangeWindow(range, now, zoneId)
        val sameRangeAndWindow = current.range == range && current.snapshot?.window == nextWindow && !current.isLoading
        _uiState.update { state ->
            state.copy(
                range = range,
                nowEpochMs = now,
                selectedColumnKey = if (state.range == range) state.selectedColumnKey else null,
                selectedHeatmapDay = if (state.range == range) state.selectedHeatmapDay else null,
            )
        }
        if (!sameRangeAndWindow) load(refresh = false)
        // A machine or fleet ledger is loaded for one range; a scoped refresh already running stays a refresh.
        val target = when (val scope = current.scope) {
            UsageScope.Connected -> null
            UsageScope.Fleet -> UsageScopedTarget.Fleet
            is UsageScope.Machine -> UsageScopedTarget.Machine(scope.nodeId, scope.name)
        }
        if (target != null && current.range != range) {
            _uiState.update { it.copy(scopedLedger = null) }
            loadScopedLedger(target, refresh = current.isScopedRefreshing)
        }
    }

    fun selectMetric(metric: UsageMetric) = _uiState.update { it.copy(metric = metric) }

    fun selectChartKind(kind: UsageChartKind) = _uiState.update { it.copy(chartKind = kind) }

    fun selectLongRangeView(view: UsageLongRangeView) = _uiState.update {
        it.copy(longRangeView = view, selectedColumnKey = null, selectedHeatmapDay = null)
    }

    fun selectColumn(key: String?) = _uiState.update { current ->
        current.copy(selectedColumnKey = if (key == null || current.selectedColumnKey == key) null else key)
    }

    fun selectHeatmapDay(day: String?) = _uiState.update { current ->
        current.copy(selectedHeatmapDay = if (day == null || current.selectedHeatmapDay == day) null else day)
    }

    fun selectAllEnvironments() {
        activeScopedJob?.cancel()
        scopedGeneration.incrementAndGet()
        _uiState.update {
            it.copy(
                selectedEnvironmentIds = null,
                scope = UsageScope.Connected,
                scopedLedger = null,
                scopedErrorMessage = null,
                isScopedRefreshing = false,
            )
        }
    }

    fun selectAllMachines() {
        _uiState.update {
            it.copy(selectedEnvironmentIds = null, scope = UsageScope.Fleet, scopedLedger = null, scopedErrorMessage = null)
        }
        loadScopedLedger(UsageScopedTarget.Fleet, refresh = false)
    }

    fun selectPeerMachine(nodeId: String, name: String) {
        _uiState.update {
            it.copy(scope = UsageScope.Machine(nodeId, name), scopedLedger = null, scopedErrorMessage = null)
        }
        loadScopedLedger(UsageScopedTarget.Machine(nodeId, name), refresh = false)
    }

    fun toggleEnvironment(environmentId: String) {
        activeScopedJob?.cancel()
        scopedGeneration.incrementAndGet()
        _uiState.update { current ->
            current.copy(
                selectedEnvironmentIds = toggleUsageEnvironment(current.selectedEnvironmentIds, current.environments, environmentId),
                scope = UsageScope.Connected,
                scopedLedger = null,
                scopedErrorMessage = null,
                isScopedRefreshing = false,
            )
        }
    }

    fun refresh() {
        val current = _uiState.value
        when (current.tab) {
            UsageTab.FLEET -> return
            UsageTab.LIMITS -> {
                if (current.isSummaryRefreshing) return
                if (!current.hasVisibleDirectEnvironment && current.snapshot != null) return
                load(refresh = true)
            }
            UsageTab.USAGE -> when (val currentScope = current.scope) {
                UsageScope.Connected -> {
                    if (current.isSummaryRefreshing) return
                    load(refresh = true)
                }
                UsageScope.Fleet -> {
                    if (current.isScopedRefreshing || !current.canPullToRefresh) return
                    loadScopedLedger(UsageScopedTarget.Fleet, refresh = true)
                }
                is UsageScope.Machine -> {
                    if (current.isScopedRefreshing || !current.canPullToRefresh) return
                    loadScopedLedger(UsageScopedTarget.Machine(currentScope.nodeId, currentScope.name), refresh = true)
                }
            }
        }
    }

    fun redeemResetCredit(
        environmentId: String,
        accountId: String,
        accountKey: String,
        creditId: String? = null,
    ) {
        if (_uiState.value.resettingAccountKey != null) return
        _uiState.update { it.copy(resettingAccountKey = accountKey, resetCreditFeedback = null, resetCreditIsError = false) }
        viewModelScope.launch {
            try {
                val result = runCancellableValue("Could not redeem reset credit.") {
                    coreClient.consumeUsageResetCredit(environmentId, accountId, creditId)
                }
                when (result) {
                    is CoreValueResult.Success -> {
                        val outcome = result.value
                        val msg = outcome.warning?.takeIf { it.isNotBlank() }
                            ?.let { "${outcome.status.message} $it" } ?: outcome.status.message
                        _uiState.update {
                            it.copy(
                                resettingAccountKey = null,
                                resetCreditFeedback = msg,
                                resetCreditIsError = outcome.status != UsageResetCreditStatus.RESET,
                            )
                        }
                        if (outcome.status == UsageResetCreditStatus.RESET) load(refresh = true)
                    }
                    is CoreValueResult.Failure -> _uiState.update {
                        it.copy(resettingAccountKey = null, resetCreditFeedback = result.message, resetCreditIsError = true)
                    }
                }
            } finally {
                _uiState.update { if (it.resettingAccountKey == accountKey) it.copy(resettingAccountKey = null) else it }
            }
        }
    }

    fun enableCursorKeychain(environmentId: String) {
        if (_uiState.value.enablingCursorEnvId != null) return
        _uiState.update { it.copy(enablingCursorEnvId = environmentId) }
        viewModelScope.launch {
            try {
                val result = try {
                    coreClient.enableCursorKeychainUsage(environmentId)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Throwable) {
                    CoreActionResult.Rejected(error.message?.takeIf { it.isNotBlank() } ?: "Could not enable Cursor keychain access.")
                }
                when (result) {
                    CoreActionResult.Accepted -> {
                        _uiState.update { it.copy(enablingCursorEnvId = null) }
                        load(refresh = true)
                    }
                    is CoreActionResult.QueuedOffline -> _uiState.update {
                        it.copy(enablingCursorEnvId = null, resetCreditFeedback = result.message, resetCreditIsError = false)
                    }
                    is CoreActionResult.Unavailable -> _uiState.update {
                        it.copy(enablingCursorEnvId = null, resetCreditFeedback = result.reason, resetCreditIsError = true)
                    }
                    is CoreActionResult.Rejected -> _uiState.update {
                        it.copy(enablingCursorEnvId = null, resetCreditFeedback = result.message, resetCreditIsError = true)
                    }
                }
            } finally {
                _uiState.update { if (it.enablingCursorEnvId == environmentId) it.copy(enablingCursorEnvId = null) else it }
            }
        }
    }

    fun dismissResetFeedback() = _uiState.update { it.copy(resetCreditFeedback = null, resetCreditIsError = false) }

    /** The connected machines' summary may answer first; the fleet or machine ledger is then still loading. */
    private fun UsageScreenUiState.waitsForScopedLedger(): Boolean =
        scope != UsageScope.Connected && scopedLedger == null && scopedErrorMessage == null && activeScopedJob?.isActive == true

    private fun loadScopedLedger(target: UsageScopedTarget, refresh: Boolean) {
        activeScopedJob?.cancel()
        val gen = scopedGeneration.incrementAndGet()
        val window = usageRangeWindow(_uiState.value.range, clock(), zoneId)
        _uiState.update {
            it.copy(
                isLoading = !refresh && it.scopedLedger == null,
                isScopedRefreshing = refresh,
                scopedErrorMessage = null,
            )
        }
        activeScopedJob = viewModelScope.launch {
            try {
                val result = runCancellableValue("Could not load scoped usage ledger.") {
                    coreClient.loadScopedUsageLedger(target = target, window = window, refresh = refresh)
                }
                if (gen != scopedGeneration.get()) return@launch
                when (result) {
                    is CoreValueResult.Success -> _uiState.update {
                        it.copy(
                            scopedLedger = result.value,
                            scopedErrorMessage = null,
                            isLoading = false,
                            isScopedRefreshing = false,
                        )
                    }
                    is CoreValueResult.Failure -> _uiState.update {
                        it.copy(
                            scopedLedger = null,
                            scopedErrorMessage = result.message,
                            isLoading = false,
                            isScopedRefreshing = false,
                        )
                    }
                }
            } finally {
                if (gen == scopedGeneration.get()) {
                    _uiState.update { it.copy(isLoading = false, isScopedRefreshing = false) }
                }
            }
        }
    }

    private suspend fun <T> runCancellableValue(
        fallbackMessage: String,
        block: suspend () -> CoreValueResult<T>,
    ): CoreValueResult<T> = try {
        block()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        CoreValueResult.Failure(error.message?.takeIf { it.isNotBlank() } ?: fallbackMessage)
    }

    override fun onCleared() {
        activeLoadJob?.cancel()
        activeScopedJob?.cancel()
        activeLoadJob = null
        activeScopedJob = null
        super.onCleared()
    }

    class Factory(
        private val coreClient: GoatCoreClient,
        private val initialTabParam: String? = null,
        private val clock: () -> Long = { System.currentTimeMillis() },
        private val zoneId: ZoneId = ZoneId.systemDefault(),
        private val autoLoad: Boolean = true,
    ) : ViewModelProvider.Factory {
        @Suppress("UNCHECKED_CAST")
        override fun <T : ViewModel> create(modelClass: Class<T>): T {
            require(modelClass.isAssignableFrom(UsageViewModel::class.java)) {
                "Unsupported ViewModel class: ${modelClass.name}"
            }
            return UsageViewModel(coreClient, initialTabParam, clock, zoneId, autoLoad) as T
        }
    }

    companion object {
        private const val MAX_CONCURRENT_HOST_RPCS = 4
        private const val FLEET_FOLLOW_INTERVAL_MS = 500L
    }
}
