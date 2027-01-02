package ai.trygoat.bridge.net

import ai.trygoat.bridge.pairing.PairingLink
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class NetworkTest {
    private val wifi = NetworkState(listOf(NetworkSnapshot(1, transport = "wifi", hasInternet = true)), 1)
    private val cellular = NetworkState(listOf(NetworkSnapshot(2, transport = "cellular", hasInternet = true)), 2)

    private class FakeLink : BridgeTransport.Link {
        var closed = false

        override fun send(text: String) = true

        override fun close() {
            closed = true
        }
    }

    private class FakeSession : BridgeLinkSupervisor.Session {
        var closed = false

        override fun onText(text: String) = Unit

        override fun close() {
            closed = true
        }
    }

    private class Setup(scope: TestScope, first: NetworkState, endpoint: String = "wss://host.example/android-bridge/v1") {
        val network = MutableStateFlow(first)
        val dials = ArrayList<Long>()
        val listeners = ArrayList<BridgeTransport.Listener>()
        val links = ArrayList<FakeLink>()
        val sessions = ArrayList<FakeSession>()
        var answer: ((BridgeTransport.Listener) -> Unit)? = { it.onEnd(LinkEnd.LOST) }
        var refused = false
        var stopped = 0
        private val transport = object : BridgeTransport {
            override fun open(pairing: PairingLink, deviceId: String, listener: BridgeTransport.Listener): BridgeTransport.Link {
                dials += scope.currentTime
                listeners += listener
                return FakeLink().also {
                    links += it
                    answer?.invoke(listener)
                }
            }
        }
        val supervisor = BridgeLinkSupervisor(
            scope = scope.backgroundScope,
            transport = transport,
            network = network,
            policy = ReconnectPolicy({ scope.currentTime }, { 0.0 }),
            deviceId = { "d" },
            pairing = { if (refused) null else PairingLink(endpoint, "t".repeat(32)) },
            openSession = { FakeSession().also(sessions::add) },
            onRefused = { refused = true },
            onStopped = { stopped++ },
        )
    }

    @Test
    fun aPhoneWithoutNetworkNeverDials() = runTest {
        val setup = Setup(this, NetworkState())
        setup.supervisor.start()
        advanceTimeBy(60 * 60 * 1000L)
        runCurrent()
        assertEquals(LinkState.OFFLINE, setup.supervisor.state.value)
        assertTrue(setup.dials.isEmpty())
        setup.network.value = wifi
        runCurrent()
        assertEquals(1, setup.dials.size)
    }

    @Test
    fun aHostThatIsDownIsDialedLessAndLess() = runTest {
        val setup = Setup(this, wifi)
        setup.supervisor.start()
        advanceTimeBy(10 * 60 * 1000L)
        runCurrent()
        val gaps = setup.dials.zipWithNext { a, b -> b - a }
        assertTrue(gaps.zipWithNext().all { (a, b) -> b >= a })
        assertTrue("dialed too often: " + gaps.size, gaps.size < 20)
        assertEquals(ReconnectPolicy.MAX_MS, gaps.last())
    }

    @Test
    fun aNewNetworkIsTriedAtOnceButNotInAStorm() = runTest {
        val setup = Setup(this, wifi)
        setup.supervisor.start()
        advanceTimeBy(5 * 60 * 1000L)
        runCurrent()
        val before = setup.dials.size
        setup.network.value = cellular
        advanceTimeBy(10)
        assertEquals(before + 1, setup.dials.size)
        repeat(100) {
            setup.network.value = if (it % 2 == 0) wifi else cellular
            advanceTimeBy(10)
        }
        assertTrue(setup.dials.zipWithNext { a, b -> b - a }.all { it >= ReconnectPolicy.MIN_MS })
    }

    @Test
    fun aNetworkChangeRightAfterAFailureIsNotMissed() = runTest {
        val setup = Setup(this, wifi)
        setup.supervisor.start()
        // Dials at 0, 1, 3, 7 and 15 seconds. The change comes half a second after the last one.
        advanceTimeBy(15_500)
        assertEquals(5, setup.dials.size)
        setup.network.value = cellular
        advanceTimeBy(600)
        assertEquals(6, setup.dials.size)
    }

    @Test
    fun aLinkMovesToTheNewNetworkAndItsOldSessionStops() = runTest {
        val setup = Setup(this, wifi)
        setup.answer = { it.onOpen(FakeLink()) }
        setup.supervisor.start()
        runCurrent()
        assertEquals(LinkState.CONNECTED, setup.supervisor.state.value)
        setup.network.value = cellular
        advanceTimeBy(1500)
        assertTrue(setup.sessions[0].closed)
        assertTrue(setup.links[0].closed)
        assertEquals(2, setup.dials.size)
        assertFalse(setup.sessions[1].closed)
    }

    @Test
    fun aRefusedPairingIsNotDialedAgain() = runTest {
        val setup = Setup(this, wifi)
        setup.answer = { it.onEnd(LinkEnd.REFUSED) }
        setup.supervisor.start()
        advanceTimeBy(60 * 60 * 1000L)
        runCurrent()
        assertEquals(1, setup.dials.size)
        assertEquals(1, setup.stopped)
        assertEquals(LinkState.NEEDS_PAIRING, setup.supervisor.state.value)
        setup.supervisor.stop()
        assertEquals(LinkState.NEEDS_PAIRING, setup.supervisor.state.value)
    }

    @Test
    fun aStoppedSupervisorIgnoresALateAnswer() = runTest {
        val setup = Setup(this, wifi)
        setup.answer = null
        setup.supervisor.start()
        runCurrent()
        setup.supervisor.stop()
        runCurrent()
        setup.listeners.single().onOpen(FakeLink())
        assertTrue(setup.sessions.isEmpty())
        assertEquals(LinkState.OFF, setup.supervisor.state.value)
    }

    @Test
    fun aDialThatCannotStartIsAFailedDial() = runTest {
        val setup = Setup(this, wifi)
        setup.answer = { throw IllegalArgumentException("bad address") }
        setup.supervisor.start()
        advanceTimeBy(5000)
        assertEquals(3, setup.dials.size)
        assertEquals(LinkState.WAITING, setup.supervisor.state.value)
    }

    @Test
    fun aPortForwardWorksWithoutNetwork() = runTest {
        val setup = Setup(this, NetworkState(), "ws://127.0.0.1:9000/android-bridge/v1")
        setup.supervisor.start()
        runCurrent()
        assertEquals(1, setup.dials.size)
    }

    @Test
    fun aShortLinkCountsAsAFailureAndAStableOneDoesNot() {
        var now = 0L
        val policy = ReconnectPolicy({ now }, { 0.0 })
        fun end(lasted: Long): Long {
            policy.onConnected()
            now += lasted
            return policy.onEnded()
        }
        assertEquals(listOf(1000L, 2000L, 4000L), listOf(end(10), end(10), end(10)))
        assertEquals(1000L, end(ReconnectPolicy.STABLE_MS))
    }

    @Test
    fun theTableFollowsTheDefaultNetwork() {
        val table = NetworkTable()
        table.setDefault(1)
        assertFalse("nothing is known yet", table.state().isOnline)
        assertTrue(table.update(1) { it.copy(hasInternet = true) }.isOnline)
        assertFalse(table.update(1) { it.copy(isBlocked = true) }.isOnline)
        table.update(2) { it.copy(hasInternet = true, interfaceName = "rmnet0", addresses = listOf("10.0.0.2")) }
        assertFalse("another network is not the default", table.state().isOnline)
        assertTrue(table.setDefault(2).isOnline)
        assertTrue(table.lost(1).isOnline)
        assertEquals("rmnet0", table.state().current?.interfaceName)
        assertFalse(table.lost(2).isOnline)
        table.setDefault(3)
        table.update(3) { it.copy(hasInternet = true) }
        assertFalse(table.clear().isOnline)
    }

    @Test
    fun routeKeyValidationPromotionAndSameHandleIpDnsRebind() = runTest {
        val base = NetworkSnapshot(1, "wlan0", listOf("10.0.0.10", "fe80::1"), listOf("8.8.8.8", "1.1.1.1"), "wifi", hasInternet = true, isValidated = false)
        assertEquals("1|0|wlan0|10.0.0.10,fe80::1|1.1.1.1,8.8.8.8", base.routeKey)
        assertEquals(base.routeKey, base.copy(addresses = base.addresses.reversed(), dnsServers = base.dnsServers.reversed()).routeKey)

        // Backed-off unvalidated handle resets backoff and dials immediately when validated.
        val backingOff = Setup(this, NetworkState(listOf(base), 1))
        backingOff.supervisor.start()
        advanceTimeBy(5 * 60 * 1000L); runCurrent()
        val before = backingOff.dials.size
        backingOff.network.value = NetworkState(listOf(base.copy(isValidated = true)), 1)
        advanceTimeBy(10)
        assertEquals(before + 1, backingOff.dials.size)
        advanceTimeBy(ReconnectPolicy.MIN_MS + 10)
        assertEquals(before + 2, backingOff.dials.size)

        // Connected link ignores validation true->false flicker but immediately rebinds on IP or DNS change.
        val validated = base.copy(isValidated = true)
        val live = Setup(this, NetworkState(listOf(validated), 1)).apply { answer = { it.onOpen(FakeLink()) } }
        live.supervisor.start(); runCurrent()
        live.network.value = NetworkState(listOf(validated.copy(isValidated = false)), 1)
        advanceTimeBy(2000)
        assertEquals(1, live.dials.size)
        assertFalse(live.sessions[0].closed)
        val ipChanged = validated.copy(addresses = listOf("10.0.0.22"))
        live.network.value = NetworkState(listOf(ipChanged), 1)
        advanceTimeBy(1500)
        assertTrue(live.sessions[0].closed && live.links[0].closed)
        assertEquals(2, live.dials.size)
        live.network.value = NetworkState(listOf(ipChanged.copy(dnsServers = listOf("9.9.9.9"))), 1)
        advanceTimeBy(1500)
        assertTrue(live.sessions[1].closed)
        assertEquals(3, live.dials.size)
    }
}

