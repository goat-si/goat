package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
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
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.features.richcontent.chart.ChartJsonParseResult
import si.goat.mobile.features.richcontent.chart.ChartJsonType
import si.goat.mobile.features.richcontent.chart.parseChartJson
import si.goat.mobile.features.threads.detail.MarkdownBlock
import si.goat.mobile.features.threads.detail.ThreadMarkdownBlockCache
import si.goat.mobile.features.threads.detail.buildInlineMarkdownPresentation
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.testsupport.InMemorySecretStore

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta14SupervisorAndMarkdownTest : Beta14SupervisorFixtures() {

    @Test
    fun singleHostFullJitterHasNonZeroVarianceAndStaysWithin30sCap() = runTest {
        // Sample first-attempt delays across 12 independent single-host coordinators.
        val observedDelays = mutableListOf<Long>()
        for (trial in 1..12) {
            val singleHost = host("env-solo-$trial")
            var dialedAt: Long? = null
            val start = testScheduler.currentTime
            val reconnect = LiveGoatCoreClientReconnect(
                scope = this,
                hostLookup = { if (it == singleHost.environmentId) singleHost else null },
                allHostsProvider = { listOf(singleHost) },
                isConnected = { false },
                hasPendingSocket = { false },
                reconnectHost = { dialedAt = testScheduler.currentTime - start },
                clockMs = { testScheduler.currentTime },
            )
            reconnect.scheduleBackoffIfEligible(singleHost.environmentId)
            advanceTimeBy(30_000L)
            runCurrent()
            val delay = dialedAt
            assertNotNull("Trial $trial must dial within 30s", delay)
            assertTrue("Delay must be within [0, 300ms] on attempt 0 (got $delay)", delay!! in 0L..300L)
            observedDelays += delay
        }
        assertTrue(
            "Single-host Full Jitter must produce non-zero variance across trials (got $observedDelays)",
            observedDelays.toSet().size >= 3,
        )
    }

    @Test
    fun flappingUnder30sDoesNotResetBackoffAttemptCounter() = runTest {
        val singleHost = host("env-flap")
        val dialTimes = mutableListOf<Long>()
        val reconnect = LiveGoatCoreClientReconnect(
            scope = this,
            hostLookup = { if (it == singleHost.environmentId) singleHost else null },
            allHostsProvider = { listOf(singleHost) },
            isConnected = { false },
            hasPendingSocket = { false },
            reconnectHost = { dialTimes += testScheduler.currentTime },
            clockMs = { testScheduler.currentTime },
        )

        // Flap 6 times with < 30s uptime each (connect at t, drop 5s later).
        // Under Rust BackoffController, attempt escalates 0->1->2->3->4->5 (ceilings 300, 600, 1200, 2400, 4800, 9600),
        // so at least one flap delay MUST exceed 300ms (proving attempt was NOT reset to 0 on connect!).
        val flapDelays = mutableListOf<Long>()
        repeat(6) {
            reconnect.onConnected(singleHost.environmentId)
            advanceTimeBy(5_000L)
            runCurrent()
            val dropAt = testScheduler.currentTime
            val before = dialTimes.size
            reconnect.scheduleBackoffIfEligible(singleHost.environmentId)
            advanceTimeBy(30_000L)
            runCurrent()
            assertEquals("Expected reconnect dial after flap", before + 1, dialTimes.size)
            flapDelays += (dialTimes.last() - dropAt)
        }
        assertTrue(
            "Flapping <30s must NOT reset attempt counter to 0 (delays=$flapDelays)",
            flapDelays.any { it > 300L },
        )

        // Now stay connected >= 30s (35s) and drop -> attempt counter MUST reset to 0 (ceiling 300ms).
        reconnect.onConnected(singleHost.environmentId)
        advanceTimeBy(35_000L)
        runCurrent()
        val healthyDropAt = testScheduler.currentTime
        val beforeHealthy = dialTimes.size
        reconnect.scheduleBackoffIfEligible(singleHost.environmentId)
        advanceTimeBy(350L)
        runCurrent()
        assertEquals("Healthy >=30s uptime must reset backoff attempt to 0 (<=300ms)", beforeHealthy + 1, dialTimes.size)
        assertTrue("Post-healthy delay must be <= 300ms", dialTimes.last() - healthyDropAt <= 300L)
    }

    @Test
    fun closeCode4430Enforces60SecondOverCapFloor() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, listOf("env-cap"))
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            clockMs = { testScheduler.currentTime },
        )
        runCurrent()
        val sock1 = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-cap",
                socketId = sock1,
                connected = true,
                attachmentEpoch = 1L,
                revision = 1L,
            ),
        )
        runCurrent()
        assertTrue(client.workspace.value.connectionState is CoreConnectionState.Connected)

        val opensBefore4430 = bridge.openedManagedSockets.size
        bridge.emitCloseDetail("env-cap", sock1, 4430, "over_cap", "ERR_PEN_OVER_CAP")
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-cap",
                socketId = sock1,
                connected = false,
                attachmentEpoch = 1L,
                closeCode = 4430,
                revision = 2L,
            ),
        )
        runCurrent()
        assertTrue("4430 close must arm reconnect timer", client.hasPendingReconnectTimer("env-cap"))

        // Even at 59s AND after network/foreground bounce, 4430 floor must NOT dial early!
        advanceTimeBy(59_000L)
        runCurrent()
        client.onNetworkAvailable()
        runCurrent()
        assertEquals(
            "4430 over-cap must NOT redial before 60s floor",
            opensBefore4430,
            bridge.openedManagedSockets.size,
        )

        // Crossing 60s unlocks the redial.
        advanceTimeBy(1_500L)
        runCurrent()
        assertEquals(
            "4430 over-cap must redial once >= 60s floor elapses",
            opensBefore4430 + 1,
            bridge.openedManagedSockets.size,
        )
        client.disconnectHost("env-cap")
    }

    @Test
    fun fiveConsecutiveFailuresTripTheCircuitBreaker() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, listOf("env-cb"))
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            clockMs = { testScheduler.currentTime },
        )
        runCurrent()

        // Drive 5 consecutive pending dial failures (1006).
        repeat(5) { idx ->
            val pendingSock = bridge.openedManagedSockets.last().second.socketId
            bridge.emitCloseDetail("env-cb", pendingSock, 1006, "network_error", null)
            runCurrent()
            if (idx < 4) {
                // Failures 1..4 use backoff <= 2.4s and redial.
                val before = bridge.openedManagedSockets.size
                advanceTimeBy(2_500L)
                runCurrent()
                assertEquals("Failure ${idx + 1} must redial within 2.5s", before + 1, bridge.openedManagedSockets.size)
            }
        }

        val opensAtCircuitTrip = bridge.openedManagedSockets.size
        // Failure #5 tripped the 8s circuit breaker: advancing 7s must NOT dial!
        advanceTimeBy(7_000L)
        runCurrent()
        assertEquals(
            "5th failure must hold the 8s circuit breaker cooldown without dialing at 7s",
            opensAtCircuitTrip,
            bridge.openedManagedSockets.size,
        )

        // Crossing 8s fires half-open probe dial!
        advanceTimeBy(1_500L)
        runCurrent()
        assertEquals(
            "Circuit breaker must emit half-open probe dial once the 8s cooldown expires",
            opensAtCircuitTrip + 1,
            bridge.openedManagedSockets.size,
        )
        client.disconnectHost("env-cb")
    }

    @Test
    fun quiet8sKeepalivePingAnd3sPongTimeoutRecyclesSocket() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, listOf("env-ka"))
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            clockMs = { testScheduler.currentTime },
        )
        runCurrent()
        val sock1 = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-ka",
                socketId = sock1,
                connected = true,
                attachmentEpoch = 1L,
                revision = 1L,
            ),
        )
        runCurrent()
        bridge.answersLinkQuestions = false
        val framesBeforeSilence = bridge.sentRawTextFrames.size

        // 7s of silence: NO keepalive ping yet!
        advanceTimeBy(7_000L)
        runCurrent()
        assertEquals("Keepalive must stay silent before 8s", framesBeforeSilence, bridge.sentRawTextFrames.size)
        assertTrue(client.workspace.value.connectionState is CoreConnectionState.Connected)

        // At 8s of silence: quiet keepalive ping MUST be sent!
        advanceTimeBy(1_500L)
        runCurrent()
        assertTrue(
            "Quiet 8s keepalive must transmit a probe frame",
            bridge.sentRawTextFrames.size > framesBeforeSilence,
        )
        assertTrue(
            "Socket must remain connected while awaiting the answer",
            client.workspace.value.connectionState is CoreConnectionState.Connected,
        )

        // 3s without an answer -> socket MUST recycle (close + reconnect)!
        advanceTimeBy(3_500L)
        runCurrent()
        assertTrue(
            "Missing pong after 3s must close the stale socket",
            bridge.closedSocketIds.any { it.first == sock1 },
        )
        assertTrue(
            "Recycled socket must either open a replacement or arm reconnect backoff",
            bridge.openedManagedSockets.size > 1 || client.hasPendingReconnectTimer("env-ka"),
        )
        client.disconnectHost("env-ka")
    }

    @Test
    fun hundredMachineCatalogEnforcesMaxTwoActiveSocketsAndEvictsOlderDirectPeer() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val hundredIds = (1..100).map { "env-m-$it" }
        seedHosts(store, hundredIds)
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            clockMs = { testScheduler.currentTime },
        )
        runCurrent()
        advanceTimeBy(10_000L)
        runCurrent()

        val initialOpenHosts = bridge.openedManagedSockets.map { it.first }.distinct()
        assertTrue(
            "100-machine startup must NEVER dial more than 2 sockets (got ${initialOpenHosts.size}: $initialOpenHosts)",
            initialOpenHosts.size <= 2,
        )
        assertTrue("Home Hub env-m-1 must be dialed", "env-m-1" in initialOpenHosts)

        // Connect Home Hub (env-m-1).
        val homeSock = bridge.openedManagedSockets.first { it.first == "env-m-1" }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-m-1",
                socketId = homeSock,
                connected = true,
                attachmentEpoch = 1L,
                revision = 1L,
            ),
        )
        runCurrent()

        // Demand Direct peer env-m-42 -> should open as Socket #2 (<= 2 total).
        client.switchActiveHost("env-m-42")
        runCurrent()
        val direct42Sock = bridge.openedManagedSockets.lastOrNull { it.first == "env-m-42" }?.second?.socketId
        assertNotNull("Demanding remote machine env-m-42 must open Direct slot", direct42Sock)
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-m-42",
                socketId = direct42Sock!!,
                connected = true,
                attachmentEpoch = 1L,
                revision = 2L,
            ),
        )
        runCurrent()
        assertTrue(
            "Active sockets must stay <= 2 after demanding env-m-42",
            client.runtime.connectedEnvironmentIds().size <= 2,
        )

        // Demand a NEW peer env-m-77 -> since env-m-42 was promoted to Home Hub on connect,
        // demanding env-m-77 MUST evict the older Direct peer (env-m-1), keeping active <= 2!
        client.switchActiveHost("env-m-77")
        runCurrent()
        assertTrue(
            "Demanding env-m-77 must close the older Direct peer (env-m-1 or env-m-42)",
            bridge.closedSocketIds.any { it.first == homeSock || it.first == direct42Sock },
        )
        val direct77Sock = bridge.openedManagedSockets.lastOrNull { it.first == "env-m-77" }?.second?.socketId
        assertNotNull("Demanding remote machine env-m-77 must open Direct slot", direct77Sock)
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-m-77",
                socketId = direct77Sock!!,
                connected = true,
                attachmentEpoch = 1L,
                revision = 3L,
            ),
        )
        runCurrent()
        val liveConnected = client.runtime.connectedEnvironmentIds()
        assertTrue(
            "100-machine fleet must keep active sockets <= 2 (connected=$liveConnected)",
            liveConnected.size <= 2,
        )
        assertTrue("Promoted Hub env-m-42 must remain connected", "env-m-42" in liveConnected)
        assertTrue("Newly demanded peer env-m-77 must be connected", "env-m-77" in liveConnected)
        assertFalse("Evicted older peer env-m-1 must NOT remain connected", "env-m-1" in liveConnected)

        client.disconnectHost("env-m-42")
        client.disconnectHost("env-m-77")
    }

}
