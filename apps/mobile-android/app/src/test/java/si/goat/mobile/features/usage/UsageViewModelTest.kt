package si.goat.mobile.features.usage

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
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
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
            seriesDispatcher = testDispatcher,
        )
        assertEquals("2026-12-19", observedWindows.last().untilDay)

        // Advance clock across midnight to 2026-12-20T00:05:00Z.
        currentMs = ZonedDateTime.of(2026, 12, 20, 0, 5, 0, 0, utc).toInstant().toEpochMilli()
        vm.selectRange(UsageRange.DAY_1)
        assertEquals("2026-12-20", observedWindows.last().untilDay)
        assertEquals(currentMs, vm.uiState.value.nowEpochMs)

        // Advance another 10 minutes and call refresh -> fresh window sent.
        currentMs += 10 * 60_000L
        vm.refresh()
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
            seriesDispatcher = testDispatcher,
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
        assertEquals(2_000L, vm.uiState.value.environments.single().totalTokens)

        val staleWin = usageRangeWindow(UsageRange.DAYS_7, fixedMorningMs, utc)
        firstCall.complete(
            CoreValueResult.Success(
                UsageSnapshotData(
                    window = staleWin,
                    environments = listOf(UsageEnvironmentSummary("e1", "Studio", totalTokens = 999_999L)),
                ),
            ),
        )
        assertEquals(2_000L, vm.uiState.value.environments.single().totalTokens)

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
            seriesDispatcher = testDispatcher,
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
            seriesDispatcher = testDispatcher,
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
            seriesDispatcher = testDispatcher,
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
            seriesDispatcher = testDispatcher,
        )
        assertFalse(transientVm.uiState.value.isNotAttached)
        assertNull(transientVm.uiState.value.snapshot)
        assertTrue(transientVm.uiState.value.canPullToRefresh)
    }

    private class RecordingUsageCoreClient(
        private val delegate: GoatCoreClient = PreviewGoatCoreClient(),
        private val onLoadSummary: suspend (UsageWindowRequest, Boolean) -> CoreValueResult<UsageSnapshotData>,
        private val onLoadScoped: (suspend (si.goat.mobile.features.usage.UsageScopedTarget, Boolean) -> CoreValueResult<ScopedUsageLedgerData>)? = null,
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
            target: si.goat.mobile.features.usage.UsageScopedTarget,
            refresh: Boolean,
        ): CoreValueResult<ScopedUsageLedgerData> =
            onLoadScoped?.invoke(target, refresh) ?: delegate.loadScopedUsageLedger(target, refresh)

    }
}
