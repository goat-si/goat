package si.goat.mobile

import android.os.Build
import android.view.HapticFeedbackConstants
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import java.io.File
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.usage.UsageChartMath
import si.goat.mobile.features.usage.UsageDailyBucket
import si.goat.mobile.features.usage.UsageFleetStatus
import si.goat.mobile.features.usage.UsageFormatting
import si.goat.mobile.features.usage.UsageLedgerRepository
import si.goat.mobile.features.usage.UsageLedgerSnapshot
import si.goat.mobile.features.usage.UsageLoadState
import si.goat.mobile.features.usage.UsageMachineBreakdown
import si.goat.mobile.features.usage.UsageMachineStatus
import si.goat.mobile.features.usage.UsageModelBreakdown
import si.goat.mobile.features.usage.UsageRange
import si.goat.mobile.features.usage.UsageSectionKind
import si.goat.mobile.features.usage.UsageViewModel
import si.goat.mobile.features.usage.usageMachineRowColors
import si.goat.mobile.ui.components.ComposeGoatHapticEngine
import si.goat.mobile.ui.components.GoatHapticCue
import si.goat.mobile.ui.components.GoatHapticMapping
import si.goat.mobile.ui.components.GoatHapticPolicy
import si.goat.mobile.ui.components.NoOpGoatHapticEngine
import si.goat.mobile.ui.components.RecordingGoatHapticEngine
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatThemePaletteId
import si.goat.mobile.ui.theme.GoatThemePalettes
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow

@OptIn(ExperimentalCoroutinesApi::class)
class Wave8CUsagePalettesHapticsTest {

    private val testDispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(testDispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    // -------------------------------------------------------------------------
    // 1. PHIL-07 Data Before Lists — Usage section order & empty ledger behavior
    // -------------------------------------------------------------------------

    @Test
    fun usageSectionOrderEnforcesPhil07DataBeforeListsWithByMachineLast() = runTest(testDispatcher) {
        val repo = FakeUsageLedgerRepository { range, _ ->
            Result.success(sampleSnapshot(range = range))
        }
        val vm = UsageViewModel(repository = repo, autoLoad = false)
        vm.load()
        advanceUntilIdle()

        val state = vm.uiState.value
        assertTrue(state.loadState is UsageLoadState.Loaded)
        assertEquals(
            listOf(
                UsageSectionKind.RANGE_AND_FLEET_STATUS,
                UsageSectionKind.OVERVIEW_METRICS,
                UsageSectionKind.DAILY_TOKENS_CHART,
                UsageSectionKind.MODEL_BREAKDOWN,
                UsageSectionKind.BY_MACHINE,
            ),
            state.renderedSections,
        )
        assertEquals(
            "PHIL-07: By machine list must always be the very last section",
            UsageSectionKind.BY_MACHINE,
            state.renderedSections.last(),
        )
    }

    @Test
    fun emptyLedgerStillDisplaysRangeAndSingleLineFleetStatusBar() = runTest(testDispatcher) {
        val emptySnapshot = UsageLedgerSnapshot(
            range = UsageRange.DAYS_7,
            fleetStatus = UsageFleetStatus(
                reportingCount = 2,
                totalMachines = 3,
                unreachableCount = 1,
                viaHostLabel = "mac-studio",
            ),
            totalTokens = 0L,
            costUsd = 0.0,
            cachedInputTokens = 0L,
            cacheSavingsUsd = 0.0,
            activeSessions = 0,
            dailyBuckets = emptyList(),
            models = emptyList(),
            machines = listOf(
                UsageMachineBreakdown(
                    nodeId = "m1",
                    name = "mac-studio",
                    status = UsageMachineStatus.REPORTING,
                    totalTokens = 0L,
                    costUsd = 0.0,
                ),
                UsageMachineBreakdown(
                    nodeId = "m2",
                    name = "lidge",
                    status = UsageMachineStatus.UNREACHABLE,
                    totalTokens = null,
                    costUsd = null,
                    statusDetail = "Offline or asleep",
                ),
            ),
        )
        val repo = FakeUsageLedgerRepository { _, _ -> Result.success(emptySnapshot) }
        val vm = UsageViewModel(repository = repo, autoLoad = false)
        vm.load()
        advanceUntilIdle()

        val state = vm.uiState.value
        assertTrue("empty ledger must be detected", state.isEmptyLedger)
        assertTrue(
            "fleet status section must stay visible on empty ledger",
            UsageSectionKind.RANGE_AND_FLEET_STATUS in state.renderedSections,
        )
        assertEquals(UsageSectionKind.RANGE_AND_FLEET_STATUS, state.renderedSections.first())
        assertEquals(UsageSectionKind.BY_MACHINE, state.renderedSections.last())
        assertTrue(
            "fleet status summary must surface reporting counts on empty ledger",
            state.fleetStatus.summaryLine().contains("2 of 3"),
        )
        assertTrue(state.fleetStatus.hasDegradedMachines)
        assertFalse(
            "empty ledger must not show overview metrics or chart sections",
            UsageSectionKind.OVERVIEW_METRICS in state.renderedSections ||
                UsageSectionKind.DAILY_TOKENS_CHART in state.renderedSections,
        )
    }

    @Test
    fun emptyLedgerWithNoMachinesStillShowsFleetStatusBar() = runTest(testDispatcher) {
        val emptyNoMachines = UsageLedgerSnapshot(
            range = UsageRange.ALL,
            fleetStatus = UsageFleetStatus(reportingCount = 0, totalMachines = 0),
            totalTokens = 0L,
            costUsd = 0.0,
            cachedInputTokens = 0L,
            cacheSavingsUsd = 0.0,
            activeSessions = 0,
            dailyBuckets = emptyList(),
            models = emptyList(),
            machines = emptyList(),
        )
        val repo = FakeUsageLedgerRepository { _, _ -> Result.success(emptyNoMachines) }
        val vm = UsageViewModel(repository = repo, initialRange = UsageRange.ALL, autoLoad = false)
        vm.load()
        advanceUntilIdle()

        val state = vm.uiState.value
        assertTrue(state.isEmptyLedger)
        assertEquals(listOf(UsageSectionKind.RANGE_AND_FLEET_STATUS), state.renderedSections)
        assertEquals("No machines connected", state.fleetStatus.summaryLine())
    }

    @Test
    fun failedRangeAndMachineSwitchesClearStaleTotalsWhileRetainingFleetStatusAndClearAction() =
        runTest(testDispatcher) {
            val repo = FakeUsageLedgerRepository { range, machineId ->
                when {
                    range == UsageRange.DAYS_7 && machineId == null ->
                        Result.success(sampleSnapshot(range = UsageRange.DAYS_7, totalTokens = 2_450_000L))
                    range == UsageRange.DAYS_30 ->
                        Result.failure(IllegalStateException("30d query timed out"))
                    machineId == "lidge" ->
                        Result.failure(IllegalStateException("lidge unreachable"))
                    else -> Result.success(sampleSnapshot(range = range))
                }
            }
            val vm = UsageViewModel(repository = repo, initialRange = UsageRange.DAYS_7, autoLoad = false)
            vm.load()
            advanceUntilIdle()
            assertEquals(2_450_000L, vm.uiState.value.currentSnapshot?.totalTokens)

            // Failed range switch must NOT leave 7d totals displayed under 30d!
            vm.selectRange(UsageRange.DAYS_30)
            advanceUntilIdle()
            val failedRange = vm.uiState.value
            assertEquals(UsageRange.DAYS_30, failedRange.selectedRange)
            assertTrue(failedRange.loadState is UsageLoadState.Failed)
            assertNull("stale 7d snapshot must be cleared on failed 30d switch", failedRange.currentSnapshot)
            assertFalse(failedRange.isRefreshing)
            assertEquals("2 of 2 machines reporting · mac-studio", failedRange.fleetStatus.summaryLine())

            // Reload 7d cleanly, then fail a machine filter switch: snapshot clears but filter stays clearable!
            vm.selectRange(UsageRange.DAYS_7)
            advanceUntilIdle()
            assertNotNull(vm.uiState.value.currentSnapshot)

            vm.selectMachineFilter(nodeId = "lidge", label = "lidge")
            advanceUntilIdle()
            val failedMachine = vm.uiState.value
            assertEquals("lidge", failedMachine.selectedMachineId)
            assertEquals("lidge", failedMachine.activeMachineFilterLabel)
            assertNull("stale fleet snapshot must be cleared on failed machine switch", failedMachine.currentSnapshot)
            assertTrue(failedMachine.loadState is UsageLoadState.Failed)

            // Clearing machine filter recovers cleanly
            vm.selectMachineFilter(null)
            advanceUntilIdle()
            assertNull(vm.uiState.value.selectedMachineId)
            assertNull(vm.uiState.value.activeMachineFilterLabel)
            assertEquals(2_450_000L, vm.uiState.value.currentSnapshot?.totalTokens)
        }

    @Test
    fun sameScopeRefreshFailurePreservesValidSnapshot() = runTest(testDispatcher) {
        var calls = 0
        val repo = FakeUsageLedgerRepository { range, _ ->
            calls++
            if (calls == 1) {
                Result.success(sampleSnapshot(range = range, totalTokens = 3_100_000L))
            } else {
                Result.failure(RuntimeException("Transient relay hiccup"))
            }
        }
        val vm = UsageViewModel(repository = repo, autoLoad = false)
        vm.load()
        advanceUntilIdle()

        vm.refresh()
        advanceUntilIdle()

        val state = vm.uiState.value
        val failed = state.loadState as UsageLoadState.Failed
        assertEquals("Transient relay hiccup", failed.message)
        assertEquals(3_100_000L, state.currentSnapshot?.totalTokens)
        assertFalse(state.isRefreshing)
    }

    @Test
    fun rangeSwitchCancelsInFlightRequestAndMonotonicGuardDropsNonCooperativeLateResponse() =
        runTest(testDispatcher) {
            val deferred7d = CompletableDeferred<Result<UsageLedgerSnapshot>>()
            val deferred30d = CompletableDeferred<Result<UsageLedgerSnapshot>>()
            var nonCooperativeFinished = false

            val repo = object : UsageLedgerRepository {
                override suspend fun loadUsage(
                    range: UsageRange,
                    machineId: String?,
                ): Result<UsageLedgerSnapshot> = when (range) {
                    UsageRange.DAYS_7 -> withContext(NonCancellable) {
                        val res = deferred7d.await()
                        nonCooperativeFinished = true
                        res
                    }
                    UsageRange.DAYS_30 -> deferred30d.await()
                    UsageRange.ALL -> Result.success(sampleSnapshot(range = UsageRange.ALL))
                }
            }

            val vm = UsageViewModel(repository = repo, initialRange = UsageRange.DAYS_7, autoLoad = false)
            vm.load()
            advanceUntilIdle()

            // Switch to 30d while non-cooperative 7d request is still running
            vm.selectRange(UsageRange.DAYS_30)
            advanceUntilIdle()
            deferred30d.complete(Result.success(sampleSnapshot(range = UsageRange.DAYS_30, totalTokens = 4_200_000L)))
            advanceUntilIdle()

            // Now complete the non-cooperative 7d request AFTER 30d already succeeded!
            deferred7d.complete(Result.success(sampleSnapshot(range = UsageRange.DAYS_7, totalTokens = 111_000L)))
            advanceUntilIdle()

            assertTrue("non-cooperative 7d repo actually resumed and returned", nonCooperativeFinished)
            val loaded = vm.uiState.value.loadState as UsageLoadState.Loaded
            assertEquals(UsageRange.DAYS_30, loaded.snapshot.range)
            assertEquals(4_200_000L, loaded.snapshot.totalTokens)
        }

    @Test
    fun cooperativeRangeMachineAndRefreshSwitchesCancelPreviousRequest() = runTest(testDispatcher) {
        val gate = CompletableDeferred<Result<UsageLedgerSnapshot>>()
        var cancelCount = 0
        val repo = object : UsageLedgerRepository {
            override suspend fun loadUsage(
                range: UsageRange,
                machineId: String?,
            ): Result<UsageLedgerSnapshot> {
                if (range == UsageRange.DAYS_7 && machineId == null && cancelCount < 2) {
                    return try {
                        gate.await()
                    } catch (e: CancellationException) {
                        cancelCount++
                        throw e
                    }
                }
                return Result.success(sampleSnapshot(range = range, totalTokens = 5_000_000L))
            }
        }

        val vm = UsageViewModel(repository = repo, initialRange = UsageRange.DAYS_7, autoLoad = false)
        vm.load()
        advanceUntilIdle()

        // Refresh cancels in-flight initial load
        vm.refresh()
        advanceUntilIdle()
        assertEquals(1, cancelCount)

        // Machine filter switch cancels in-flight refresh
        vm.selectMachineFilter("mac-studio", "Mac Studio")
        advanceUntilIdle()
        assertEquals(2, cancelCount)
        assertEquals(5_000_000L, vm.uiState.value.currentSnapshot?.totalTokens)
    }

    @Test
    fun wrappedAndThrownCancellationNeverShowErrorOrLeaveRefreshingStuck() = runTest(testDispatcher) {
        var mode = 0
        val repo = FakeUsageLedgerRepository { range, _ ->
            when (mode) {
                0 -> Result.success(sampleSnapshot(range = range, totalTokens = 1_500_000L))
                1 -> Result.failure(CancellationException("wrapped cancellation"))
                else -> throw CancellationException("direct cancellation")
            }
        }

        val vm = UsageViewModel(repository = repo, autoLoad = false)
        vm.load()
        advanceUntilIdle()
        assertTrue(vm.uiState.value.loadState is UsageLoadState.Loaded)

        // Wrapped Result.failure(CancellationException) must NOT become UsageLoadState.Failed or stick refreshing
        mode = 1
        vm.refresh()
        advanceUntilIdle()
        assertFalse("wrapped cancellation must not stick isRefreshing", vm.uiState.value.isRefreshing)
        assertTrue(
            "wrapped cancellation must not display an error state",
            vm.uiState.value.loadState is UsageLoadState.Loaded,
        )

        // Direct throw CancellationException must also clear isRefreshing cleanly
        mode = 2
        vm.refresh()
        advanceUntilIdle()
        assertFalse("direct cancellation must not stick isRefreshing", vm.uiState.value.isRefreshing)
        assertTrue(
            "direct cancellation must not display an error state",
            vm.uiState.value.loadState is UsageLoadState.Loaded,
        )

        // No-snapshot active load cancellation settles to retryable Failed rather than infinite Loading/Idle
        val noSnapVm = UsageViewModel(
            repository = FakeUsageLedgerRepository { _, _ -> throw CancellationException("no-snap cancel") },
            autoLoad = false,
        )
        noSnapVm.load()
        advanceUntilIdle()
        assertTrue(
            "no-snapshot cancellation must settle to retryable Failed state",
            noSnapVm.uiState.value.loadState is UsageLoadState.Failed,
        )
        assertFalse(noSnapVm.uiState.value.isRefreshing)
    }

    @Test
    fun dayInspectionTogglesOnTapDropsStaleRawKeyOnReaggregationAndClearsOnRangeSwitch() =
        runTest(testDispatcher) {
            var bucketCount = 31
            val repo = FakeUsageLedgerRepository { range, _ ->
                val buckets = List(bucketCount) { i ->
                    UsageDailyBucket("2026-11-${i + 1}", "Day ${i + 1}", 100_000L, 1.0, 1)
                }
                Result.success(
                    sampleSnapshot(range = range).copy(dailyBuckets = buckets),
                )
            }
            val vm = UsageViewModel(repository = repo, autoLoad = false)
            vm.load()
            advanceUntilIdle()

            vm.selectDay("2026-11-2")
            assertEquals("2026-11-2", vm.uiState.value.selectedDayIso)
            assertNotNull(vm.uiState.value.selectedBucket)

            // Refresh from 31 -> 32 days groups buckets into range keys, dropping stale raw day key
            bucketCount = 32
            vm.refresh()
            advanceUntilIdle()
            assertNull(
                "stale raw day key must not survive after chart re-aggregation",
                vm.uiState.value.selectedDayIso,
            )
            assertNull(vm.uiState.value.selectedBucket)

            // Selecting an aggregated period key works and toggles off on second tap
            val firstGroupedIso = vm.uiState.value.currentSnapshot!!.chartBuckets.first().dayIso
            assertTrue("grouped key uses range format", firstGroupedIso.contains(".."))
            vm.selectDay(firstGroupedIso)
            assertEquals(firstGroupedIso, vm.uiState.value.selectedDayIso)
            assertNotNull(vm.uiState.value.selectedBucket)
            vm.selectDay(firstGroupedIso)
            assertNull(vm.uiState.value.selectedDayIso)

            // Selecting a bucket then switching range clears selection
            vm.selectDay(firstGroupedIso)
            vm.selectRange(UsageRange.ALL)
            advanceUntilIdle()
            assertNull(vm.uiState.value.selectedDayIso)
        }

    @Test
    fun chartAggregationBoundsLongHistoriesBackwardAndPreservesExactTotals() {
        val sevenDays = List(7) { i ->
            UsageDailyBucket("2026-12-${10 + i}", "Dec ${10 + i}", 100_000L * (i + 1), 1.0 * (i + 1), i + 1)
        }
        assertEquals(7, UsageChartMath.aggregateBuckets(sevenDays).size)

        val thirtyDays = List(30) { i ->
            UsageDailyBucket("2026-11-${i + 1}", "Day ${i + 1}", 50_000L, 0.5, 1)
        }
        assertEquals(30, UsageChartMath.aggregateBuckets(thirtyDays).size)

        val oneTwentyDays = List(120) { i ->
            UsageDailyBucket("day-$i", "D${i + 1}", 10_000L, 0.25, 2)
        }
        val aggregated120 = UsageChartMath.aggregateBuckets(oneTwentyDays)
        assertTrue(
            "120-day history must aggregate to <= 31 columns (was ${aggregated120.size})",
            aggregated120.size <= UsageChartMath.DEFAULT_MAX_COLUMNS,
        )
        assertEquals(
            "aggregated tokens must match raw sum exactly",
            oneTwentyDays.sumOf { it.totalTokens },
            aggregated120.sumOf { it.totalTokens },
        )
        assertEquals(
            "aggregated cost must match raw sum",
            oneTwentyDays.sumOf { it.costUsd },
            aggregated120.sumOf { it.costUsd },
            0.0001,
        )
        assertEquals(
            "aggregated sessions must match raw sum",
            oneTwentyDays.sumOf { it.sessions },
            aggregated120.sumOf { it.sessions },
        )

        // Backward grouping: 35 days with maxColumns=31 -> groupSize=2, so newest bin has 2 full days
        // and the single remainder sits at the oldest bin.
        val thirtyFiveDays = List(35) { i ->
            UsageDailyBucket("d-$i", "D${i + 1}", 100L, 0.1, 1)
        }
        val aggregated35 = UsageChartMath.aggregateBuckets(thirtyFiveDays)
        assertEquals(18, aggregated35.size)
        assertEquals("oldest bin absorbs remainder (1 day)", 100L, aggregated35.first().totalTokens)
        assertEquals("newest bin is full (2 days)", 200L, aggregated35.last().totalTokens)

        val oneYear = List(365) { i ->
            UsageDailyBucket("y-$i", "Y${i + 1}", 2_000L, 0.1, 1)
        }
        val aggregatedYear = UsageChartMath.aggregateBuckets(oneYear)
        assertTrue(aggregatedYear.size <= UsageChartMath.DEFAULT_MAX_COLUMNS)
        assertEquals(oneYear.sumOf { it.totalTokens }, aggregatedYear.sumOf { it.totalTokens })

        assertEquals("0", UsageFormatting.formatTokens(0L))
        assertEquals("842", UsageFormatting.formatTokens(842L))
        assertEquals("12.4K", UsageFormatting.formatTokens(12_400L))
        assertEquals("3.82M", UsageFormatting.formatTokens(3_820_000L))
        assertEquals("$0.00", UsageFormatting.formatUsd(0.0))
        assertEquals("$18.50", UsageFormatting.formatUsd(18.5))
        assertEquals("42%", UsageFormatting.formatPercent(0.42))
        assertEquals("<1%", UsageFormatting.formatPercent(0.003))
    }

    @Test
    fun usageUiSourcesEnforceTypographyFloor48dpChartSlotsAndZeroNestedBorders() {
        val screenSrc = readAndroidMainSource("features/usage/UsageScreen.kt")
        val componentsSrc = readAndroidMainSource("features/usage/UsageComponents.kt")
        val combined = screenSrc + "\n" + componentsSrc

        // Typography >= 12sp floor
        assertFalse("Usage UI must not use labelSmall (11sp)", combined.contains("labelSmall"))
        val sub12Sp = Regex("""\b([0-9]|10|11)\.sp\b""").findAll(combined).map { it.value }.toList()
        assertTrue("Found sub-12sp font sizes: $sub12Sp", sub12Sp.isEmpty())

        // Zero nested bordered buttons/banners (PHIL-01)
        assertFalse("Usage UI must not use GoatFeedbackBanner with nested OutlinedButton", combined.contains("GoatFeedbackBanner"))
        assertFalse("Usage UI must not nest OutlinedButton inside bordered surfaces", combined.contains("OutlinedButton"))

        // Guaranteed 48dp chart touch slots + fixed inspection bar height
        assertTrue("Chart bar slots must enforce 48dp width", componentsSrc.contains(".width(GoatTokens.MinTouchTarget)"))
        assertTrue("Chart must reserve fixed inspection header height (PHIL-04)", componentsSrc.contains(".height(ChartInspectionHeaderHeight)"))
        assertTrue("Usage components must use TabularFontFeature", combined.contains("TabularFontFeature"))

        // PHIL-07 ordering in UsageScreen
        val byMachinePos = screenSrc.indexOf("UsageSectionKind.BY_MACHINE")
        val chartPos = screenSrc.indexOf("UsageSectionKind.DAILY_TOKENS_CHART")
        val overviewPos = screenSrc.indexOf("UsageSectionKind.OVERVIEW_METRICS")
        val modelPos = screenSrc.indexOf("UsageSectionKind.MODEL_BREAKDOWN")
        assertTrue("UsageScreen must reference all PHIL-07 sections", overviewPos > 0 && chartPos > 0 && modelPos > 0 && byMachinePos > 0)
        assertTrue(
            "UsageScreen must place OVERVIEW -> CHART -> MODEL -> BY_MACHINE in order",
            overviewPos < chartPos && chartPos < modelPos && modelPos < byMachinePos,
        )
    }

    // -------------------------------------------------------------------------
    // 2. 6-Palette Curated Theme Canon — WCAG AA & zero #181818 legacy canvas
    // -------------------------------------------------------------------------

    @Test
    fun allSixCuratedPalettesExistInCanonicalOrderWithZeroLegacyCanvas() {
        assertEquals(6, GoatThemePalettes.all.size)
        assertEquals(
            listOf(
                GoatThemePaletteId.STOCK,
                GoatThemePaletteId.GOAT_CHAT,
                GoatThemePaletteId.GROVE,
                GoatThemePaletteId.OCEAN,
                GoatThemePaletteId.EMBER,
                GoatThemePaletteId.IRIS,
            ),
            GoatThemePalettes.all.map { it.id },
        )

        assertEquals(GoatThemePaletteId.STOCK, GoatThemePalettes.resolve("goat-code").id)
        assertEquals(GoatThemePaletteId.GOAT_CHAT, GoatThemePalettes.resolve("goat-chat-dark").id)
        assertEquals(GoatThemePaletteId.STOCK, GoatThemePalettes.resolve("unknown-id").id)

        val legacyCanvas = Color(0xFF181818)
        GoatThemePalettes.all.forEach { palette ->
            listOf(palette.light, palette.dark).forEach { tokens ->
                val surfaces = listOf(
                    tokens.screen,
                    tokens.card,
                    tokens.groupedCard,
                    tokens.navSurface,
                    tokens.terminalCanvas,
                )
                surfaces.forEach { color ->
                    assertNotEquals(
                        "${palette.id} (${if (tokens.isDark) "dark" else "light"}) must never use legacy #181818 canvas",
                        legacyCanvas,
                        color,
                    )
                    assertNotEquals(
                        "${palette.id} must never use pure #000000 surface",
                        Color.Black,
                        color,
                    )
                }
            }
        }
    }

    @Test
    fun allSixPalettesMeetWcagAaTextUiAndSelectedMachineRowContrastInLightAndDark() {
        GoatThemePalettes.all.forEach { palette ->
            verifyPaletteContrast("${palette.id.id}-light", palette.light)
            verifyPaletteContrast("${palette.id.id}-dark", palette.dark)
        }
    }

    @Test
    fun allSixPalettesKeepMonochromePrimaryControls() {
        GoatThemePalettes.all.forEach { palette ->
            listOf(palette.light, palette.dark).forEach { tokens ->
                assertTrue(
                    "${palette.id} primary ink must remain monochrome",
                    chroma(tokens.primary) <= 0.06f,
                )
                assertTrue(
                    "${palette.id} switchActiveTrack must remain monochrome",
                    chroma(tokens.switchActiveTrack) <= 0.06f,
                )
            }
        }
    }

    // -------------------------------------------------------------------------
    // 3. GoatHaptics — semantic dispatch, mute, reduce-motion & API mapping
    // -------------------------------------------------------------------------

    @Test
    fun goatHapticsDispatchesAllSemanticCuesAndRespectsMuteAndReduceMotion() {
        val engine = RecordingGoatHapticEngine()
        assertTrue(engine.selection())
        assertTrue(engine.lightTap())
        assertTrue(engine.mediumImpact())
        assertTrue(engine.success())
        assertTrue(engine.warning())
        assertTrue(engine.error())
        assertTrue(engine.longPress())
        assertEquals(
            listOf(
                GoatHapticCue.SELECTION,
                GoatHapticCue.LIGHT_TAP,
                GoatHapticCue.MEDIUM_IMPACT,
                GoatHapticCue.SUCCESS,
                GoatHapticCue.WARNING,
                GoatHapticCue.ERROR,
                GoatHapticCue.LONG_PRESS,
            ),
            engine.dispatchedCues,
        )
        assertTrue(engine.suppressedCues.isEmpty())

        // Muted suppresses everything
        engine.reset()
        engine.policy = GoatHapticPolicy(isMuted = true)
        GoatHapticCue.entries.forEach { cue ->
            assertFalse("muted policy must suppress $cue", engine.perform(cue))
        }
        assertTrue(engine.dispatchedCues.isEmpty())
        assertEquals(GoatHapticCue.entries.toList(), engine.suppressedCues)

        // Reduce motion (default allowEssentialOnReduceMotion = false) suppresses all cues
        engine.reset()
        engine.policy = GoatHapticPolicy(reduceMotionEnabled = true)
        GoatHapticCue.entries.forEach { cue ->
            assertFalse("reduce-motion policy must suppress $cue", engine.perform(cue))
        }
        assertTrue(engine.dispatchedCues.isEmpty())

        // Reduce motion with essential cues allowed dispatches only WARNING & ERROR
        engine.reset()
        engine.policy = GoatHapticPolicy(
            reduceMotionEnabled = true,
            allowEssentialOnReduceMotion = true,
        )
        assertFalse(engine.selection())
        assertFalse(engine.lightTap())
        assertFalse(engine.mediumImpact())
        assertFalse(engine.success())
        assertTrue(engine.warning())
        assertTrue(engine.error())
        assertEquals(listOf(GoatHapticCue.WARNING, GoatHapticCue.ERROR), engine.dispatchedCues)

        // Muted always beats allowEssentialOnReduceMotion
        engine.reset()
        engine.policy = GoatHapticPolicy(
            isMuted = true,
            reduceMotionEnabled = true,
            allowEssentialOnReduceMotion = true,
        )
        assertFalse(engine.error())
        assertTrue(engine.dispatchedCues.isEmpty())
    }

    @Test
    fun composeAndAndroidHapticMappingsCoverApiLevelsCleanly() {
        val dispatched = mutableListOf<HapticFeedbackType>()
        val fakeComposeHaptic = object : HapticFeedback {
            override fun performHapticFeedback(hapticFeedbackType: HapticFeedbackType) {
                dispatched += hapticFeedbackType
            }
        }
        val composeEngine = ComposeGoatHapticEngine(fakeComposeHaptic)
        assertTrue(composeEngine.selection())
        assertTrue(composeEngine.mediumImpact())
        assertEquals(
            listOf(HapticFeedbackType.TextHandleMove, HapticFeedbackType.LongPress),
            dispatched,
        )

        val mutedComposeEngine = ComposeGoatHapticEngine(
            hapticFeedback = fakeComposeHaptic,
            policy = GoatHapticPolicy(isMuted = true),
        )
        assertFalse(mutedComposeEngine.selection())
        assertEquals(2, dispatched.size)

        assertFalse(NoOpGoatHapticEngine.selection())

        assertEquals(
            HapticFeedbackConstants.CLOCK_TICK,
            GoatHapticMapping.toAndroidConstant(GoatHapticCue.SELECTION, sdkInt = Build.VERSION_CODES.N),
        )
        assertEquals(
            HapticFeedbackConstants.CONFIRM,
            GoatHapticMapping.toAndroidConstant(GoatHapticCue.SUCCESS, sdkInt = Build.VERSION_CODES.R),
        )
        assertEquals(
            HapticFeedbackConstants.REJECT,
            GoatHapticMapping.toAndroidConstant(GoatHapticCue.ERROR, sdkInt = Build.VERSION_CODES.R),
        )
        assertEquals(
            HapticFeedbackConstants.SEGMENT_TICK,
            GoatHapticMapping.toAndroidConstant(
                GoatHapticCue.SELECTION,
                sdkInt = Build.VERSION_CODES.UPSIDE_DOWN_CAKE,
            ),
        )
    }

    // -------------------------------------------------------------------------
    // Helpers
    // -------------------------------------------------------------------------

    private fun verifyPaletteContrast(label: String, palette: GoatColorTokens) {
        val surfaces = mapOf(
            "screen" to palette.screen,
            "card" to palette.card,
            "groupedCard" to palette.groupedCard,
            "navSurface" to palette.navSurface,
        )
        val textTokens = mapOf(
            "foreground" to palette.foreground,
            "foregroundMuted" to palette.foregroundMuted,
            "foregroundTertiary" to palette.foregroundTertiary,
            "link" to palette.link,
            "danger" to palette.danger,
            "warning" to palette.warning,
            "attention" to palette.attention,
            "statusOnline" to palette.statusOnline,
            "prOpen" to palette.prOpen,
            "prClosed" to palette.prClosed,
            "prMerged" to palette.prMerged,
            "prDraft" to palette.prDraft,
        )
        textTokens.forEach { (textName, ink) ->
            surfaces.forEach { (surfaceName, surface) ->
                val ratio = contrast(ink, surface)
                assertTrue(
                    "$label: $textName on $surfaceName is ${"%.2f".format(ratio)}:1 (< 4.5:1)",
                    ratio >= 4.5,
                )
            }
        }
        assertTrue(
            "$label: onPrimary on primary",
            contrast(palette.onPrimary, palette.primary) >= 4.5,
        )
        assertTrue(
            "$label: terminalForeground on terminalCanvas",
            contrast(palette.terminalForeground, palette.terminalCanvas) >= 4.5,
        )
        assertTrue(
            "$label: terminalMuted on terminalCanvas",
            contrast(palette.terminalMuted, palette.terminalCanvas) >= 4.5,
        )
        assertTrue(
            "$label: warning on warningSurface",
            contrast(palette.warning, palette.warningSurface) >= 4.5,
        )
        assertTrue(
            "$label: danger on dangerSurface",
            contrast(palette.danger, palette.dangerSurface) >= 4.5,
        )

        // UI control contrast >= 3.0:1
        surfaces.forEach { (surfaceName, surface) ->
            assertTrue(
                "$label: primary control on $surfaceName",
                contrast(palette.primary, surface) >= 3.0,
            )
            assertTrue(
                "$label: focus ring on $surfaceName",
                contrast(palette.focus, surface) >= 3.0,
            )
        }
        assertTrue(
            "$label: switchActiveThumb on switchActiveTrack",
            contrast(palette.switchActiveThumb, palette.switchActiveTrack) >= 3.0,
        )
        assertTrue(
            "$label: switchInactiveThumb on switchInactiveTrack",
            contrast(palette.switchInactiveThumb, palette.switchInactiveTrack) >= 3.0,
        )

        // Selected By-machine row monochrome contrast (PHIL-01 / PHIL-03)
        val selectedMachine = usageMachineRowColors(selected = true, colors = palette)
        assertTrue(
            "$label: selected machine row container vs card >= 3.0:1",
            contrast(selectedMachine.container, palette.card) >= 3.0,
        )
        assertTrue(
            "$label: selected machine row text vs container >= 4.5:1",
            contrast(selectedMachine.content, selectedMachine.container) >= 4.5,
        )
        assertTrue(
            "$label: selected machine row secondary text vs container >= 4.5:1",
            contrast(selectedMachine.secondaryContent, selectedMachine.container) >= 4.5,
        )
        assertTrue(
            "$label: selected machine row warning tint vs container >= 4.5:1",
            contrast(selectedMachine.warningTint, selectedMachine.container) >= 4.5,
        )

        // Luminance stepping matches Recessed Precision
        if (palette.isDark) {
            assertTrue("$label: screen < card", luminance(palette.screen) < luminance(palette.card))
            assertTrue("$label: card < groupedCard", luminance(palette.card) < luminance(palette.groupedCard))
        } else {
            assertTrue("$label: card > screen", luminance(palette.card) > luminance(palette.screen))
            assertTrue("$label: screen > groupedCard", luminance(palette.screen) > luminance(palette.groupedCard))
        }
    }

    private fun sampleSnapshot(
        range: UsageRange,
        totalTokens: Long = 2_450_000L,
    ): UsageLedgerSnapshot = UsageLedgerSnapshot(
        range = range,
        fleetStatus = UsageFleetStatus(
            reportingCount = 2,
            totalMachines = 2,
            viaHostLabel = "mac-studio",
        ),
        totalTokens = totalTokens,
        costUsd = 14.80,
        cachedInputTokens = 1_620_000L,
        cacheSavingsUsd = 9.40,
        activeSessions = 14,
        dailyBuckets = listOf(
            UsageDailyBucket("2026-12-17", "Dec 17", 650_000L, 3.80, sessions = 4),
            UsageDailyBucket("2026-12-18", "Dec 18", 980_000L, 6.10, sessions = 6),
            UsageDailyBucket("2026-12-19", "Dec 19", 820_000L, 4.90, sessions = 4),
        ),
        models = listOf(
            UsageModelBreakdown(
                modelId = "claude-sonnet-4",
                displayName = "Claude Sonnet 4",
                providerName = "Anthropic",
                totalTokens = 1_550_000L,
                costUsd = 9.60,
                tokenShare = 0.63,
            ),
            UsageModelBreakdown(
                modelId = "gpt-6.3-astra",
                displayName = "GPT-6.3 Astra",
                providerName = "OpenAI",
                totalTokens = 900_000L,
                costUsd = 5.20,
                tokenShare = 0.37,
            ),
        ),
        machines = listOf(
            UsageMachineBreakdown(
                nodeId = "mac-studio",
                name = "Mac Studio",
                status = UsageMachineStatus.REPORTING,
                totalTokens = 1_750_000L,
                costUsd = 10.60,
            ),
            UsageMachineBreakdown(
                nodeId = "lidge",
                name = "lidge",
                status = UsageMachineStatus.REPORTING,
                totalTokens = 700_000L,
                costUsd = 4.20,
            ),
        ),
    )

    private class FakeUsageLedgerRepository(
        private val loader: suspend (UsageRange, String?) -> Result<UsageLedgerSnapshot>,
    ) : UsageLedgerRepository {
        override suspend fun loadUsage(
            range: UsageRange,
            machineId: String?,
        ): Result<UsageLedgerSnapshot> = loader(range, machineId)
    }

    private fun readAndroidMainSource(relativePath: String): String {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile/$relativePath"),
            File("app/src/main/java/si/goat/mobile/$relativePath"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile/$relativePath"),
        )
        return candidates.firstOrNull { it.isFile }?.readText()
            ?: error("Missing source file $relativePath from ${File(".").absolutePath}")
    }

    private fun channel(value: Float): Double {
        val c = value.toDouble()
        return if (c <= 0.04045) c / 12.92 else ((c + 0.055) / 1.055).pow(2.4)
    }

    private fun luminance(color: Color): Double =
        0.2126 * channel(color.red) + 0.7152 * channel(color.green) + 0.0722 * channel(color.blue)

    private fun contrast(a: Color, b: Color): Double {
        val la = luminance(a)
        val lb = luminance(b)
        return (max(la, lb) + 0.05) / (min(la, lb) + 0.05)
    }

    private fun chroma(color: Color): Float =
        maxOf(color.red, color.green, color.blue) - minOf(color.red, color.green, color.blue)
}
