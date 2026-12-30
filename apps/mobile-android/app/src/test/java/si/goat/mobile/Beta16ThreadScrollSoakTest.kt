package si.goat.mobile

import androidx.compose.ui.ExperimentalComposeUiApi
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardsCatchupGuard
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.features.richcontent.markdown.RichMarkdownBlockCache
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.detail.ThreadDeliverySourceResolver
import si.goat.mobile.features.threads.detail.ThreadMarkdownBlockCache
import si.goat.mobile.features.threads.detail.ThreadMessageParseCache
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/** Repeated `cards_caught_up` frames and bursts from 21 hosts cause neither a rebuild storm nor a cursor storm. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta16ThreadScrollSoakTest {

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
