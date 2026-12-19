package si.goat.mobile.features.usage

import androidx.lifecycle.ViewModel
import java.time.ZoneId
import java.time.ZonedDateTime
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.ScopedLedgerResultStatus
import si.goat.mobile.core.ScopedUsageLedgerData
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.core.UsageChartKind
import si.goat.mobile.core.UsageEnvironmentSummary
import si.goat.mobile.core.UsageLongRangeView
import si.goat.mobile.core.UsageMetric
import si.goat.mobile.core.UsagePeerMachine
import si.goat.mobile.core.UsageRange
import si.goat.mobile.core.UsageSnapshotData
import si.goat.mobile.core.UsageTab
import si.goat.mobile.core.UsageWindowRequest

@OptIn(ExperimentalCoroutinesApi::class)
class UsageViewModelTest {

    private val testDispatcher = UnconfinedTestDispatcher()
    private val utc = ZoneId.of("UTC")
    private val fixedMorningMs = ZonedDateTime.of(2026, 12, 19, 9, 30, 0, 0, utc).toInstant().toEpochMilli()

    @Before
    fun setUp() {
        Dispatchers.setMain(testDispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    @Test
    fun loadsPreviewSnapshotAndDrivesFiltersScopesRedeemAndCursorKeychain() = runTest(testDispatcher) {
        val client = PreviewGoatCoreClient()
        val vm = UsageViewModel(
            coreClient = client,
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = true,
        )

        val initial = vm.uiState.value
        assertFalse(initial.isLoading)
        assertFalse(initial.isNotAttached)
        assertNotNull(initial.snapshot)
        assertEquals(UsageTab.FLEET, initial.tab)
        assertEquals(listOf(UsageTab.FLEET, UsageTab.LIMITS, UsageTab.USAGE), initial.availableTabs)
        assertTrue(initial.showEnvironmentFilter)
        assertTrue(initial.allEnvironmentsSelected)
        assertTrue((initial.mergedSeries?.totalTokens ?: 0L) > 0L)
        assertEquals(2, initial.limitGroups.size)

        // Session UI controls.
        vm.selectTab(UsageTab.USAGE)
        assertEquals(UsageTab.USAGE, vm.uiState.value.tab)
        vm.selectMetric(UsageMetric.COST)
        assertEquals(UsageMetric.COST, vm.uiState.value.metric)
        vm.selectChartKind(UsageChartKind.LINE)
        assertEquals(UsageChartKind.LINE, vm.uiState.value.chartKind)
        vm.selectRange(UsageRange.DAYS_30)
        assertEquals(UsageRange.DAYS_30, vm.uiState.value.range)
        assertTrue(vm.uiState.value.showHeatmap)
        vm.selectHeatmapDay("2026-12-19")
        assertEquals("2026-12-19", vm.uiState.value.selectedHeatmapDay)
        vm.selectHeatmapDay("2026-12-19")
        assertNull(vm.uiState.value.selectedHeatmapDay)
        vm.selectLongRangeView(UsageLongRangeView.CHART)
        assertFalse(vm.uiState.value.showHeatmap)

        val firstKey = vm.uiState.value.mergedSeries!!.columns.first().key
        vm.selectColumn(firstKey)
        assertEquals(firstKey, vm.uiState.value.selectedColumnKey)
        vm.selectColumn(firstKey)
        assertNull(vm.uiState.value.selectedColumnKey)

        // Environment filter toggles and collapses back to all.
        vm.toggleEnvironment("host-laptop")
        assertEquals(setOf("host-studio"), vm.uiState.value.selectedEnvironmentIds)
        assertFalse(vm.uiState.value.allEnvironmentsSelected)
        vm.toggleEnvironment("host-laptop")
        assertNull(vm.uiState.value.selectedEnvironmentIds)
        assertTrue(vm.uiState.value.allEnvironmentsSelected)

        // Scoped Fleet and Peer Machine ledgers.
        vm.selectAllMachines()
        assertEquals(UsageScope.Fleet, vm.uiState.value.scope)
        assertNotNull(vm.uiState.value.scopedLedger?.summary)
        vm.selectPeerMachine("node-lidge", "lidge")
        assertEquals(UsageScope.Machine("node-lidge", "lidge"), vm.uiState.value.scope)
        assertEquals("lidge", vm.uiState.value.activeSummaryForTokens?.label)
        assertEquals(listOf("node-lidge"), vm.uiState.value.visiblePeers.map { it.nodeId })
        vm.selectAllEnvironments()
        assertEquals(UsageScope.Connected, vm.uiState.value.scope)
        assertNull(vm.uiState.value.scopedLedger)

        // Reset credit redemption and feedback dismissal.
        vm.redeemResetCredit(
            environmentId = "host-studio",
            accountId = "acct-codex-1",
            accountKey = "codex:alex@goat.si",
            creditId = "credit-5h",
        )
        assertNull(vm.uiState.value.resettingAccountKey)
        assertFalse(vm.uiState.value.resetCreditIsError)
        assertEquals("Reset applied. Your windows have cleared.", vm.uiState.value.resetCreditFeedback)
        vm.dismissResetFeedback()
        assertNull(vm.uiState.value.resetCreditFeedback)

        // Cursor keychain enable refreshes snapshot and clears cursorKeychainEnvs.
        assertEquals(1, vm.uiState.value.mergedSeries?.cursorKeychainEnvs?.size)
        vm.enableCursorKeychain("host-studio")
        assertNull(vm.uiState.value.enablingCursorEnvId)
        assertEquals(0, vm.uiState.value.mergedSeries?.cursorKeychainEnvs?.size)
    }

    @Test
    fun rereadsInjectedClockAcrossMidnightOnSelectRangeAndRefresh() = runTest(testDispatcher) {
        val observedWindows = mutableListOf<UsageWindowRequest>()
        var currentMs = ZonedDateTime.of(2026, 12, 19, 23, 55, 0, 0, utc).toInstant().toEpochMilli()
        val fakeClient = RecordingUsageCoreClient(
            onLoadSummary = { window, _ ->
                observedWindows += window
                CoreValueResult.Success(UsageSnapshotData(window = window))
            },
        )
        val vm = UsageViewModel(
            coreClient = fakeClient,
            initialTabParam = "usage",
            clock = { currentMs },
            zoneId = utc,
            autoLoad = true,
        )
        assertEquals("2026-12-19", observedWindows.last().untilDay)

        // Advance clock across midnight to 2026-12-20T00:05:00Z.
        currentMs = ZonedDateTime.of(2026, 12, 20, 0, 5, 0, 0, utc).toInstant().toEpochMilli()
        vm.selectRange(UsageRange.DAY_1)
        assertEquals("2026-12-20", observedWindows.last().untilDay)
        assertEquals("2026-12-20T00:00:00Z", observedWindows.last().sinceTimeIso)
        assertEquals("2026-12-20T00:05:00Z", observedWindows.last().untilTimeIso)
        assertEquals(currentMs, vm.uiState.value.nowEpochMs)

        // Advance another 10 minutes and call refresh -> fresh window sent.
        currentMs += 10 * 60_000L
        vm.refresh()
        assertEquals("2026-12-20T00:15:00Z", observedWindows.last().untilTimeIso)
        assertEquals(currentMs, vm.uiState.value.nowEpochMs)
    }

    @Test
    fun monotonicGenerationGuardDropsStaleResponseAndPreventsDuplicateRefresh() = runTest(testDispatcher) {
        val firstCall = CompletableDeferred<CoreValueResult<UsageSnapshotData>>()
        val secondCall = CompletableDeferred<CoreValueResult<UsageSnapshotData>>()
        var loadCount = 0

        val fakeClient = RecordingUsageCoreClient(
            onLoadSummary = { _, _ ->
                loadCount += 1
                when (loadCount) {
                    1 -> firstCall.await()
                    else -> secondCall.await()
                }
            },
        )
        val vm = UsageViewModel(
            coreClient = fakeClient,
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = true,
        )
        assertEquals(1, loadCount)
        assertTrue(vm.uiState.value.isLoading)

        // Switching range supersedes first load.
        vm.selectRange(UsageRange.DAYS_30)
        assertEquals(2, loadCount)

        // Complete newer load first, then stale first load -> stale response MUST be ignored.
        val newerWin = usageRangeWindow(UsageRange.DAYS_30, fixedMorningMs, utc)
        secondCall.complete(
            CoreValueResult.Success(
                UsageSnapshotData(
                    window = newerWin,
                    environments = listOf(UsageEnvironmentSummary("e1", "Studio", totalTokens = 2_000L)),
                ),
            ),
        )
        assertEquals(2_000L, vm.uiState.value.mergedSeries?.totalTokens)

        val staleWin = usageRangeWindow(UsageRange.DAYS_7, fixedMorningMs, utc)
        firstCall.complete(
            CoreValueResult.Success(
                UsageSnapshotData(
                    window = staleWin,
                    environments = listOf(UsageEnvironmentSummary("e1", "Studio", totalTokens = 999_999L)),
                ),
            ),
        )
        assertEquals(2_000L, vm.uiState.value.mergedSeries?.totalTokens)

        // Start a refresh that suspends; a second refresh() while in-flight is ignored.
        val thirdCall = CompletableDeferred<CoreValueResult<UsageSnapshotData>>()
        val gatedClient = RecordingUsageCoreClient(
            onLoadSummary = { window, refresh ->
                if (!refresh) {
                    CoreValueResult.Success(UsageSnapshotData(window = window))
                } else {
                    thirdCall.await()
                }
            },
        )
        val gatedVm = UsageViewModel(
            coreClient = gatedClient,
            initialTabParam = "usage",
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = true,
        )
        gatedVm.refresh()
        assertTrue(gatedVm.uiState.value.isRefreshing)
        assertEquals(2, gatedClient.summaryCallCount)
        gatedVm.refresh()
        assertEquals(2, gatedClient.summaryCallCount)

        // CancellationException never becomes a visible error and always clears isRefreshing.
        thirdCall.completeExceptionally(CancellationException("cancelled"))
        assertFalse(gatedVm.uiState.value.isRefreshing)
        assertNull(gatedVm.uiState.value.errorMessage)
    }

    @Test
    fun latePeersDoNotYankUserFromRemainingToFleetAndUnboundReportsNotAttached() = runTest(testDispatcher) {
        var includePeer = false
        val fakeClient = RecordingUsageCoreClient(
            onLoadSummary = { window, _ ->
                val env = UsageEnvironmentSummary(environmentId = "e1", label = "Studio", connected = true, hubEnabled = false)
                val peers = if (includePeer) {
                    listOf(UsagePeerMachine("p1", "lidge", "e1", online = true))
                } else {
                    emptyList()
                }
                CoreValueResult.Success(UsageSnapshotData(window = window, environments = listOf(env), peers = peers))
            },
        )
        val vm = UsageViewModel(
            coreClient = fakeClient,
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = true,
        )
        assertEquals(UsageTab.LIMITS, vm.uiState.value.tab)
        assertEquals(listOf(UsageTab.LIMITS, UsageTab.USAGE), vm.uiState.value.availableTabs)

        includePeer = true
        vm.refresh()
        assertEquals(listOf(UsageTab.FLEET, UsageTab.LIMITS, UsageTab.USAGE), vm.uiState.value.availableTabs)
        assertEquals(UsageTab.LIMITS, vm.uiState.value.tab)

        // Unbound runtime reports honest not-attached state.
        val unboundVm = UsageViewModel(
            coreClient = UnboundGoatCoreClient(),
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = true,
        )
        assertTrue(unboundVm.uiState.value.isNotAttached)
        assertEquals(UsageContentPhase.ERROR_MESSAGE, unboundVm.uiState.value.tokensContentPhase)
        assertEquals(UsageContentPhase.ERROR_MESSAGE, unboundVm.uiState.value.limitsContentPhase)
        assertEquals(GoatCoreClient.USAGE_NOT_ATTACHED_REASON, unboundVm.uiState.value.tokensEmptyOrErrorMessage)

        // Factory constructs UsageViewModel and rejects unrelated classes.
        val factory = UsageViewModel.Factory(
            coreClient = PreviewGoatCoreClient(),
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = false,
        )
        val created = factory.create(UsageViewModel::class.java)
        assertEquals(UsageRange.DAYS_7, created.uiState.value.range)

        class OtherViewModel : ViewModel()
        var rejected = false
        try {
            factory.create(OtherViewModel::class.java)
        } catch (_: IllegalArgumentException) {
            rejected = true
        }
        assertTrue(rejected)
    }

    @Test
    fun remainingPullRefreshUsesRefreshUsageLimitsAndRangeSwitchDoesNotFlashPullSpinner() = runTest(testDispatcher) {
        val studioEnv = UsageEnvironmentSummary("e1", "Studio", localNodeId = "node-studio", connected = true)
        val client = RecordingUsageCoreClient(
            onLoadSummary = { window, _ ->
                CoreValueResult.Success(UsageSnapshotData(window = window, environments = listOf(studioEnv)))
            },
        )
        val vm = UsageViewModel(
            coreClient = client,
            initialTabParam = "limits",
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = true,
        )
        assertEquals(UsageTab.LIMITS, vm.uiState.value.tab)
        assertTrue(vm.uiState.value.canPullToRefresh)
        assertEquals(0, client.limitsRefreshCallCount)

        vm.refresh()
        assertEquals(1, client.limitsRefreshCallCount)

        vm.selectTab(UsageTab.USAGE)
        vm.selectRange(UsageRange.DAYS_30)
        assertFalse(vm.uiState.value.isRefreshing)
    }

    @Test
    fun scopedUsagePullRefreshCallsOnlyScopedLedgerAndBindsIsRefreshing() = runTest(testDispatcher) {
        val fleetRefreshGate = CompletableDeferred<CoreValueResult<ScopedUsageLedgerData>>()
        val machineRefreshGate = CompletableDeferred<CoreValueResult<ScopedUsageLedgerData>>()
        var scopedRefreshCount = 0
        val studioEnv = UsageEnvironmentSummary("e1", "Studio", localNodeId = "node-studio", connected = true)
        val peer = UsagePeerMachine("node-lidge", "lidge", "e1", online = true)
        val client = RecordingUsageCoreClient(
            onLoadSummary = { window, _ ->
                CoreValueResult.Success(
                    UsageSnapshotData(
                        window = window,
                        environments = listOf(studioEnv),
                        peers = listOf(peer),
                    ),
                )
            },
            onLoadScoped = { target, refresh ->
                if (!refresh) {
                    CoreValueResult.Success(
                        ScopedUsageLedgerData(status = ScopedLedgerResultStatus.READY, viaHostLabel = "Studio"),
                    )
                } else {
                    scopedRefreshCount += 1
                    when (target) {
                        si.goat.mobile.core.UsageScopedTarget.Fleet -> fleetRefreshGate.await()
                        is si.goat.mobile.core.UsageScopedTarget.Machine -> machineRefreshGate.await()
                    }
                }
            },
        )
        val vm = UsageViewModel(
            coreClient = client,
            initialTabParam = "usage",
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = true,
        )
        assertEquals(1, client.summaryCallCount)

        // Fleet scope refresh: must NOT call loadUsageSummary, must hold isRefreshing until scoped completes.
        vm.selectAllMachines()
        assertFalse(vm.uiState.value.isRefreshing)
        vm.refresh()
        assertEquals(1, client.summaryCallCount)
        assertEquals(1, scopedRefreshCount)
        assertTrue(vm.uiState.value.isRefreshing)

        // Duplicate pull while scoped refresh is in-flight is ignored.
        vm.refresh()
        assertEquals(1, scopedRefreshCount)

        fleetRefreshGate.complete(
            CoreValueResult.Success(
                ScopedUsageLedgerData(status = ScopedLedgerResultStatus.READY, viaHostLabel = "Studio"),
            ),
        )
        assertFalse(vm.uiState.value.isRefreshing)
        assertEquals(1, client.summaryCallCount)

        // Machine scope refresh: must also only call loadScopedUsageLedger and clear isRefreshing on cancel.
        vm.selectPeerMachine("node-lidge", "lidge")
        vm.refresh()
        assertEquals(1, client.summaryCallCount)
        assertEquals(2, scopedRefreshCount)
        assertTrue(vm.uiState.value.isRefreshing)

        machineRefreshGate.completeExceptionally(CancellationException("cancelled"))
        assertFalse(vm.uiState.value.isRefreshing)
        assertNull(vm.uiState.value.scopedErrorMessage)
    }

    @Test
    fun limitsPullRefreshDisabledWhenNoDirectEnvironmentVisible() = runTest(testDispatcher) {
        val studioEnv = UsageEnvironmentSummary("e1", "Studio", localNodeId = "node-studio", connected = true)
        val peer = UsagePeerMachine("node-lidge", "lidge", "e1", online = true)
        val client = RecordingUsageCoreClient(
            onLoadSummary = { window, _ ->
                CoreValueResult.Success(
                    UsageSnapshotData(
                        window = window,
                        environments = listOf(studioEnv),
                        peers = listOf(peer),
                    ),
                )
            },
        )
        val vm = UsageViewModel(
            coreClient = client,
            initialTabParam = "limits",
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = true,
        )
        assertTrue(vm.uiState.value.canPullToRefresh)

        // Selecting a remote peer machine (no matching direct localNodeId) disables LIMITS pull-to-refresh.
        vm.selectPeerMachine("node-lidge", "lidge")
        assertFalse(vm.uiState.value.canPullToRefresh)
        vm.refresh()
        assertEquals(0, client.limitsRefreshCallCount)

        // Switching back to Connected and deselecting all environments also disables LIMITS pull-to-refresh.
        vm.selectAllEnvironments()
        assertTrue(vm.uiState.value.canPullToRefresh)
        vm.toggleEnvironment("e1")
        assertEquals(emptySet<String>(), vm.uiState.value.selectedEnvironmentIds)
        assertFalse(vm.uiState.value.canPullToRefresh)
        vm.refresh()
        assertEquals(0, client.limitsRefreshCallCount)

        // Fleet tab never enables pull-to-refresh.
        vm.selectTab(UsageTab.FLEET)
        assertFalse(vm.uiState.value.canPullToRefresh)
    }

    @Test
    fun scopedRefreshAndSummaryLoadDoNotCrossTalkIsRefreshingAcrossTabsAndRanges() = runTest(testDispatcher) {
        val scopedGate = CompletableDeferred<CoreValueResult<ScopedUsageLedgerData>>()
        val studioEnv = UsageEnvironmentSummary("e1", "Studio", localNodeId = "node-studio", connected = true)
        val peer = UsagePeerMachine("node-lidge", "lidge", "e1", online = true)
        val client = RecordingUsageCoreClient(
            onLoadSummary = { window, _ ->
                CoreValueResult.Success(
                    UsageSnapshotData(window = window, environments = listOf(studioEnv), peers = listOf(peer)),
                )
            },
            onLoadScoped = { _, refresh ->
                if (refresh) scopedGate.await()
                else CoreValueResult.Success(ScopedUsageLedgerData(status = ScopedLedgerResultStatus.READY, viaHostLabel = "Studio"))
            },
        )
        val vm = UsageViewModel(
            coreClient = client,
            initialTabParam = "usage",
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = true,
        )

        vm.selectAllMachines()
        vm.refresh()
        assertTrue(vm.uiState.value.isRefreshing)

        // Non-refresh range load completing must NOT clear the in-flight scoped refresh spinner.
        vm.selectRange(UsageRange.DAYS_30)
        assertTrue(vm.uiState.value.isRefreshing)

        // Switching to LIMITS while scoped USAGE is still refreshing must NOT spin LIMITS or block LIMITS refresh.
        vm.selectTab(UsageTab.LIMITS)
        assertFalse(vm.uiState.value.isRefreshing)
        vm.refresh()
        assertEquals(1, client.limitsRefreshCallCount)

        // Returning to scoped USAGE still reflects the in-flight scoped refresh until it finishes.
        vm.selectTab(UsageTab.USAGE)
        assertTrue(vm.uiState.value.isRefreshing)
        scopedGate.complete(CoreValueResult.Success(ScopedUsageLedgerData(status = ScopedLedgerResultStatus.READY, viaHostLabel = "Studio")))
        assertFalse(vm.uiState.value.isRefreshing)
    }

    @Test
    fun notAttachedUsageConnectedDisablesPullToRefreshWhileTransientFailureAllowsRetry() = runTest(testDispatcher) {
        val unboundVm = UsageViewModel(
            coreClient = UnboundGoatCoreClient(),
            initialTabParam = "usage",
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = true,
        )
        assertEquals(UsageTab.USAGE, unboundVm.uiState.value.tab)
        assertEquals(UsageScope.Connected, unboundVm.uiState.value.scope)
        assertTrue(unboundVm.uiState.value.isNotAttached)
        assertNull(unboundVm.uiState.value.snapshot)
        assertFalse(unboundVm.uiState.value.canPullToRefresh)

        unboundVm.selectTab(UsageTab.LIMITS)
        assertFalse(unboundVm.uiState.value.canPullToRefresh)

        val transientVm = UsageViewModel(
            coreClient = RecordingUsageCoreClient(
                onLoadSummary = { _, _ -> CoreValueResult.Failure("Temporary timeout", isUnavailable = false) },
            ),
            initialTabParam = "usage",
            clock = { fixedMorningMs },
            zoneId = utc,
            autoLoad = true,
        )
        assertFalse(transientVm.uiState.value.isNotAttached)
        assertNull(transientVm.uiState.value.snapshot)
        assertTrue(transientVm.uiState.value.canPullToRefresh)
    }

    private class RecordingUsageCoreClient(
        private val delegate: GoatCoreClient = PreviewGoatCoreClient(),
        private val onLoadSummary: suspend (UsageWindowRequest, Boolean) -> CoreValueResult<UsageSnapshotData>,
        private val onLoadScoped: (suspend (si.goat.mobile.core.UsageScopedTarget, Boolean) -> CoreValueResult<ScopedUsageLedgerData>)? = null,
    ) : GoatCoreClient by delegate {
        var summaryCallCount: Int = 0
            private set
        var limitsRefreshCallCount: Int = 0
            private set
        private var lastWindow: UsageWindowRequest = UsageWindowRequest("2026-12-13", "2026-12-19", "UTC")

        override suspend fun loadUsageSummary(
            window: UsageWindowRequest,
            environmentIds: Set<String>?,
            refresh: Boolean,
        ): CoreValueResult<UsageSnapshotData> {
            summaryCallCount += 1
            lastWindow = window
            return onLoadSummary(window, refresh)
        }

        override suspend fun refreshUsageLimits(
            environmentIds: Set<String>?,
        ): CoreValueResult<UsageSnapshotData> {
            limitsRefreshCallCount += 1
            return onLoadSummary(lastWindow, true)
        }

        override suspend fun loadScopedUsageLedger(
            target: si.goat.mobile.core.UsageScopedTarget,
            refresh: Boolean,
        ): CoreValueResult<ScopedUsageLedgerData> =
            onLoadScoped?.invoke(target, refresh) ?: delegate.loadScopedUsageLedger(target, refresh)

        override suspend fun enableCursorKeychainUsage(environmentId: String): CoreActionResult =
            delegate.enableCursorKeychainUsage(environmentId)
    }
}
