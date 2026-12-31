package si.goat.mobile.features.usage

import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.attachLiveClient
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class UsageTabsAndRangesTest {
    private val mainDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(mainDispatcher)

    @After
    fun tearDown() = Dispatchers.resetMain()

    @Test
    fun usageRangeWindowEndsTodayInTheTimeZoneOfThePhone() {
        val newYork = ZoneId.of("America/New_York")
        // Clocks changed two days earlier, so seven times 24 hours is not seven days.
        val now = ZonedDateTime.of(2026, 3, 10, 0, 30, 0, 0, newYork).toInstant().toEpochMilli()
        assertEquals(UsageWindowRequest("2026-03-04", "2026-03-10", "America/New_York"), usageRangeWindow(UsageRange.DAYS_7, now, newYork))
        assertEquals("2026-03-10", usageRangeWindow(UsageRange.DAY_1, now, newYork).sinceDay)
    }

    private fun aggregate(tokens: Long, cost: Double) = JSONObject()
        .put("eventCount", 1).put("inputTokens", tokens).put("cacheReadTokens", 0).put("cacheWriteTokens", 0)
        .put("outputTokens", 0).put("reasoningTokens", 0).put("totalTokens", tokens).put("effectiveCostUsd", cost)

    private fun usageResponse(nodeId: String = "node-mini"): String {
        val windows = linkedMapOf("today" to 10L, "week7d" to 70L, "month30d" to 300L, "all" to 9_000L)
        val ledger = JSONObject()
        val totals = JSONObject()
        windows.forEach { (key, tokens) ->
            ledger.put(key, JSONObject().put("window", key).put("totals", aggregate(tokens, tokens / 10.0)))
            totals.put(key, aggregate(tokens, tokens / 10.0))
        }
        val machine = JSONObject()
            .put("machine", JSONObject().put("nodeId", nodeId).put("name", "Mac mini"))
            .put("status", "reporting").put("totals", totals)
        return JSONObject().put("usageLedger", ledger)
            .put("usageLedgerScope", JSONObject().put("machines", JSONArray().put(machine)).put("omittedMachines", 0))
            .toString()
    }

    /** The app's own chain: view model, cutover gate, live client, host. */
    private fun TestScope.usageViewModel(response: String): UsageViewModel {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge().apply { rpcResponder = { true to response } }
        val live = attachLiveClient(bridge, dispatcher)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()
        return UsageViewModel(gated, "usage", { Instant.parse("2026-12-22T09:00:00Z").toEpochMilli() }, ZoneId.of("UTC"), autoLoad = false, seriesDispatcher = dispatcher)
    }

    @Test
    fun p08_fleetTotalsFollowTheSelectedRange() = runTest(mainDispatcher) {
        val vm = usageViewModel(usageResponse())
        vm.selectAllMachines()
        for ((range, tokens) in listOf(
            UsageRange.DAY_1 to 10L, UsageRange.DAYS_7 to 70L, UsageRange.DAYS_30 to 300L, UsageRange.ALL to 9_000L,
        )) {
            vm.selectRange(range)
            runCurrent()
            val ledger = vm.uiState.value.scopedLedger
            assertEquals("summary for $range", tokens, ledger?.summary?.totalTokens)
            assertEquals("machine row for $range", tokens, ledger?.machines?.single()?.totalTokens)
            assertEquals("machine cost for $range", tokens / 10.0, ledger?.machines?.single()?.costUsd ?: -1.0, 0.0001)
        }
    }

    @Test
    fun p08_singleMachineTotalsFollowTheSelectedRange() = runTest(mainDispatcher) {
        val vm = usageViewModel(usageResponse())
        vm.selectRange(UsageRange.DAYS_7)
        vm.selectPeerMachine("node-mini", "Mac mini")
        runCurrent()
        assertEquals(70L, vm.uiState.value.scopedLedger?.summary?.totalTokens)
        vm.selectRange(UsageRange.DAYS_30)
        runCurrent()
        assertEquals(300L, vm.uiState.value.scopedLedger?.summary?.totalTokens)
    }

    @Test
    fun allMachinesAddsUpEveryHubWithOnlineComputers() = runTest(mainDispatcher) {
        val bridge = FakeNativeClientBridge().apply { rpcResponder = { rpc -> true to usageResponse("behind-" + rpc.environmentId) } }
        val live = attachLiveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        bridge.emitChange(
            NativeClientChange(
                revision = 2L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-hub-2",
                socketId = "pen-env-hub-2-1", attachmentEpoch = 1L, connected = true,
            ),
        )
        for (hub in listOf("env-hub-1", "env-hub-2")) {
            val peer = JSONObject().put("machine", JSONObject().put("nodeId", "behind-" + hub).put("name", hub)).put("state", "online").put("path", "relay")
            val snapshot = JSONObject().put("machines", JSONArray().put(JSONObject().put("status", peer)))
            bridge.emitInboundFrame(hub, "pen-" + hub + "-1", JSONObject().put("type", "fleet").put("snapshot", snapshot).toString())
        }
        runCurrent()
        val answer = live.loadScopedUsageLedger(UsageScopedTarget.Fleet, refresh = false) as CoreValueResult.Success
        assertEquals(setOf("env-hub-1", "env-hub-2"), bridge.sentRpcs.filter { it.method == "query_usage" }.map { it.environmentId }.toSet())
        assertEquals(18_000L, answer.value.summary?.totalTokens)
        assertEquals(2, answer.value.machines.size)
    }
}
