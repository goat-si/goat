package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectSupervisorUniFfi
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect.Companion.OVER_CAP_FLOOR_MS
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect.Companion.WS_CLOSE_OVER_CAP
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.SupervisorAction
import si.goat.mobile.core.transport.SupervisorFleetBinding
import si.goat.mobile.core.transport.SupervisorFleetConfig
import si.goat.mobile.core.transport.SupervisorHostSpec
import si.goat.mobile.core.transport.SupervisorHostState
import si.goat.mobile.testsupport.InMemorySecretStore

/**
 * A manual Reconnect skips the ordinary retry pause and the circuit breaker, and keeps the pause the relay asks for with 4430
 * (monthly data cap). With the host library (native/goat-pen-rs/scripts/build-host-test-ffi.sh) the supervisor here is the Rust one.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ManualReconnectOverCapTest : Beta14SupervisorFixtures() {
    private val start = 100_000L

    private fun supervisor(circuitFailureThreshold: Int = 5): SupervisorFleetBinding =
        DirectSupervisorUniFfi.create(SupervisorFleetConfig(circuitFailureThreshold = circuitFailureThreshold, rngSeed = 7L)).also {
            it.syncCatalog(listOf(SupervisorHostSpec(ENV, "Studio", isHub = true, enabled = true, isDirectLan = false)), ENV)
        }

    private fun SupervisorFleetBinding.dials(nowMs: Long): Boolean =
        requestConnect(ENV, nowMs).any { it is SupervisorAction.DialSocket && it.environmentId == ENV }

    private fun assertFloorHolds(sup: SupervisorFleetBinding, closedAt: Long) {
        assertFalse("No dial right after Reconnect", sup.dials(closedAt + 1_000L))
        val state = sup.hostState(ENV)
        assertTrue("The state shows the pause of the relay: $state", state is SupervisorHostState.Backoff)
        state as SupervisorHostState.Backoff
        assertEquals("ERR_PEN_OVER_CAP", state.lastError)
        assertEquals(closedAt + OVER_CAP_FLOOR_MS, state.retryAtMs)
        assertFalse("No dial one millisecond before the end", sup.dials(closedAt + OVER_CAP_FLOOR_MS - 1L))
        assertTrue("A dial at the end", sup.dials(closedAt + OVER_CAP_FLOOR_MS))
    }

    @Test
    fun manualReconnectKeepsTheOverCapPause() = supervisor().use { sup ->
        assertTrue(sup.dials(start))
        sup.onSocketClosed(ENV, WS_CLOSE_OVER_CAP, "over_cap", start)
        sup.clearHostForManualRetry(ENV)
        sup.clearHostForManualRetry(ENV)
        assertFloorHolds(sup, start)
    }

    @Test
    fun manualReconnectAfterDisconnectKeepsTheOverCapPause() = supervisor().use { sup ->
        assertTrue(sup.dials(start))
        sup.onSocketClosed(ENV, WS_CLOSE_OVER_CAP, "over_cap", start)
        sup.requestDisconnect(ENV)
        sup.clearHostForManualRetry(ENV)
        assertFloorHolds(sup, start)
    }

    @Test
    fun manualReconnectKeepsTheOverCapPauseOfAnOpenCircuit() = supervisor(circuitFailureThreshold = 1).use { sup ->
        assertTrue(sup.dials(start))
        assertTrue(sup.onSocketClosed(ENV, WS_CLOSE_OVER_CAP, "over_cap", start) is SupervisorHostState.CircuitOpen)
        sup.clearHostForManualRetry(ENV)
        assertFloorHolds(sup, start)
    }

    @Test
    fun manualReconnectStillSkipsTheOrdinaryPauseAndTheCircuit() = supervisor(circuitFailureThreshold = 3).use { sup ->
        assertTrue(sup.dials(start))
        assertTrue(sup.onSocketClosed(ENV, 1006, "network_error", start) is SupervisorHostState.Backoff)
        sup.clearHostForManualRetry(ENV)
        assertTrue("Ordinary backoff is over at once", sup.dials(start))
        assertEquals("The attempts count from the start again", 1, (sup.hostState(ENV) as SupervisorHostState.Connecting).attempt)

        var closed: SupervisorHostState = SupervisorHostState.Disconnected
        repeat(3) {
            if (it > 0) assertTrue(sup.dials(start + it))
            closed = sup.onSocketClosed(ENV, 1006, "network_error", start + it)
        }
        assertTrue("$closed", closed is SupervisorHostState.CircuitOpen)
        assertFalse("The circuit is open", sup.dials(start + 10L))
        sup.clearHostForManualRetry(ENV)
        assertTrue("An ordinary circuit is closed at once", sup.dials(start + 10L))
    }

    @Test
    fun anEndedOverCapPauseLeavesNothingBehind() = supervisor().use { sup ->
        assertTrue(sup.dials(start))
        sup.onSocketClosed(ENV, WS_CLOSE_OVER_CAP, "over_cap", start)
        val end = start + OVER_CAP_FLOOR_MS
        assertTrue(sup.dials(end))
        assertTrue(sup.onSocketClosed(ENV, 1006, "network_error", end) is SupervisorHostState.Backoff)
        sup.clearHostForManualRetry(ENV)
        assertTrue(sup.dials(end))
        assertEquals("Reconnect resets the attempts again", 1, (sup.hostState(ENV) as SupervisorHostState.Connecting).attempt)
    }

    @Test
    fun reconnectButtonWaitsForTheRelayAndThenDialsByItself() = runTest {
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, listOf(ENV))
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { testScheduler.currentTime },
        )
        runCurrent()
        bridge.emitCloseDetail(ENV, bridge.openedManagedSockets.last().second.socketId, WS_CLOSE_OVER_CAP, "over_cap", "ERR_PEN_OVER_CAP")
        runCurrent()
        val dialsBefore = bridge.openedManagedSockets.size

        advanceTimeBy(5_000L)
        client.reconnectActiveHost()
        runCurrent()
        assertEquals("Reconnect does not dial during the pause of the relay", dialsBefore, bridge.openedManagedSockets.size)
        assertTrue("The retry at the end of the pause is still planned", client.hasPendingReconnectTimer(ENV))
        advanceTimeBy(54_000L)
        runCurrent()
        assertEquals(dialsBefore, bridge.openedManagedSockets.size)
        advanceTimeBy(1_500L)
        runCurrent()
        assertEquals("The phone dials by itself after the pause", dialsBefore + 1, bridge.openedManagedSockets.size)
        client.disconnectHost(ENV)
    }

    private companion object {
        const val ENV = "env-cap-manual"
    }
}
