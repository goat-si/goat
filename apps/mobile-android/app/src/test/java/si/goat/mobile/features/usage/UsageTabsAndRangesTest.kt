package si.goat.mobile.features.usage

import java.time.Instant
import java.time.LocalDate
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
import org.junit.Assert.assertNull
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.attachLiveClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.transport.PenChannel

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
    fun usageRangeWindowUsesCalendarArithmeticAcrossDstAndClampsMidnight1d() {
        val ny = ZoneId.of("America/New_York")

        // 2026-03-08 is US spring-forward (23h day). 7D ending 2026-03-10 must start 2026-03-04.
        val afterSpringForwardMs = ZonedDateTime.of(2026, 3, 10, 0, 30, 0, 0, ny).toInstant().toEpochMilli()
        val sevenDay = usageRangeWindow(UsageRange.DAYS_7, afterSpringForwardMs, ny)
        assertEquals("2026-03-04", sevenDay.sinceDay)
        assertEquals("2026-03-10", sevenDay.untilDay)
        assertEquals(UsageResolution.DAY, sevenDay.resolution)
        assertEquals("America/New_York", sevenDay.timeZone)

        // 2026-11-01 is US fall-back (25h day). 30D ending 2026-11-05 must start 2026-10-07.
        val afterFallBackMs = ZonedDateTime.of(2026, 11, 5, 14, 0, 0, 0, ny).toInstant().toEpochMilli()
        val thirtyDay = usageRangeWindow(UsageRange.DAYS_30, afterFallBackMs, ny)
        assertEquals("2026-10-07", thirtyDay.sinceDay)
        assertEquals("2026-11-05", thirtyDay.untilDay)

        // ALL starts at 2000-01-01.
        val allWin = usageRangeWindow(UsageRange.ALL, afterFallBackMs, ny)
        assertEquals(ALL_TIME_SINCE_DAY, allWin.sinceDay)
        assertEquals("2026-11-05", allWin.untilDay)

        // 1D right after midnight (00:00:12) floors to midnight so untilTime clamps to midnight + 60s.
        val justAfterMidnight = ZonedDateTime.of(2026, 12, 19, 0, 0, 12, 0, ZoneId.of("UTC"))
        val day1Midnight = usageRangeWindow(UsageRange.DAY_1, justAfterMidnight.toInstant().toEpochMilli(), ZoneId.of("UTC"))
        assertEquals("2026-12-19", day1Midnight.sinceDay)
        assertEquals("2026-12-19", day1Midnight.untilDay)
        assertEquals(UsageResolution.HOUR, day1Midnight.resolution)
        assertEquals("2026-12-19T00:00:00Z", day1Midnight.sinceTimeIso)
        assertEquals("2026-12-19T00:01:00Z", day1Midnight.untilTimeIso)

        // 1D mid-day floors seconds off untilTimeIso.
        val midDay = ZonedDateTime.of(2026, 12, 19, 14, 37, 49, 0, ZoneId.of("UTC"))
        val day1Mid = usageRangeWindow(UsageRange.DAY_1, midDay.toInstant().toEpochMilli(), ZoneId.of("UTC"))
        assertEquals("2026-12-19T14:37:00Z", day1Mid.untilTimeIso)
    }

    @Test
    fun enumerateHourStartsHandlesDstDaysAndGuaranteedSingleHour() {
        val ny = ZoneId.of("America/New_York")

        // Spring-forward day (2026-03-08) has 23 absolute hours.
        val springStart = LocalDate.of(2026, 3, 8).atStartOfDay(ny).toInstant().toString()
        val springEnd = LocalDate.of(2026, 3, 9).atStartOfDay(ny).toInstant().toString()
        assertEquals(23, enumerateHourStarts(springStart, springEnd).size)

        // Fall-back day (2026-11-01) has 25 absolute hours.
        val fallStart = LocalDate.of(2026, 11, 1).atStartOfDay(ny).toInstant().toString()
        val fallEnd = LocalDate.of(2026, 11, 2).atStartOfDay(ny).toInstant().toString()
        assertEquals(25, enumerateHourStarts(fallStart, fallEnd).size)

        // Equal or inverted bounds still guarantee 1 hour.
        val midnight = "2026-12-19T00:00:00Z"
        assertEquals(listOf(midnight), enumerateHourStarts(midnight, midnight))
        assertEquals(listOf(midnight), enumerateHourStarts(midnight, "2026-12-18T23:00:00Z"))
    }

    private fun aggregate(tokens: Long, cost: Double) = JSONObject()
        .put("eventCount", 1).put("inputTokens", tokens).put("cacheReadTokens", 0).put("cacheWriteTokens", 0)
        .put("outputTokens", 0).put("reasoningTokens", 0).put("totalTokens", tokens).put("effectiveCostUsd", cost)

    private fun usageResponse(omitMonth: Boolean = false): String {
        val windows = linkedMapOf("today" to 10L, "week7d" to 70L, "month30d" to 300L, "all" to 9_000L)
            .filterKeys { !(omitMonth && it == "month30d") }
        val ledger = JSONObject()
        val totals = JSONObject()
        windows.forEach { (key, tokens) ->
            ledger.put(key, JSONObject().put("window", key).put("totals", aggregate(tokens, tokens / 10.0)))
            totals.put(key, aggregate(tokens, tokens / 10.0))
        }
        val machine = JSONObject()
            .put("machine", JSONObject().put("nodeId", "node-mini").put("name", "Mac mini"))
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
        return UsageViewModel(gated, "usage", { Instant.parse("2026-12-22T09:00:00Z").toEpochMilli() }, ZoneId.of("UTC"), autoLoad = false)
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
    fun p08_missingWindowIsNotReportedAsAllTime() = runTest(mainDispatcher) {
        val vm = usageViewModel(usageResponse(omitMonth = true))
        vm.selectRange(UsageRange.DAYS_30)
        vm.selectAllMachines()
        runCurrent()
        val machine = vm.uiState.value.scopedLedger?.machines?.single()
        assertEquals("node-mini", machine?.nodeId)
        assertNull(machine?.totalTokens)
        assertNull(machine?.costUsd)
    }
}
