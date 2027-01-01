// discipline-allow: test-no-duplicate-sibling-file covers cross-package roaming, network loss, and cursor retention across app/, core/transport/, and core/rpc/
// discipline-allow: test-bloat-ratio production files live under src/main/java/si/goat/mobile/{app,core/transport,core/rpc}/ (separate tree from src/test/)
package si.goat.mobile.core.transport

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Runnable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlin.coroutines.CoroutineContext
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta34Phone
import si.goat.mobile.app.PenRoamingRecoveryCoordinator
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.detail.ThreadOpenStore
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Android subway/roaming network loss, foreground resume idempotency, healthy tunnel preservation,
 * captive-portal protection, and cursor retention regression tests.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Wave2B3MobileWakeRoamingTest {
    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        ThreadOpenStore.clearForTests()
    }

    @After
    fun tearDown() {
        ThreadOpenStore.clearForTests()
        Dispatchers.resetMain()
    }

    private fun phone(body: suspend TestScope.(Beta34Phone) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        val phone = Beta34Phone(this)
        runCurrent()
        try {
            body(phone)
        } finally {
            phone.client.didEnterBackground()
        }
    }

    @Test
    fun foregroundResumeBridgeResumedGuardPreventsDoubleResumeWrites() = phone { p ->
        p.connect()
        val beforeBg = p.bridge.resumeCount

        p.client.didEnterBackground()
        runCurrent()
        p.client.willEnterForeground()
        p.client.didBecomeActive()
        runCurrent()

        assertEquals(
            "willEnterForeground + didBecomeActive must call bridge.resumeWrites once via bridgeResumed guard",
            beforeBg + 1,
            p.bridge.resumeCount,
        )
    }

    @Test
    fun foregroundResumePreservesHealthyTunnelsWithoutDestructiveTeardown() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val forgetCalls = AtomicInteger(0)
        val retireCalls = AtomicInteger(0)
        val coordinator = PenRoamingRecoveryCoordinator(
            scope = backgroundScope,
            dispatcher = dispatcher,
            debounceMs = 300L,
            onForgetPaths = { forgetCalls.incrementAndGet(); true },
            onRetireTunnels = { retireCalls.incrementAndGet(); 1 },
            hasHealthyConnections = { true },
        )

        coordinator.onAvailable("net-wifi")
        advanceTimeBy(500L)
        runCurrent()

        coordinator.onForegroundResume()
        advanceTimeBy(500L)
        runCurrent()

        assertEquals("Healthy foreground connections must not trigger penForgetPaths on resume", 0, forgetCalls.get())
        assertEquals("Healthy foreground connections must not trigger penRetireTunnels on resume", 0, retireCalls.get())
    }

    @Test
    fun onLostTotalNetworkLossFailsStalledRpcsFastMarksOfflineAndPreservesCursor() = phone { p ->
        val sock1 = p.connect()
        p.frame("""{"type":"card_changed","card":{"id":"thr-sub","title":"Subway","updatedAt":"2026-12-29T00:00:00Z"}}""")
        p.frame("""{"type":"cards_caught_up","cursor":{"epoch":"ep-sub","cardSeq":88}}""")
        val savedCursor = p.client.runtime.frames.cardsCursorFor(Beta34Phone.HUB)
        assertNotNull("Expected valid cursor before subway network loss", savedCursor)

        val coordinator = PenRoamingRecoveryCoordinator(
            scope = backgroundScope,
            dispatcher = UnconfinedTestDispatcher(testScheduler),
            debounceMs = 200L,
            lossConfirmDelayMs = 1_500L,
            onForgetPaths = { true },
            onRetireTunnels = { 0 },
            onEvictHttpPools = {},
            onNetworkAvailable = { isPathChange -> p.client.onNetworkAvailable(isPathChange) },
            onNetworkLost = { p.client.onNetworkLost() },
            hasHealthyConnections = { p.client.hasHealthyForegroundConnections() },
        )
        coordinator.onAvailable("net-cell-1")
        runCurrent()

        // Start a write RPC with a 30s timeout that never gets an answer (entering subway tunnel).
        val pendingRpc = async {
            p.client.runtime.performCanonicalRpc(
                Beta34Phone.HUB,
                "send_input",
                JSONObject().put("threadId", "thr-sub").put("text", "subway message"),
                "cid-subway-1",
                timeoutMs = 30_000L,
            )
        }
        runCurrent()
        assertFalse("Write RPC should still be in flight before network loss", pendingRpc.isCompleted)

        // ConnectivityManager emits onLost with no replacement network -> confirms loss after 1.5s grace.
        coordinator.onLost("net-cell-1")
        advanceTimeBy(1_600L)
        runCurrent()

        assertTrue("Stalled write RPC must fail fast on total network loss instead of hanging 15-45s", pendingRpc.isCompleted)
        val result = pendingRpc.await()
        assertTrue("Expected Failure on total network loss, got $result", result is CoreValueResult.Failure)
        assertTrue("Workspace must be marked offline immediately", p.client.workspace.value.isOffline)
        assertEquals(CoreConnectionState.Disconnected, p.client.workspace.value.connectionState)
        assertTrue("Reconnect coordinator must pause dials while totally offline", p.client.runtime.reconnect.isNetworkOffline())
        assertFalse("No backoff timer storm while totally offline", p.client.hasPendingReconnectTimer(Beta34Phone.HUB))
        assertEquals("Total network loss must preserve valid cardsCursor", savedCursor, p.client.runtime.frames.cardsCursorFor(Beta34Phone.HUB))
        assertTrue("Old socket must be closed cleanly", p.isClosed(sock1))

        // Exiting subway -> onAvailable restores network and reconnects with preserved cardsCursor!
        p.bridge.sentSubscriptions.clear()
        coordinator.onAvailable("net-cell-2")
        advanceTimeBy(250L)
        runCurrent()

        assertFalse("Network offline flag must clear on onAvailable", p.client.runtime.reconnect.isNetworkOffline())
        assertEquals("Fresh dial must start immediately after subway exit", 2, p.dials())
        val sock2 = p.connect()
        val cardsSub = p.bridge.sentSubscriptions.lastOrNull {
            it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS && it.socketId == sock2
        }
        assertNotNull("Expected subscribe_cards after subway reconnect", cardsSub)
        assertEquals("Reconnect after total network loss must preserve cardsCursor", savedCursor, cardsSub?.cursor)
        assertFalse(
            "subscribe_cards with cursor must not include projectPage",
            cardsSub?.paramsJson.orEmpty().contains("projectPage"),
        )
    }

    @Test
    fun captiveNetworkAfterConfirmedLossRestoresLocalDialsWithoutRoaming() = phone { p ->
        p.connect()
        val effects = mutableListOf<String>()
        val coordinator = PenRoamingRecoveryCoordinator(
            scope = backgroundScope,
            dispatcher = StandardTestDispatcher(testScheduler),
            lossConfirmDelayMs = 0L,
            debounceMs = 300L,
            onForgetPaths = { effects.add("forget") },
            onRetireTunnels = { effects.add("retire"); 1 },
            onEvictHttpPools = { effects.add("evict") },
            onNetworkAvailable = { pathChange ->
                effects.add("available:$pathChange")
                p.client.onNetworkAvailable(pathChange)
            },
            onNetworkLost = { p.client.onNetworkLost() },
        )
        coordinator.onAvailable("cell")
        runCurrent()
        effects.clear()
        coordinator.onLost("cell")
        runCurrent()
        assertTrue(p.client.runtime.reconnect.isNetworkOffline())

        coordinator.onAvailable("wifi")
        coordinator.onCapabilitiesChanged("wifi", "wifi|internet|captive_portal")
        advanceTimeBy(300L)
        runCurrent()
        assertFalse("Captive Wi-Fi can still reach a local host", p.client.runtime.reconnect.isNetworkOffline())
        assertEquals(listOf("available:false"), effects)
        assertEquals(2, p.dials())
    }

    @Test
    fun rapidHandoverCancelsLossAndCaptivePortalDoesNotTearDownTunnels() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val lostCalls = AtomicInteger(0)
        val forgetCalls = AtomicInteger(0)
        val retireCalls = AtomicInteger(0)
        val evictCalls = AtomicInteger(0)
        val availableCalls = AtomicInteger(0)

        val coordinator = PenRoamingRecoveryCoordinator(
            scope = backgroundScope,
            dispatcher = dispatcher,
            debounceMs = 300L,
            lossConfirmDelayMs = 1_500L,
            onForgetPaths = { forgetCalls.incrementAndGet(); true },
            onRetireTunnels = { retireCalls.incrementAndGet(); 1 },
            onEvictHttpPools = { evictCalls.incrementAndGet() },
            onNetworkAvailable = { availableCalls.incrementAndGet() },
            onNetworkLost = { lostCalls.incrementAndGet() },
        )

        // Initial cellular network.
        coordinator.onAvailable("net-cell")
        advanceTimeBy(500L)
        runCurrent()
        assertEquals(1, availableCalls.get())

        // Brief onLost followed immediately by captive-portal Wi-Fi -> must cancel loss AND NOT churn tunnels.
        coordinator.onLost("net-cell")
        advanceTimeBy(100L)
        coordinator.onAvailable("net-wifi-captive")
        coordinator.onCapabilitiesChanged("net-wifi-captive", "wifi|internet|not_vpn|unmetered|captive_portal")
        coordinator.onLinkPropertiesChanged("net-wifi-captive", "wlan0|10.0.0.5|dns=10.0.0.1|domains=")
        advanceTimeBy(2_000L)
        runCurrent()

        assertEquals("Brief handover must NOT fire onNetworkLost", 0, lostCalls.get())
        assertEquals("Captive portal transition must NOT call penForgetPaths", 0, forgetCalls.get())
        assertEquals("Captive portal transition must NOT call penRetireTunnels", 0, retireCalls.get())
        assertEquals("Captive portal transition must NOT evict HTTP pools", 0, evictCalls.get())
        assertEquals("Captive portal transition must NOT storm onNetworkAvailable", 1, availableCalls.get())

        // Once captive login succeeds (validated, no captive_portal), rapid dual-stack link changes coalesce to 1 recovery.
        coordinator.onCapabilitiesChanged("net-wifi-captive", "wifi|internet|validated|not_vpn|unmetered")
        advanceTimeBy(50L)
        coordinator.onLinkPropertiesChanged("net-wifi-captive", "wlan0|10.0.0.5,fe80::1|dns=1.1.1.1|domains=")
        advanceTimeBy(350L)
        runCurrent()

        assertEquals(1, forgetCalls.get())
        assertEquals(1, retireCalls.get())
        assertEquals(1, evictCalls.get())
        assertEquals(2, availableCalls.get())
    }

    @Test
    fun fleetListPageWithRemainingDoesNotDiscardCardsCursorOnReconnect() = phone { p ->
        val sock1 = p.connect()
        p.frame("""{"type":"card_changed","card":{"id":"thr-1","title":"Keep Cursor","updatedAt":"2026-12-29T00:00:00Z"}}""")
        p.frame("""{"type":"cards_caught_up","cursor":{"epoch":"ep-1","cardSeq":42}}""")
        val savedCursor = p.client.runtime.frames.cardsCursorFor(Beta34Phone.HUB)
        assertNotNull("Expected valid cursor after cards_caught_up", savedCursor)

        // One-shot fleet list page with remaining > 0 MUST NOT clear the live cards cursor (parity with iOS).
        p.frame(
            """{"type":"card_page","subId":"sub-ws:cards:list:all","pages":[{"projectId":null,"nodeId":null,"before":"cur-1","totalCount":50,"remaining":20}]}""",
        )
        assertEquals(
            "One-shot fleet list page must preserve valid cardsCursor",
            savedCursor,
            p.client.runtime.frames.cardsCursorFor(Beta34Phone.HUB),
        )

        // Drop socket and reconnect: subscribe_cards must send preserved cursor without projectPage.
        p.bridge.sentSubscriptions.clear()
        p.drop(sock1)
        p.client.onNetworkAvailable(isPathChange = true)
        runCurrent()
        val sock2 = p.connect()
        val cardsSub = p.bridge.sentSubscriptions.lastOrNull {
            it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS && it.socketId == sock2
        }
        assertNotNull("Expected subscribe_cards on reconnected socket", cardsSub)
        assertEquals("Reconnect must preserve valid cardsCursor", savedCursor, cardsSub?.cursor)
        assertFalse(
            "subscribe_cards with cursor must not include projectPage",
            cardsSub?.paramsJson.orEmpty().contains("projectPage"),
        )
    }

    // Fallback cursor and total-loss edge cases

    @Test
    fun fallbackCursorNeverResurrectsAfterCardsResetOrWholeListRefresh() = phone { p ->
        p.connect()
        p.client.runtime.firstCards.rememberFallbackCursor(Beta34Phone.HUB, """{"epoch":"ep-stale","cardSeq":5}""")
        assertNotNull(p.client.runtime.firstCards.cursor(Beta34Phone.HUB))

        // Full local cards_reset clears fallback cursor so next subscribe asks for whole list.
        p.frame("""{"type":"cards_reset","reason":"epoch_changed"}""")
        assertEquals("cards_reset must clear fallback cursor", null, p.client.runtime.firstCards.cursor(Beta34Phone.HUB))

        // Re-seed fallback and trigger wholeList=true refresh: fallback must NOT resurrect.
        p.client.runtime.firstCards.rememberFallbackCursor(Beta34Phone.HUB, """{"epoch":"ep-stale-2","cardSeq":6}""")
        p.bridge.sentSubscriptions.clear()
        p.client.runtime.refreshCardsAndBotsInPlace(Beta34Phone.HUB, wholeList = true)
        val wholeSub = p.bridge.sentSubscriptions.lastOrNull { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS }
        assertNotNull(wholeSub)
        assertEquals("wholeList refresh must send null cursor and never resurrect fallback", null, wholeSub?.cursor)
    }

    @Test
    fun totalNetworkLossWhileConnectingFreesSupervisorSlotForImmediateSubwayExitDial() = phone { p ->
        // Host is in Connecting state (dial 1 pending, not yet connected).
        assertEquals(1, p.dials())
        assertTrue(p.client.runtime.hasPendingSocket(Beta34Phone.HUB))

        // Enter subway while Connecting -> supervisor slot must be released cleanly.
        p.client.onNetworkLost()
        runCurrent()
        assertFalse(p.client.runtime.hasPendingSocket(Beta34Phone.HUB))
        assertTrue(p.client.runtime.reconnect.isNetworkOffline())

        // Exit subway -> must dial immediately without waiting for 8s watchdog!
        p.client.onNetworkAvailable(isPathChange = true)
        runCurrent()
        assertEquals("Subway exit must immediately redial freed Connecting slot", 2, p.dials())
    }

    @Test
    fun sameNetworkKeyCapabilitiesAfterOnLostClearsLossAndLongBackgroundResetsTunnels() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        var nowMs = 10_000L
        val lostCalls = AtomicInteger(0)
        val forgetCalls = AtomicInteger(0)
        val retireCalls = AtomicInteger(0)
        val coordinator = PenRoamingRecoveryCoordinator(
            scope = backgroundScope,
            dispatcher = dispatcher,
            debounceMs = 200L,
            lossConfirmDelayMs = 1_500L,
            onForgetPaths = { forgetCalls.incrementAndGet(); true },
            onRetireTunnels = { retireCalls.incrementAndGet(); 1 },
            onEvictHttpPools = {},
            onNetworkLost = { lostCalls.incrementAndGet() },
            hasHealthyConnections = { true },
            clockMs = { nowMs },
        )

        coordinator.onAvailable("net-1")
        coordinator.onCapabilitiesChanged("net-1", "cell|internet|validated")
        advanceTimeBy(500L)
        runCurrent()

        // onLost followed by same-networkKey non-captive capabilities must cancel loss timer & recover.
        coordinator.onLost("net-1")
        advanceTimeBy(200L)
        coordinator.onCapabilitiesChanged("net-1", "cell|internet|validated")
        advanceTimeBy(2_000L)
        runCurrent()
        assertEquals("Same-networkKey recovery after onLost must cancel total-loss timer", 0, lostCalls.get())
        assertEquals(1, forgetCalls.get())

        // Long background (> 30s) must run foreground tunnel recovery even when hasHealthyConnections() is true.
        coordinator.onBackground()
        nowMs += 45_000L
        coordinator.onForegroundResume()
        advanceTimeBy(300L)
        runCurrent()
        assertEquals("Long background (>=30s) must trigger tunnel recovery on foreground resume", 2, forgetCalls.get())
        assertEquals(2, retireCalls.get())
    }

    @Test
    fun concurrentLossConfirmationCannotOverrideNewerOnAvailableRecovery() {
        assertSerializedRecovery(captive = false)
        assertSerializedRecovery(captive = true)
        assertStaleLossIgnored()
    }

    private fun assertSerializedRecovery(captive: Boolean) = phone { p ->
        p.connect()
        val executor = Executors.newFixedThreadPool(2)
        val ioDispatcher = executor.asCoroutineDispatcher()
        val ioScope = CoroutineScope(SupervisorJob() + ioDispatcher)
        val initialReady = CountDownLatch(1)
        val lossEntered = CountDownLatch(1)
        val allowLossToFinish = CountDownLatch(1)
        val recoveryCompleted = CountDownLatch(1)
        val events = CopyOnWriteArrayList<String>()
        try {
            val coordinator = PenRoamingRecoveryCoordinator(
                scope = ioScope,
                dispatcher = ioDispatcher,
                debounceMs = 0L,
                lossConfirmDelayMs = 0L,
                onForgetPaths = { true },
                onRetireTunnels = { 0 },
                onEvictHttpPools = {},
                onNetworkAvailable = { isPathChange ->
                    p.client.onNetworkAvailable(isPathChange)
                    events.add("available:$isPathChange")
                    if (initialReady.count > 0) initialReady.countDown() else recoveryCompleted.countDown()
                },
                onNetworkLost = {
                    lossEntered.countDown()
                    allowLossToFinish.await(5, TimeUnit.SECONDS)
                    p.client.onNetworkLost()
                    events.add("lost")
                },
                hasHealthyConnections = { p.client.hasHealthyForegroundConnections() },
            )
            coordinator.onAvailable("net-1")
            assertTrue("Initial onAvailable must complete", initialReady.await(5, TimeUnit.SECONDS))

            // Loss confirmation starts concurrently with onAvailable("net-2"); the loss callback is
            // delayed until we release it. Serialization must prevent recovery from racing ahead and
            // getting overwritten by the delayed onNetworkLost().
            coordinator.onLost("net-1")
            assertTrue("Loss callback must begin execution", lossEntered.await(5, TimeUnit.SECONDS))

            coordinator.onAvailable("net-2")
            if (captive) {
                coordinator.onCapabilitiesChanged("net-2", "wifi|captive_portal")
                executor.submit {}.get(5, TimeUnit.SECONDS)
                coordinator.onLost("net-2")
                coordinator.onAvailable("net-3")
                coordinator.onCapabilitiesChanged("net-3", "wifi|captive_portal")
            }
            // The other worker drains the recovery task up to the mutex before this barrier runs.
            executor.submit {}.get(5, TimeUnit.SECONDS)
            assertEquals("Recovery must wait for in-flight loss", 1L, recoveryCompleted.count)
            allowLossToFinish.countDown()
            assertTrue("Recovery must finish after serialized loss completes", recoveryCompleted.await(5, TimeUnit.SECONDS))
            runCurrent()

            assertFalse(
                "Delayed onNetworkLost must NOT leave networkOffline=true after newer onAvailable recovery",
                p.client.runtime.reconnect.isNetworkOffline(),
            )
            assertEquals(listOf("available:false", "lost", "available:${!captive}"), events.toList())
            assertTrue("Newer recovery must start a fresh dial", p.dials() >= 2)
        } finally {
            allowLossToFinish.countDown()
            ioScope.cancel()
            ioDispatcher.close()
            executor.shutdownNow()
        }
    }

    private fun assertStaleLossIgnored() {
        val queued = ArrayDeque<Runnable>()
        val manualDispatcher = object : CoroutineDispatcher() {
            override fun dispatch(context: CoroutineContext, block: Runnable) {
                queued.addLast(block)
            }
        }
        val manualScope = CoroutineScope(SupervisorJob() + manualDispatcher)
        val staleLostCalls = AtomicInteger(0)
        val manualAvailableCalls = AtomicInteger(0)
        try {
            val coordinator = PenRoamingRecoveryCoordinator(
                scope = manualScope,
                dispatcher = manualDispatcher,
                debounceMs = 0L,
                lossConfirmDelayMs = 0L,
                onForgetPaths = { true },
                onRetireTunnels = { 0 },
                onEvictHttpPools = {},
                onNetworkAvailable = { manualAvailableCalls.incrementAndGet() },
                onNetworkLost = { staleLostCalls.incrementAndGet() },
            )
            coordinator.onAvailable("net-a")
            while (queued.isNotEmpty()) queued.removeFirst().run()
            assertEquals(1, manualAvailableCalls.get())

            coordinator.onLost("net-a")
            val delayedLossTask = queued.removeFirst()
            coordinator.onAvailable("net-b")
            while (queued.isNotEmpty()) queued.removeFirst().run()
            assertEquals(2, manualAvailableCalls.get())

            // Delayed loss runnable executes AFTER recovery already completed -> must be ignored.
            delayedLossTask.run()
            assertEquals("Stale delayed loss runnable must never invoke onNetworkLost after recovery", 0, staleLostCalls.get())
        } finally {
            manualScope.cancel()
        }
    }
}
