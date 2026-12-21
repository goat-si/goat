package si.goat.mobile

import android.content.ComponentCallbacks2
import android.content.Context
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.app.MemoryPressureLevel
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardsCatchupGuard
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.richcontent.markdown.RichMarkdownBlockCache
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.detail.ThreadBoardWakeParser
import si.goat.mobile.features.threads.detail.ThreadDeliverySourceResolver
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryCard
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryKind
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryPresentation
import si.goat.mobile.features.threads.detail.ThreadMarkdownBlockCache
import si.goat.mobile.features.threads.detail.ThreadMessageParseCache
import si.goat.mobile.features.threads.detail.ThreadPrWatchParser
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsCard
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Beta .16 regression suite for iOS Build 16 Soak + Build 17 120Hz Scroll Parity:
 * 1. O(1) cached `ThreadDeliverySourceIndex` across 10,000 threads + Composable `remember` isolation.
 * 2. Bounded LRU message parse/sanitize/classify caches + fast-path token checks + `onTrimMemory` clearing.
 * 3. `RichMarkdownBlockCache.MAX_ENTRIES` raised to 512 (>= 384 retained without eviction) + trim clear.
 * 4. Zero-repeat `cards_caught_up` dedup + multi-host burst coalescing (21 hosts / no rebuild or cursor storm).
 */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta16ThreadScrollSoakTest {

    private val ioDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() {
        RichMarkdownBlockCache.clearForTests()
        ThreadMarkdownBlockCache.clearForTests()
        ThreadMessageParseCache.clearForTests()
        ThreadDeliverySourceResolver.clearForTests()
    }

    @After
    fun tearDown() {
        ShadowLooper.idleMainLooper()
        RichMarkdownBlockCache.clearForTests()
        ThreadMarkdownBlockCache.clearForTests()
        ThreadMessageParseCache.clearForTests()
        ThreadDeliverySourceResolver.clearForTests()
    }

    private fun emptyWorkspace(): WorkspaceSnapshot = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Disconnected,
        activeEnvironmentName = null,
        accountInitial = "G",
        needsYouCount = 0,
        bots = emptyList(),
        threads = emptyList(),
        inboxItems = emptyList(),
        librarySections = emptyList(),
        hosts = emptyList(),
        cacheSummary = ClientCacheSummary(),
    )

    private fun buildSyntheticFleet(threadCount: Int = 10_000): Pair<List<HostConnectionSummary>, List<ThreadSummary>> {
        val hosts = (0 until 21).map { h ->
            HostConnectionSummary(
                id = "env-$h",
                name = "Host $h",
                routeKind = ConnectionRouteKind.DIRECT_LAN,
                endpointSummary = "10.0.0.$h",
                isActive = h == 0,
                isOnline = true,
            )
        }
        val threads = (0 until threadCount).map { i ->
            val envIdx = i % 21
            ThreadSummary(
                id = "env-$envIdx::thr-$i",
                title = "Coordinator Thread #$i",
                projectName = "goat",
                environmentName = "Host $envIdx",
                updatedRelativeLabel = "1m",
                unreadCount = 0,
                needsAttention = false,
                isRunning = false,
                environmentId = "env-$envIdx",
            )
        }
        return hosts to threads
    }

    private fun collectTexts(activity: ComponentActivity): List<String> {
        val roots = LinkedHashSet<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) roots.add(view)
            if (view is ViewGroup) {
                for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
        }
        walk(activity.window.decorView)
        return roots.flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
            .mapNotNull { it.config.getOrNull(SemanticsProperties.Text)?.joinToString("") { s -> s.text } }
    }

    // ---- Deliverable 1: O(1) Cached ThreadDeliverySourceIndex Across 10,000 Threads ----

    @Test
    fun d1_deliverySourceResolverBuildsIndexOnceAcross10000ThreadsAndClearsOnTrim() {
        val (hosts, threads) = buildSyntheticFleet(10_000)
        val snapshot = emptyWorkspace().copy(threads = threads, hosts = hosts)

        // 200 distinct lookups against the same 10,000-thread snapshot MUST build the index exactly ONCE.
        for (probe in 0 until 200) {
            val targetIdx = (probe * 47) % 10_000
            val envIdx = targetIdx % 21
            val resolved = ThreadDeliverySourceResolver.resolve(
                threadId = "thr-$targetIdx",
                machine = "Host $envIdx",
                workspace = snapshot,
                currentEnvironmentId = "env-0",
            )
            assertNotNull("Expected match for thr-$targetIdx", resolved)
            assertEquals("Coordinator Thread #$targetIdx", resolved!!.title)
            assertEquals("env-$envIdx::thr-$targetIdx", resolved.targetThreadId)
        }
        assertEquals(
            "Repeat lookups against the same 10,000-thread snapshot must build index exactly ONCE",
            1L,
            ThreadDeliverySourceResolver.indexBuildCountForTests,
        )
        assertEquals(1, ThreadDeliverySourceResolver.cachedIndexCountForTests())

        // Unrelated WorkspaceSnapshot copy preserving threads & hosts references MUST still hit the cached index.
        val updatedUnrelated = snapshot.copy(needsYouCount = 7)
        val hitAfterUnrelatedCopy = ThreadDeliverySourceResolver.resolve(
            threadId = "thr-9638",
            machine = "Host ${9638 % 21}",
            workspace = updatedUnrelated,
            currentEnvironmentId = "env-0",
        )
        assertEquals("Coordinator Thread #9638", hitAfterUnrelatedCopy?.title)
        assertEquals(1L, ThreadDeliverySourceResolver.indexBuildCountForTests)

        // Unknown thread on known host still resolves cross-machine target via precomputed hostTokens.
        val unknownOnHost = ThreadDeliverySourceResolver.resolve(
            threadId = "thr-brand-new",
            machine = "Host 5",
            workspace = snapshot,
            currentEnvironmentId = "env-0",
        )
        assertNotNull(unknownOnHost)
        assertNull(unknownOnHost!!.title)
        assertEquals("env-5::thr-brand-new", unknownOnHost.targetThreadId)
        assertEquals(1L, ThreadDeliverySourceResolver.indexBuildCountForTests)

        // New threads list snapshot triggers exactly 1 rebuild.
        val nextThreads = threads + ThreadSummary(
            id = "env-0::thr-10000",
            title = "Newest Thread",
            projectName = "goat",
            environmentName = "Host 0",
            updatedRelativeLabel = "now",
            unreadCount = 0,
            needsAttention = false,
            isRunning = false,
            environmentId = "env-0",
        )
        val newHit = ThreadDeliverySourceResolver.resolve(
            threadId = "thr-10000",
            machine = "Host 0",
            threads = nextThreads,
            hosts = hosts,
            currentEnvironmentId = "env-0",
        )
        assertEquals("Newest Thread", newHit?.title)
        assertEquals(2L, ThreadDeliverySourceResolver.indexBuildCountForTests)

        // Memory pressure trim clears cached index cleanly.
        ThreadDeliverySourceResolver.clearCache()
        assertEquals(0, ThreadDeliverySourceResolver.cachedIndexCountForTests())
    }

    @Test
    fun d1_deliveryCardComposablesRememberResolutionAcrossUnrelatedWorkspaceUpdates() {
        val (hosts, threads) = buildSyntheticFleet(2_000)
        val wsFlow = MutableStateFlow(emptyWorkspace().copy(threads = threads, hosts = hosts))
        val parsed = ThreadRemoteReportsParser.parse(
            """
            <remote_reports>
            Report 1 from thread "thr-42" on "Host 0" ["r1"]: completed
            > All checks green on Android Beta 16.
            </remote_reports>
            """.trimIndent(),
        )!!
        val delivery = ThreadInternalDeliveryPresentation(
            kind = ThreadInternalDeliveryKind.CROSS_THREAD,
            senderLabel = "Host 3",
            senderThreadId = "thr-45",
            senderMachine = "Host 3",
            summary = "Cross-thread handoff ready",
            body = "Cross-thread handoff ready",
        )

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        try {
            activity.setContent {
                GoatNativeTheme {
                    Column {
                        ThreadRemoteReportsCard(
                            parsed = parsed,
                            onCopy = {},
                            onOpenThreadLink = {},
                            workspaceFlow = wsFlow,
                            currentEnvironmentId = "env-0",
                        )
                        ThreadInternalDeliveryCard(
                            id = "del-1",
                            presentation = delivery,
                            timestampLabel = "1m",
                            attachments = emptyList(),
                            onCopy = {},
                            onOpenThreadLink = {},
                            workspaceFlow = wsFlow,
                            currentEnvironmentId = "env-0",
                        )
                    }
                }
            }
            repeat(4) { ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS) }

            val texts = collectTexts(activity)
            assertTrue("Expected resolved remote report title", texts.any { it.contains("Coordinator Thread #42") })
            assertTrue("Expected resolved cross-thread title", texts.any { it.contains("Coordinator Thread #45") })
            assertEquals(
                "Both cards sharing the same snapshot must build the index only ONCE",
                1L,
                ThreadDeliverySourceResolver.indexBuildCountForTests,
            )

            // Emit unrelated WorkspaceSnapshot updates (needsYouCount / activeEnvironmentName) keeping same threads/hosts refs.
            wsFlow.value = wsFlow.value.copy(needsYouCount = 12, activeEnvironmentName = "Host 0")
            repeat(4) { ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS) }
            assertEquals(1L, ThreadDeliverySourceResolver.indexBuildCountForTests)
        } finally {
            controller.pause().stop().destroy()
        }
    }

    // ---- Deliverable 2: Message Parse LRU Cache, Fast-Path Bypass & RichMarkdown 512 Cap ----

    @Test
    fun d2_messageParseCachesHitOnRepeatBypassNormalProseAndClearOnOnTrimMemory() {
        val remoteReportText = """
            <remote_reports>
            Report 1 from thread "thr-77" on "mac-studio" ["r77"]: completed
            > Build passed with zero regressions.
            </remote_reports>
        """.trimIndent()
        val leakedTagText = """
            <USER_REQUEST>
            internal envelope
            </USER_REQUEST>
            Visible answer body.
        """.trimIndent()
        val prWatchText = "Pull request #6942 (https://github.com/goat-si/goat/pull/6942) was merged, so GOAT stopped watching it."
        val boardWakeText = "[board wake] Board brd_thr_123 has event #1:\nReady to merge."
        val deliveryText = "[GOAT: the agent in GOAT thread \"thr-9\" on linked environment \"mac-studio\" sent this message, not the user.]\nDone."
        val plainProse = "Normal assistant reply with **markdown**, `code`, and no protocol tags at all."

        // Fast-path bypass on plain prose incurs ZERO cache entries and ZERO parser runs.
        repeat(50) {
            assertNull(ThreadRemoteReportsParser.parse(plainProse))
            assertEquals(plainProse, ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(plainProse))
            assertNull(ThreadPrWatchParser.parse(plainProse))
            assertNull(ThreadBoardWakeParser.parse(plainProse))
            assertNull(ThreadInternalDeliveryClassifier.classify(plainProse, isSystemRole = true))
        }
        assertEquals(0L, ThreadMessageParseCache.remoteReportsParseCountForTests)
        assertEquals(0L, ThreadMessageParseCache.sanitizeParseCountForTests)
        assertEquals(0L, ThreadMessageParseCache.prWatchParseCountForTests)
        assertEquals(0L, ThreadMessageParseCache.boardWakeParseCountForTests)
        assertEquals(0L, ThreadMessageParseCache.classifyParseCountForTests)
        assertEquals(0, ThreadMessageParseCache.cachedEntryCountForTests())

        // Repeat scroll-in parsing on structured/leaked messages parses ONCE and hits LRU thereafter.
        val firstRemote = ThreadRemoteReportsParser.parse(remoteReportText)
        assertNotNull(firstRemote)
        repeat(50) {
            assertEquals(firstRemote, ThreadRemoteReportsParser.parse(remoteReportText))
            assertEquals("Visible answer body.", ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(leakedTagText))
            assertNotNull(ThreadPrWatchParser.parse(prWatchText))
            assertNotNull(ThreadBoardWakeParser.parse(boardWakeText))
            assertEquals(
                ThreadInternalDeliveryKind.CROSS_THREAD,
                ThreadInternalDeliveryClassifier.classify(deliveryText, isSystemRole = true)?.kind,
            )
        }
        assertEquals(1L, ThreadMessageParseCache.remoteReportsParseCountForTests)
        assertEquals(1L, ThreadMessageParseCache.sanitizeParseCountForTests)
        assertEquals(1L, ThreadMessageParseCache.prWatchParseCountForTests)
        assertEquals(1L, ThreadMessageParseCache.boardWakeParseCountForTests)
        assertEquals(1L, ThreadMessageParseCache.classifyParseCountForTests)
        assertTrue(ThreadMessageParseCache.cachedEntryCountForTests() >= 5)

        // Populate RichMarkdownBlockCache + ThreadMarkdownBlockCache + ThreadDeliverySourceResolver, then trigger onTrimMemory.
        RichMarkdownBlockCache.getOrParse("# Hello\n\nCached markdown entry.")
        ThreadMarkdownBlockCache.getOrParse("## Section\n\nCached thread markdown block.")
        val (hosts, threads) = buildSyntheticFleet(64)
        ThreadDeliverySourceResolver.resolve("thr-1", "Host 1", threads, hosts, "env-0")
        assertTrue(RichMarkdownBlockCache.cachedEntryCountForTests() > 0)
        assertTrue(ThreadMarkdownBlockCache.cachedEntryCountForTests() > 0)
        assertTrue(ThreadDeliverySourceResolver.cachedIndexCountForTests() > 0)

        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = FakeNativeClientBridge(),
            ioDispatcher = ioDispatcher,
            applicationContext = ctx,
            clockMs = { 10_000L },
        )
        try {
            @Suppress("DEPRECATION")
            client.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW, MemoryPressureLevel.LOW)
        } finally {
            client.runtime.scope.cancel()
        }

        assertEquals(0, ThreadMessageParseCache.cachedEntryCountForTests())
        assertEquals(0, RichMarkdownBlockCache.cachedEntryCountForTests())
        assertEquals(0, ThreadMarkdownBlockCache.cachedEntryCountForTests())
        assertEquals(0, ThreadDeliverySourceResolver.cachedIndexCountForTests())
    }

    @Test
    fun d2_richMarkdownBlockCacheRetainsAtLeast384EntriesAndClearsOnTrim() {
        assertTrue(
            "RichMarkdownBlockCache.MAX_ENTRIES must be >= 512 for long coordinator threads",
            RichMarkdownBlockCache.MAX_ENTRIES >= 512,
        )
        val docs = (0 until 400).map { idx -> "## Heading $idx\n\nBody paragraph number $idx with `code_$idx`." }
        for (doc in docs) {
            RichMarkdownBlockCache.getOrParse(doc)
        }
        assertEquals(
            "All 400 distinct documents must stay cached without eviction",
            400,
            RichMarkdownBlockCache.cachedEntryCountForTests(),
        )
        assertEquals(400L, RichMarkdownBlockCache.parseCount)

        for (doc in docs) {
            RichMarkdownBlockCache.getOrParse(doc)
        }
        assertEquals(400L, RichMarkdownBlockCache.parseCount)

        RichMarkdownBlockCache.clear()
        assertEquals(0, RichMarkdownBlockCache.cachedEntryCountForTests())
    }

    // ---- Deliverable 3: Repeated cards_caught_up Dedup & Multi-Host Burst Coalescing ----

    @Test
    fun d3_repeatedIdenticalCardsCaughtUpFramesDoNotTriggerStormAndCoalesceMultiHostBurst() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val wsFlow = MutableStateFlow(emptyWorkspace())
        var nowMs = 1_766_200_000_000L
        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = wsFlow,
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            defaultThreadSnapshot = { id -> ThreadDetailSnapshot(id, "T", "Mac", "", false, emptyList()) },
            isConnected = { true },
            clockMs = { nowMs },
            coalesceScope = backgroundScope,
            cardsPublishDebounceMs = 48L,
            coalesceYieldOnly = false,
        )
        val caughtUpCallbackCount = AtomicInteger(0)
        val caughtUpEnvsObserved = java.util.Collections.synchronizedSet(LinkedHashSet<String>())
        val cursorUpdatedCount = AtomicInteger(0)
        frames.onCardsCaughtUp = { envId ->
            assertTrue(
                "workspaceFlow.value.threads MUST already contain $envId's cards when onCardsCaughtUp fires",
                wsFlow.value.threads.any { it.environmentId == envId },
            )
            caughtUpEnvsObserved.add(envId)
            caughtUpCallbackCount.incrementAndGet()
        }
        frames.onCardsCursorUpdated = { _, _ -> cursorUpdatedCount.incrementAndGet() }

        val workspaceEmissions = AtomicInteger(0)
        val collector = backgroundScope.launch(dispatcher) {
            wsFlow.collect { workspaceEmissions.incrementAndGet() }
        }
        runCurrent()

        // Rapid multi-host burst: 21 hosts each emit a card + cards_caught_up within 21ms.
        val publishBeforeBurst = frames.publishCardsCount.get()
        for (h in 0 until 21) {
            val envId = "env-$h"
            frames.handleInboundFrame(envId, "sock-$h", """{"type":"phone_hello","environmentId":"$envId","label":"Host $h"}""")
            frames.handleInboundFrame(
                envId,
                "sock-$h",
                """{"type":"card_changed","subId":"s-$h","card":{"id":"thr-$h","title":"Thread $h","status":"idle","updatedAt":"2026-12-21T00:00:${"%02d".format(h)}Z"}}""",
            )
            frames.handleInboundFrame(
                envId,
                "sock-$h",
                """{"type":"cards_caught_up","subId":"s-$h","cursor":{"epoch":"e1","cardSeq":${100 + h}}}""",
            )
            nowMs += 1L
        }
        advanceTimeBy(200L)
        advanceUntilIdle()

        val burstPublishes = frames.publishCardsCount.get() - publishBeforeBurst
        assertEquals(21, wsFlow.value.threads.size)
        assertEquals(
            "All 21 hosts must receive onCardsCaughtUp strictly after their cards are published",
            (0 until 21).map { "env-$it" }.toSet(),
            caughtUpEnvsObserved,
        )
        assertTrue(
            "21-host rapid catchup burst must coalesce instead of 21 synchronous rebuilds (got $burstPublishes)",
            burstPublishes <= 3L,
        )

        // Send 63 repeated identical cards_caught_up frames (non-delta, delta, key-reordered) across the 21 hosts.
        val publishBeforeRepeats = frames.publishCardsCount.get()
        val caughtUpBeforeRepeats = caughtUpCallbackCount.get()
        val cursorBeforeRepeats = cursorUpdatedCount.get()
        val emissionsBeforeRepeats = workspaceEmissions.get()
        val dedupBeforeRepeats = frames.dedupedCardsCaughtUpCount.get()

        for (round in 0 until 3) {
            for (h in 0 until 21) {
                val envId = "env-$h"
                val frame = when (round) {
                    0 -> """{"type":"cards_caught_up","subId":"s-$h","cursor":{"epoch":"e1","cardSeq":${100 + h}}}"""
                    1 -> """{"type":"cards_caught_up","subId":"s-$h","delta":true,"cursor":{"epoch":"e1","cardSeq":${100 + h}}}"""
                    else -> """{"type":"cards_caught_up","subId":"s-$h","cursor":{"cardSeq":${100 + h},"epoch":"e1"}}"""
                }
                frames.handleInboundFrame(envId, "sock-$h", frame)
            }
        }
        advanceTimeBy(200L)
        advanceUntilIdle()

        assertEquals(
            "All 63 repeated identical cards_caught_up frames must be deduplicated",
            63L,
            frames.dedupedCardsCaughtUpCount.get() - dedupBeforeRepeats,
        )
        assertEquals(
            "Repeated identical cards_caught_up must trigger ZERO card publishes",
            0L,
            frames.publishCardsCount.get() - publishBeforeRepeats,
        )
        assertEquals(
            "Repeated identical cards_caught_up must trigger ZERO WorkspaceSnapshot emissions",
            0,
            workspaceEmissions.get() - emissionsBeforeRepeats,
        )
        assertEquals(
            "Repeated identical cards_caught_up must trigger ZERO onCardsCaughtUp callbacks",
            0,
            caughtUpCallbackCount.get() - caughtUpBeforeRepeats,
        )
        assertEquals(
            "Repeated identical cards_caught_up must trigger ZERO cursor persistence writes",
            0,
            cursorUpdatedCount.get() - cursorBeforeRepeats,
        )

        // A genuine card mutation + advanced cursor MUST still process and publish cleanly.
        nowMs += 500L
        val publishBeforeRealUpdate = frames.publishCardsCount.get()
        val cursorBeforeRealUpdate = cursorUpdatedCount.get()
        frames.handleInboundFrame(
            "env-0",
            "sock-0",
            """{"type":"card_changed","subId":"s-0","card":{"id":"thr-0","title":"Updated Thread 0","status":"running","updatedAt":"2026-12-21T00:05:00Z"}}""",
        )
        frames.handleInboundFrame(
            "env-0",
            "sock-0",
            """{"type":"cards_caught_up","subId":"s-0","cursor":{"epoch":"e1","cardSeq":101}}""",
        )
        advanceTimeBy(200L)
        advanceUntilIdle()

        assertEquals(1L, frames.publishCardsCount.get() - publishBeforeRealUpdate)
        assertEquals(1, cursorUpdatedCount.get() - cursorBeforeRealUpdate)
        assertEquals("Updated Thread 0", wsFlow.value.threads.first { it.id == "env-0::thr-0" }.title)
        collector.cancel()
    }

    @Test
    fun d3_disconnectResetRemovalPartialToFullAndInFlightBarrierNeverSuppressCaughtUp() = runTest {
        val wsFlow = MutableStateFlow(emptyWorkspace())
        var nowMs = 1_766_200_000_000L
        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = wsFlow,
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            defaultThreadSnapshot = { id -> ThreadDetailSnapshot(id, "T", "Mac", "", false, emptyList()) },
            isConnected = { true },
            clockMs = { nowMs },
            coalesceScope = backgroundScope,
            cardsPublishDebounceMs = 48L,
            coalesceYieldOnly = false,
        )
        val caughtUpCalls = AtomicInteger(0)
        frames.onCardsCaughtUp = { caughtUpCalls.incrementAndGet() }

        // Initial catchup on env-0.
        frames.handleInboundFrame("env-0", "s0", """{"type":"phone_hello","environmentId":"env-0","label":"Host 0"}""")
        frames.handleInboundFrame("env-0", "s0", """{"type":"card_changed","subId":"c0","card":{"id":"t1","title":"T1","status":"idle"}}""")
        frames.handleInboundFrame("env-0", "s0", """{"type":"cards_caught_up","subId":"c0","cursor":{"epoch":"e1","cardSeq":1}}""")
        advanceTimeBy(100L)
        advanceUntilIdle()
        assertEquals(1, caughtUpCalls.get())

        // 1. Disconnect + reconnect with same cursor must NOT be falsely suppressed.
        nowMs += 500L
        frames.onEnvironmentDisconnected("env-0")
        frames.handleInboundFrame("env-0", "s0-re", """{"type":"cards_caught_up","subId":"c0","cursor":{"epoch":"e1","cardSeq":1}}""")
        advanceTimeBy(100L)
        advanceUntilIdle()
        assertEquals(2, caughtUpCalls.get())

        // 2. cards_reset + same cursor catchup must NOT be falsely suppressed.
        nowMs += 500L
        frames.handleInboundFrame("env-0", "s0-re", """{"type":"cards_reset","subId":"c0"}""")
        frames.handleInboundFrame("env-0", "s0-re", """{"type":"card_changed","subId":"c0","card":{"id":"t1","title":"T1","status":"idle"}}""")
        frames.handleInboundFrame("env-0", "s0-re", """{"type":"cards_caught_up","subId":"c0","cursor":{"epoch":"e1","cardSeq":1}}""")
        advanceTimeBy(100L)
        advanceUntilIdle()
        assertEquals(3, caughtUpCalls.get())

        // 3. card_removed + catchup must NOT be falsely suppressed.
        nowMs += 500L
        frames.handleInboundFrame("env-0", "s0-re", """{"type":"card_removed","threadId":"t1"}""")
        frames.handleInboundFrame("env-0", "s0-re", """{"type":"cards_caught_up","subId":"c0","cursor":{"epoch":"e1","cardSeq":1}}""")
        advanceTimeBy(100L)
        advanceUntilIdle()
        assertEquals(4, caughtUpCalls.get())
        assertTrue(wsFlow.value.threads.isEmpty())

        // 4. Partial (card_page remaining > 0) -> full (cards_reset) transition must NOT be falsely suppressed.
        nowMs += 500L
        frames.handleInboundFrame("env-0", "s0-re", """{"type":"card_page","subId":"c0","remaining":10,"before":"cur-1"}""")
        frames.handleInboundFrame("env-0", "s0-re", """{"type":"cards_caught_up","subId":"c0"}""")
        advanceTimeBy(100L)
        advanceUntilIdle()
        assertEquals(5, caughtUpCalls.get())

        nowMs += 500L
        frames.handleInboundFrame("env-0", "s0-re", """{"type":"cards_reset","subId":"c0"}""")
        frames.handleInboundFrame("env-0", "s0-re", """{"type":"cards_caught_up","subId":"c0","cursor":{"epoch":"e2","cardSeq":5}}""")
        advanceTimeBy(100L)
        advanceUntilIdle()
        assertEquals(6, caughtUpCalls.get())

        // 5. Contiguous in-flight publish watermark defers out-of-order completions, drops disconnected hosts, and recovers on abort.
        val guard = LiveGoatCoreClientCardsCatchupGuard()
        guard.onPublishStarted(1L)
        guard.onPublishStarted(2L)
        assertTrue("Snapshot gen 1 still in-flight must defer env-a", guard.deferCaughtUpUntilPublished("env-a", 1L))
        assertTrue("Snapshot gen 2 still in-flight must defer env-b", guard.deferCaughtUpUntilPublished("env-b", 2L))
        assertTrue("Snapshot gen 1 still in-flight must defer env-c", guard.deferCaughtUpUntilPublished("env-c", 1L))
        guard.onEnvironmentDisconnected("env-c")
        assertEquals(
            "Out-of-order completion of gen 2 while gen 1 is still sorting must NOT advance watermark prematurely",
            emptyList<String>(),
            guard.onPublishCompleted(2L),
        )
        assertEquals(
            "Completing gen 1 advances contiguous watermark to 2 and drains both env-a and env-b",
            listOf("env-a", "env-b"),
            guard.onPublishCompleted(1L),
        )
        assertFalse("Already-published gen 2 must allow immediate inline invocation", guard.deferCaughtUpUntilPublished("env-d", 2L))

        guard.onPublishStarted(3L)
        guard.onPublishStarted(4L)
        assertTrue(guard.deferCaughtUpUntilPublished("env-e", 4L))
        guard.onPublishAborted(3L)
        assertEquals(
            "Aborting gen 3 must not strand gen 4 from advancing the watermark",
            listOf("env-e"),
            guard.onPublishCompleted(4L),
        )
    }
}
