package si.goat.mobile

import android.content.res.Configuration
import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.Locale
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.max
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestDiffStat
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestFilterOptionKind
import si.goat.mobile.features.prs.data.PullRequestFilterOptions
import si.goat.mobile.features.prs.data.PullRequestFilterOptionsInput
import si.goat.mobile.features.prs.data.PullRequestLabel
import si.goat.mobile.features.prs.data.PullRequestListEntry
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestMergeability
import si.goat.mobile.features.prs.data.PullRequestProviderSummary
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestRefreshSignals
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.list.InMemoryPullRequestListPreferencesStore
import si.goat.mobile.features.prs.list.PullRequestFilterSearchStateHolder
import si.goat.mobile.features.prs.list.PullRequestListStateHolder
import si.goat.mobile.features.usage.UsageEnvironmentSummary
import si.goat.mobile.features.usage.UsageFormatting
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageTab
import si.goat.mobile.features.usage.UsageViewModel
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.preview.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class Beta10KoAndParallel20HostTest {

    private lateinit var savedDefaultLocale: Locale

    @Before
    fun setUp() {
        savedDefaultLocale = Locale.getDefault()
    }

    @After
    fun tearDown() {
        Locale.setDefault(savedDefaultLocale)
        Dispatchers.resetMain()
    }

    // ---- Task 1A: UsageViewModel 20-host refresh_providers bounded concurrency & isolation ----

    @Test
    fun usageViewModel_refreshProvidersRunsInBoundedParallelWithSupervisorIsolationAndCancellation() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        val utc = ZoneId.of("UTC")
        val nowMs = ZonedDateTime.of(2026, 12, 21, 9, 0, 0, 0, utc).toInstant().toEpochMilli()

        val envs = (1..20).map { i ->
            UsageEnvironmentSummary(
                environmentId = "env-$i",
                label = "Host $i",
                localNodeId = "node-$i",
                connected = true,
            )
        }

        val inFlight = AtomicInteger(0)
        val peakInFlight = AtomicInteger(0)
        val startedHosts = CopyOnWriteArrayList<String>()
        val completedHosts = CopyOnWriteArrayList<String>()
        val slowHostGate = CompletableDeferred<Unit>()
        var limitsRefreshed = false

        val client = object : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
            override val liveViewDispatcher: CoroutineDispatcher = dispatcher

            override suspend fun loadUsageSummary(
                window: UsageWindowRequest,
                environmentIds: Set<String>?,
                refresh: Boolean,
            ): CoreValueResult<UsageSnapshotData> = CoreValueResult.Success(
                UsageSnapshotData(window = window, environments = envs),
            )

            override suspend fun refreshUsageLimits(
                environmentIds: Set<String>?,
            ): CoreValueResult<UsageSnapshotData> {
                limitsRefreshed = true
                return CoreValueResult.Success(
                    UsageSnapshotData(
                        window = UsageWindowRequest("2026-12-15", "2026-12-21", "UTC"),
                        environments = envs,
                    ),
                )
            }

            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                val envId = environmentId.orEmpty()
                startedHosts.add(envId)
                val cur = inFlight.incrementAndGet()
                peakInFlight.accumulateAndGet(cur, ::max)
                try {
                    when (envId) {
                        "env-1" -> slowHostGate.await()
                        "env-2" -> throw IllegalStateException("offline host boom")
                        "env-3" -> {
                            delay(10)
                            return CoreValueResult.Failure("host offline", isUnavailable = true)
                        }
                        else -> delay(10)
                    }
                    completedHosts.add(envId)
                    return CoreValueResult.Success("{}")
                } finally {
                    inFlight.decrementAndGet()
                }
            }

            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
        }

        val vm = UsageViewModel(
            coreClient = client,
            initialTabParam = "limits",
            clock = { nowMs },
            zoneId = utc,
            autoLoad = true,
        )
        advanceUntilIdle()
        assertEquals(UsageTab.LIMITS, vm.uiState.value.tab)

        // Trigger LIMITS refresh across 20 hosts.
        vm.refresh()
        advanceTimeBy(500)
        runCurrent()

        // While env-1 is stalled on slowHostGate, the other 19 hosts must have started and completed via the remaining permits!
        assertTrue(
            "Expected parallel bounded concurrency in 2..4, observed peak=${peakInFlight.get()}",
            peakInFlight.get() in 2..4,
        )
        assertTrue(
            "One slow host (env-1) must NOT stall the other 19 hosts; started=${startedHosts.size}, completed=${completedHosts.size}",
            completedHosts.size >= 17,
        )

        // Unblock slow host -> refresh completes and calls refreshUsageLimits cleanly.
        slowHostGate.complete(Unit)
        advanceUntilIdle()
        assertTrue("refreshUsageLimits must run even after env-2 threw and env-3 failed", limitsRefreshed)
        assertEquals(20, startedHosts.distinct().size)
        assertFalse(vm.uiState.value.isRefreshing)

        // Verify cancellation stops remaining queued hosts without swallowing CancellationException.
        val cancelGate = CompletableDeferred<Unit>()
        val cancelStarted = AtomicInteger(0)
        val cancelClient = object : GoatCoreClient by client, LiveViewHostRpc by client {
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                cancelStarted.incrementAndGet()
                cancelGate.await()
                return CoreValueResult.Success("{}")
            }
        }
        val cancelVm = UsageViewModel(
            coreClient = cancelClient,
            initialTabParam = "limits",
            clock = { nowMs },
            zoneId = utc,
            autoLoad = true,
        )
        advanceUntilIdle()
        cancelVm.refresh()
        runCurrent()
        // Only at most 4 permits should have entered performLiveViewRpc while blocked.
        assertEquals(4, cancelStarted.get())

        // Superseding load cancels the prior refresh job cleanly.
        cancelVm.load(refresh = false)
        advanceUntilIdle()
        assertEquals("Cancelled refresh must not leak queued hosts after cancellation", 4, cancelStarted.get())
        assertFalse(cancelVm.uiState.value.isRefreshing)
    }

    // ---- Task 1B: PullRequestListStateHolder 20-host bounded concurrency, progressive publish & isolation ----

    private fun makePrEntry(hostIdx: Int, number: Int, zeroStats: Boolean = false): PullRequestListEntry =
        PullRequestListEntry(
            provider = "github",
            host = "github.com",
            projectId = "proj-$hostIdx",
            projectTitle = "repo-$hostIdx",
            repository = "goat-si/repo-$hostIdx",
            number = number,
            title = "PR #$number on host $hostIdx",
            url = "https://github.com/goat-si/repo-$hostIdx/pull/$number",
            author = PullRequestActor("jun"),
            headBranch = "feat-$hostIdx",
            baseBranch = "main",
            state = PullRequestState.OPEN,
            isDraft = false,
            mergeability = PullRequestMergeability.MERGEABLE,
            additions = if (zeroStats) 0 else 10,
            deletions = if (zeroStats) 0 else 2,
            createdAt = "2026-12-21T00:00:${"%02d".format(Locale.US, hostIdx)}Z",
            updatedAt = "2026-12-21T00:00:${"%02d".format(Locale.US, hostIdx)}Z",
            viewerReviewRequested = false,
            labels = emptyList(),
        )

    private fun make20Envs(): List<PullRequestEnvironment> = (1..20).map { i ->
        PullRequestEnvironment(
            id = "env-${"%02d".format(Locale.US, i)}",
            name = "Host $i",
            connected = true,
            canWriteSourceControl = true,
            canOperate = true,
            canWatch = true,
            linksThreads = true,
            reviewGuidesEnabled = false,
            canManageThreadLinks = false,
        )
    }

    @Test
    fun pullRequestListStateHolder_20HostReloadRefreshAndStatsUseBoundedConcurrencyAndSupervisorIsolation() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val envs = make20Envs()

        val listInFlight = AtomicInteger(0)
        val listPeak = AtomicInteger(0)
        val slowListGate = CompletableDeferred<Unit>()
        var failHost2WithThrow = true
        var gateHost1 = true

        val statsInFlight = AtomicInteger(0)
        val statsPeak = AtomicInteger(0)
        val statsRequestedEnvs = CopyOnWriteArrayList<String>()

        val fakeClient = object : GoatCoreClient by PreviewGoatCoreClient() {
            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
                CoreValueResult.Success(envs)

            override suspend fun invalidatePullRequests(
                environmentId: String,
                ref: PullRequestRef?,
            ): CoreValueResult<Unit> {
                if (environmentId == "env-02" && failHost2WithThrow) {
                    throw IllegalStateException("invalidate boom on env-02")
                }
                delay(5)
                return CoreValueResult.Success(Unit)
            }

            override suspend fun listPullRequests(
                environmentId: String,
                input: PullRequestListInput,
            ): CoreValueResult<PullRequestListResult> {
                val cur = listInFlight.incrementAndGet()
                listPeak.accumulateAndGet(cur, ::max)
                try {
                    val idx = environmentId.removePrefix("env-").toInt()
                    if (environmentId == "env-01" && gateHost1) {
                        slowListGate.await()
                    }
                    if (environmentId == "env-02" && failHost2WithThrow) {
                        throw IllegalStateException("list boom on env-02")
                    }
                    delay(10)
                    val entry = makePrEntry(idx, 100 + idx, zeroStats = idx >= 13)
                    return CoreValueResult.Success(
                        PullRequestListResult(
                            viewers = mapOf("github.com" to "jun"),
                            providers = listOf(PullRequestProviderSummary("github.com", "github", true, 1, true, null)),
                            entries = listOf(entry),
                            errors = emptyList(),
                            truncated = false,
                            nextCursors = emptyMap(),
                        ),
                    )
                } finally {
                    listInFlight.decrementAndGet()
                }
            }

            override suspend fun loadPullRequestListStats(
                environmentId: String,
                refs: List<PullRequestRef>,
            ): CoreValueResult<List<PullRequestDiffStat>> {
                statsRequestedEnvs.add(environmentId)
                val cur = statsInFlight.incrementAndGet()
                statsPeak.accumulateAndGet(cur, ::max)
                try {
                    if (environmentId == "env-15") {
                        throw IllegalStateException("stats boom on env-15")
                    }
                    delay(15)
                    return CoreValueResult.Success(
                        refs.map { PullRequestDiffStat(it.projectId, it.repository, it.number, 42, 7, it.host) },
                    )
                } finally {
                    statsInFlight.decrementAndGet()
                }
            }
        }

        val holder = PullRequestListStateHolder(
            coreClient = fakeClient,
            preferencesStore = InMemoryPullRequestListPreferencesStore(),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        holder.start()
        advanceTimeBy(500)
        runCurrent()

        // Bounded concurrency: 2..4 concurrent list RPCs (not 1 serial, not 20 unbounded!).
        assertTrue(
            "Expected reload bounded concurrency in 2..4, got peak=${listPeak.get()}",
            listPeak.get() in 2..4,
        )
        // Progressive publish + supervisor isolation: while env-01 is stalled and env-02 threw,
        // the other 18 hosts are ALREADY rendered in uiState!
        assertEquals(
            "Expected 18 fast hosts published while env-01 is stalled and env-02 threw",
            18,
            holder.uiState.value.entries.size,
        )
        assertFalse("isPending must clear once fast hosts publish", holder.uiState.value.isPending)

        // Release env-01 -> 19 hosts total succeed, env-02 recorded as error, and stats hydrate in parallel!
        slowListGate.complete(Unit)
        advanceTimeBy(500)
        runCurrent()
        assertEquals(19, holder.uiState.value.entries.size)
        assertTrue(
            "hydrateVisibleStats must run in bounded parallel (2..4), got peak=${statsPeak.get()}",
            statsPeak.get() in 2..4,
        )
        // env-15 threw during stats hydration, but the other 7 zero-stat visible hosts hydrated to +42/-7!
        val hydratedCount = holder.uiState.value.entries.count { it.entry.additions == 42 && it.entry.deletions == 7 }
        assertEquals("Expected all 7 non-failing visible zero-stat hosts to hydrate despite env-15 throw", 7, hydratedCount)

        // Now verify refresh() bounded concurrency & isolation across 20 hosts.
        gateHost1 = false
        listPeak.set(0)
        holder.refresh()
        advanceTimeBy(500)
        runCurrent()
        assertTrue(
            "Expected refresh bounded concurrency in 2..4, got peak=${listPeak.get()}",
            listPeak.get() in 2..4,
        )
        assertFalse("refreshing must clear even when env-02 throws", holder.uiState.value.refreshing)
        assertEquals(19, holder.uiState.value.entries.size)
    }

    @Test
    fun pullRequestListStateHolder_loadMoreUsesBoundedConcurrencyAndIsolatesFailures() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val envs = make20Envs().take(8)
        val loadMoreInFlight = AtomicInteger(0)
        val loadMorePeak = AtomicInteger(0)

        val client = object : GoatCoreClient by PreviewGoatCoreClient() {
            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
                CoreValueResult.Success(envs)

            override suspend fun listPullRequests(
                environmentId: String,
                input: PullRequestListInput,
            ): CoreValueResult<PullRequestListResult> {
                val idx = environmentId.removePrefix("env-").toInt()
                if (input.cursors.isNullOrEmpty()) {
                    return CoreValueResult.Success(
                        PullRequestListResult(
                            viewers = mapOf("github.com" to "jun"),
                            providers = listOf(PullRequestProviderSummary("github.com", "github", true, 1, true, null)),
                            entries = listOf(makePrEntry(idx, 100 + idx)),
                            errors = emptyList(),
                            truncated = true,
                            nextCursors = mapOf("proj-$idx" to "cursor-$idx-1"),
                        ),
                    )
                }
                val cur = loadMoreInFlight.incrementAndGet()
                loadMorePeak.accumulateAndGet(cur, ::max)
                try {
                    if (environmentId == "env-02") throw IllegalStateException("loadMore boom")
                    delay(15)
                    return CoreValueResult.Success(
                        PullRequestListResult(
                            viewers = mapOf("github.com" to "jun"),
                            providers = listOf(PullRequestProviderSummary("github.com", "github", true, 1, true, null)),
                            entries = listOf(makePrEntry(idx, 200 + idx)),
                            errors = emptyList(),
                            truncated = false,
                            nextCursors = emptyMap(),
                        ),
                    )
                } finally {
                    loadMoreInFlight.decrementAndGet()
                }
            }
        }

        val holder = PullRequestListStateHolder(
            coreClient = client,
            preferencesStore = InMemoryPullRequestListPreferencesStore(),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        holder.start()
        advanceTimeBy(300)
        runCurrent()
        assertEquals(8, holder.uiState.value.entries.size)
        assertTrue(holder.uiState.value.hasMore)

        holder.loadMore()
        advanceTimeBy(300)
        runCurrent()

        assertTrue("Expected loadMore bounded concurrency in 2..4, got peak=${loadMorePeak.get()}", loadMorePeak.get() in 2..4)
        assertFalse("loadingMore must clear even when env-02 throws", holder.uiState.value.loadingMore)
        assertEquals("7 non-failing hosts must append page 2 entries (8 + 7 = 15)", 15, holder.uiState.value.entries.size)
        assertTrue(holder.uiState.value.loadMoreError.orEmpty().contains("loadMore boom"))
    }

    @Test
    fun pullRequestListStateHolder_sameScopeSupersedingReloadDoesNotClobberIsPending() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val envs = make20Envs().take(4)
        val firstWaveGate = CompletableDeferred<Unit>()
        val secondWaveGate = CompletableDeferred<Unit>()
        val wave = AtomicInteger(1)

        val client = object : GoatCoreClient by PreviewGoatCoreClient() {
            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
                CoreValueResult.Success(envs)

            override suspend fun listPullRequests(
                environmentId: String,
                input: PullRequestListInput,
            ): CoreValueResult<PullRequestListResult> {
                val idx = environmentId.removePrefix("env-").toInt()
                val myWave = wave.get()
                if (myWave == 1) {
                    firstWaveGate.await()
                } else {
                    secondWaveGate.await()
                }
                return CoreValueResult.Success(
                    PullRequestListResult(
                        viewers = mapOf("github.com" to "jun"),
                        providers = listOf(PullRequestProviderSummary("github.com", "github", true, 1, true, null)),
                        entries = listOf(makePrEntry(idx, myWave * 100 + idx)),
                        errors = emptyList(),
                        truncated = false,
                        nextCursors = emptyMap(),
                    ),
                )
            }
        }

        val holder = PullRequestListStateHolder(
            coreClient = client,
            preferencesStore = InMemoryPullRequestListPreferencesStore(),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        holder.start()
        runCurrent()
        assertTrue("Wave 1 should be pending while blocked", holder.uiState.value.isPending)

        // Supersede wave 1 on the exact same scope via PullRequestRefreshSignals.changed(...).
        wave.set(2)
        PullRequestRefreshSignals.changed(PullRequestTarget("env-01", "proj-1", "goat-si/repo-1", 101))
        runCurrent()

        // Dead wave 1's finally MUST NOT clobber wave 2's isPending=true!
        assertTrue("Superseded wave 1 finally must NOT clear wave 2 isPending", holder.uiState.value.isPending)

        secondWaveGate.complete(Unit)
        advanceTimeBy(100)
        runCurrent()
        assertFalse(holder.uiState.value.isPending)
        assertEquals(4, holder.uiState.value.entries.size)
        assertTrue(holder.uiState.value.entries.all { it.entry.number >= 200 })
    }

    @Test
    fun pullRequestListStateHolder_refreshCancelsInFlightLoadJobAndRespectsFourRpcCap() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val envs = make20Envs().take(10)
        val staleSlowGate = CompletableDeferred<Unit>()
        val inFlight = AtomicInteger(0)
        val peak = AtomicInteger(0)
        val refreshedEnvs = CopyOnWriteArrayList<String>()

        val client = object : GoatCoreClient by PreviewGoatCoreClient() {
            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
                CoreValueResult.Success(envs)

            override suspend fun invalidatePullRequests(
                environmentId: String,
                ref: PullRequestRef?,
            ): CoreValueResult<Unit> {
                refreshedEnvs.add(environmentId)
                return CoreValueResult.Success(Unit)
            }

            override suspend fun listPullRequests(
                environmentId: String,
                input: PullRequestListInput,
            ): CoreValueResult<PullRequestListResult> {
                val cur = inFlight.incrementAndGet()
                peak.accumulateAndGet(cur, ::max)
                try {
                    val idx = environmentId.removePrefix("env-").toInt()
                    val isRefresh = environmentId in refreshedEnvs
                    if (!isRefresh && environmentId == "env-01") {
                        staleSlowGate.await()
                    }
                    delay(15)
                    val number = if (isRefresh) 900 + idx else 100 + idx
                    return CoreValueResult.Success(
                        PullRequestListResult(
                            viewers = mapOf("github.com" to "jun"),
                            providers = listOf(PullRequestProviderSummary("github.com", "github", true, 1, true, null)),
                            entries = listOf(makePrEntry(idx, number)),
                            errors = emptyList(),
                            truncated = false,
                            nextCursors = emptyMap(),
                        ),
                    )
                } finally {
                    inFlight.decrementAndGet()
                }
            }
        }

        val holder = PullRequestListStateHolder(
            coreClient = client,
            preferencesStore = InMemoryPullRequestListPreferencesStore(),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        holder.start()
        advanceTimeBy(300)
        runCurrent()
        // 9 fast hosts published while env-01 is still stalled in loadJob.
        assertEquals(9, holder.uiState.value.entries.size)
        assertFalse(holder.uiState.value.isPending)

        // User triggers pull-to-refresh while loadJob's env-01 is still stalled!
        peak.set(0)
        holder.refresh()
        advanceTimeBy(300)
        runCurrent()

        // Complete the old gate AFTER refresh finishes — stale loadJob must have been cancelled and must NOT overwrite #901 with #101!
        staleSlowGate.complete(Unit)
        advanceTimeBy(100)
        runCurrent()

        assertTrue("Refresh cancelling loadJob must stay within Semaphore(4) cap, got peak=${peak.get()}", peak.get() in 2..4)
        assertFalse(holder.uiState.value.refreshing)
        assertEquals(10, holder.uiState.value.entries.size)
        val env1Entry = holder.uiState.value.entries.first { it.environmentId == "env-01" }
        assertEquals("Stale pre-refresh loadJob must NOT overwrite refreshed env-01 (#901)", 901, env1Entry.entry.number)
    }

    @Test
    fun pullRequestFilterSearchStateHolder_usesBoundedConcurrencyAndSupervisorIsolation() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val envIds = (1..12).map { "env-$it" }
        val inFlight = AtomicInteger(0)
        val peak = AtomicInteger(0)

        val client = object : GoatCoreClient by PreviewGoatCoreClient() {
            override suspend fun loadPullRequestFilterOptions(
                environmentId: String,
                input: PullRequestFilterOptionsInput,
            ): CoreValueResult<PullRequestFilterOptions> {
                val cur = inFlight.incrementAndGet()
                peak.accumulateAndGet(cur, ::max)
                try {
                    if (environmentId == "env-2") throw IllegalStateException("filter boom")
                    delay(10)
                    return CoreValueResult.Success(
                        PullRequestFilterOptions(
                            labels = listOf(PullRequestLabel("lbl-$environmentId", "#112233")),
                            authors = emptyList(),
                            truncated = false,
                        ),
                    )
                } finally {
                    inFlight.decrementAndGet()
                }
            }
        }

        val searchHolder = PullRequestFilterSearchStateHolder(
            kind = PullRequestFilterOptionKind.LABELS,
            environmentId = null,
            environmentIds = envIds,
            suggestions = emptyList(),
            initialLabelColors = emptyMap(),
            coreClient = client,
            preferencesStore = InMemoryPullRequestListPreferencesStore(),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        searchHolder.start()
        advanceTimeBy(500)
        runCurrent()

        assertTrue("Expected filter search bounded concurrency in 2..4, got peak=${peak.get()}", peak.get() in 2..4)
        assertFalse(searchHolder.uiState.value.waiting)
        assertTrue("Failure on env-2 must surface failed=true while preserving other 11 hosts", searchHolder.uiState.value.failed)
        assertEquals(11, searchHolder.uiState.value.rows.size)
    }

    // ---- Task 2: UsageFormatting active locale (Locale.getDefault()) + numeric safety ----

    @Test
    fun usageFormatting_tracksActiveLocaleDynamicallyAndPreservesNumericSafety() {
        val utc = ZoneId.of("UTC")
        val resetEpoch = ZonedDateTime.of(2026, 12, 19, 5, 5, 0, 0, utc).toInstant().toEpochMilli()

        // 1. US locale preserves exact English formats.
        Locale.setDefault(Locale.US)
        assertEquals("Dec 19", UsageFormatting.formatDayShort("2026-12-19"))
        assertEquals("Sat, Dec 19, 2026", UsageFormatting.formatDayLong("2026-12-19"))
        assertEquals("09:00", UsageFormatting.formatHourLabel("2026-12-19T09:00:00Z", utc))
        assertEquals("Dec 19, 2026, 5:05 AM", UsageFormatting.formatResetDateTime(resetEpoch, utc))
        assertEquals("1.25K", UsageFormatting.formatTokens(1_250L))
        assertEquals("$1,240", UsageFormatting.formatUsd(1240.0))
        assertEquals("12,345", UsageFormatting.formatCount(12_345))

        // 2. Korean locale (ko_KR) dynamically switches date formats to Korean without stale Locale.US cache!
        Locale.setDefault(Locale.KOREA)
        val koDayShort = UsageFormatting.formatDayShort("2026-12-19")
        val koDayLong = UsageFormatting.formatDayLong("2026-12-19")
        val koReset = UsageFormatting.formatResetDateTime(resetEpoch, utc)
        assertEquals("12월 19일", koDayShort)
        assertTrue("Expected Korean long date containing '2026년 12월 19일', got '$koDayLong'", koDayLong.contains("2026년 12월 19일"))
        assertTrue("Expected Korean reset timestamp containing '2026년 12월 19일', got '$koReset'", koReset.contains("2026년 12월 19일"))
        assertNotEquals("Dec 19", koDayShort)
        assertEquals("09:00", UsageFormatting.formatHourLabel("2026-12-19T09:00:00Z", utc))
        assertEquals("1.25K", UsageFormatting.formatTokens(1_250L))
        assertEquals("$1,240", UsageFormatting.formatUsd(1240.0))
        assertEquals("12,345", UsageFormatting.formatCount(12_345))

        // 3. Non-ASCII digit / comma-decimal locales preserve numeric safety (no NaN, no crashes, safe clamping).
        for (loc in listOf(Locale.GERMANY, Locale.forLanguageTag("ar-EG"))) {
            Locale.setDefault(loc)
            assertEquals("0", UsageFormatting.formatTokens(-50L))
            assertFalse(UsageFormatting.formatUsd(Double.NaN).contains("NaN"))
            assertFalse(UsageFormatting.formatUsd(Double.POSITIVE_INFINITY).contains("Inf"))
            assertEquals("0%", UsageFormatting.formatPercent(Double.NaN))
            assertEquals("0%", UsageFormatting.formatPercent(-1.0))
            assertNull(UsageFormatting.formatRatio(Double.NaN, 10.0))
            assertEquals("09:00", UsageFormatting.formatHourLabel("2026-12-19T09:00:00Z", utc))
        }
    }

    // ---- Task 3: Korean stringResource keys across all 6 owned feature areas ----

    @Test
    fun koreanResourceKeysForOwnedFeaturesResolveToHangulInKoKrLocale() {
        val baseContext = RuntimeEnvironment.getApplication()
        val koConfig = Configuration(baseContext.resources.configuration).apply {
            setLocale(Locale.KOREA)
        }
        val koContext = baseContext.createConfigurationContext(koConfig)
        val hangulRegex = Regex("[\uAC00-\uD7A3]")

        val wiredKeys = listOf(
            // usage
            R.string.usage_title,
            R.string.usage_cache_savings,
            R.string.usage_cached_input,
            R.string.usage_resets_time,
            // prs
            R.string.pr_title,
            R.string.a8_git_changed_files,
            R.string.threads_load_more,
            R.string.review_inline_comment,
            R.string.thread_pr_draft,
            // pairing / fleet
            R.string.fleet_machines,
            R.string.fleet_all_machines,
            R.string.fleet_search,
            R.string.fleet_pair,
            R.string.fleet_no_paired,
            R.string.pairing_cancel,
            R.string.pairing_checking_status,
            // library/projects
            R.string.settings_suite_checkouts,
            R.string.settings_suite_remove_checkout,
            R.string.settings_suite_danger,
            R.string.inbox_queue_decline,
            // settings
            R.string.settings_suite_account_danger_zone,
            R.string.settings_suite_account_web_sessions,
            R.string.settings_suite_sync_computer_theme,
            R.string.settings_suite_no_scheduled_tasks,
            R.string.settings_suite_current_hub,
            // inbox
            R.string.inbox_snooze,
        )

        wiredKeys.forEach { resId ->
            val koText = koContext.resources.getString(resId)
            assertTrue(
                "Resource ${baseContext.resources.getResourceEntryName(resId)} must contain Hangul in ko-KR, got '$koText'",
                hangulRegex.containsMatchIn(koText),
            )
        }
    }
}
