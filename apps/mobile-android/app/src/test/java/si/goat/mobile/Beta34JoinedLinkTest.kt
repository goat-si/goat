package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectLinkHealthUniFfi
import si.goat.mobile.core.ffi.DirectSupervisorUniFfi
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle
import si.goat.mobile.core.transport.LinkPhase
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect.Companion.OVER_CAP_FLOOR_MS
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect.Companion.WS_CLOSE_OVER_CAP
import si.goat.mobile.core.transport.SupervisorAction
import si.goat.mobile.core.transport.SupervisorFleetBinding
import si.goat.mobile.core.transport.SupervisorFleetConfig
import si.goat.mobile.core.transport.SupervisorHostSpec
import si.goat.mobile.core.transport.SupervisorHostState

/**
 * Android .34 with the link rules of the shared library. With the host library (native/goat-pen-rs/scripts/build-host-test-ffi.sh)
 * the supervisor is the Rust one. Without it the Kotlin stand-in has to behave the same, and the tests named `rust` are skipped.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], instrumentedPackages = ["si.goat.mobile.beta34link"])
class Beta34JoinedLinkTest {
    @Before fun setUp() = Dispatchers.setMain(UnconfinedTestDispatcher())
    @After fun tearDown() = Dispatchers.resetMain()

    /** A computer that knows `client-ping/1`. */
    private class PingBridge : FakeNativeClientBridge() {
        val pings = mutableListOf<String>()
        var answers = true
        override fun isClientPingGranted(socketId: String) = true
        override fun sendClientPing(socketId: String): Long {
            pings += socketId
            val id = pings.size
            if (answers) pong(socketId, id)
            return id.toLong()
        }
        fun pong(socketId: String, id: Int) =
            emitInboundFrame(Beta34Phone.HUB, socketId, """{"type":"client_pong","id":$id,"clientTsMs":1,"hostTsMs":2}""")
    }

    private fun phone(body: suspend TestScope.(Beta34Phone, PingBridge) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        val bridge = PingBridge()
        val phone = Beta34Phone(this, bridge)
        runCurrent()
        try {
            body(phone, bridge)
        } finally {
            phone.client.didEnterBackground()
        }
    }

    private fun Beta34Phone.health() = client.runtime.linkHealth.health(Beta34Phone.HUB)

    private fun rustSupervisor(): SupervisorFleetBinding {
        assumeTrue("Needs the bindings of the host library", DirectSupervisorUniFfi.IS_DIRECT_COMPILED)
        return DirectSupervisorUniFfi.create(SupervisorFleetConfig(rngSeed = 7L)).also {
            it.syncCatalog(listOf(SupervisorHostSpec(ENV, "Studio", isHub = true, enabled = true, isDirectLan = false)), ENV)
        }
    }

    private fun SupervisorFleetBinding.dials(nowMs: Long): Boolean =
        requestConnect(ENV, nowMs).any { it is SupervisorAction.DialSocket && it.environmentId == ENV }

    @Test
    fun rustLinkRulesAreCompiledAndAttached() = rustSupervisor().use { sup ->
        assertTrue("src/linkHealthDirect is compiled", DirectLinkHealthUniFfi.IS_DIRECT_COMPILED)
        assertTrue("The library is loaded", sup.isNativeRust)
        assertNotNull("DirectSupervisorUniFfi.create attaches them", sup.link)
        assertTrue("Rust ends a silent connection", sup.link!!.ownsKeepaliveDeadline)
    }

    @Test
    fun rustSaysSlowOnlyForALostConnection() = rustSupervisor().use { sup ->
        val link = sup.link!!
        assertTrue(sup.dials(START))
        sup.onSocketConnected(ENV, START)
        link.setHostSyncing(ENV, true, START)
        val loading = link.linkHealth(ENV, START + 60_000)!!
        assertEquals(LinkPhase.SYNCING, loading.phase)
        assertFalse("However long a list takes", loading.showSlowNotice)
        val lostAt = START + 60_000
        sup.onSocketClosed(ENV, 1006, "network_error", lostAt)
        assertFalse(link.linkHealth(ENV, lostAt + 2_999)!!.showSlowNotice)
        assertTrue(link.linkHealth(ENV, lostAt + 3_000)!!.showSlowNotice)
    }

    @Test
    fun rustKeepsTheRelaysPauseThroughReconnectWakeAndPathChange() = rustSupervisor().use { sup ->
        val link = sup.link!!
        assertTrue(sup.dials(START))
        sup.onSocketClosed(ENV, WS_CLOSE_OVER_CAP, "over_cap", START)
        val end = START + OVER_CAP_FLOOR_MS
        sup.clearHostForManualRetry(ENV)
        link.onForegroundWake(START + 1_000)
        link.onNetworkPathChange(START + 2_000)
        sup.clearHostForManualRetry(ENV)
        assertEquals(end, link.linkHealth(ENV, START + 3_000)!!.dialBlockedUntilMs)
        assertFalse(sup.dials(end - 1))
        assertEquals(null, link.linkHealth(ENV, end)!!.dialBlockedUntilMs)
        assertTrue(sup.dials(end))
    }

    @Test
    fun rustKeepsThePauseOfASecondSocketThroughReconnect() {
        for (isKnownToRust in listOf(true, false)) rustSupervisor().use { sup ->
            val link = sup.link!!
            link.setParallelReplacementEnabled(true, START)
            assertTrue(sup.dials(START))
            sup.onSocketConnected(ENV, START)
            link.onNetworkPathChange(START + 1_000)
            val leg = sup.tick(START + 1_000).filterIsInstance<SupervisorAction.DialSocket>().single().socketId
            // The app also dials by itself, and then the supervisor has no id for the socket.
            if (isKnownToRust) link.onReplacementClosed(ENV, leg, WS_CLOSE_OVER_CAP, "over_cap", START + 1_000)
            link.noteOverCap(ENV, START + 1_000)
            sup.onSocketClosed(ENV, 1006, "network_error", START + 2_000)
            sup.clearHostForManualRetry(ENV)
            val end = START + 1_000 + OVER_CAP_FLOOR_MS
            assertEquals("isKnownToRust=$isKnownToRust", end, link.linkHealth(ENV, START + 3_000)?.dialBlockedUntilMs)
            assertEquals("isKnownToRust=$isKnownToRust", null, link.linkHealth(ENV, end)?.dialBlockedUntilMs)
        }
    }

    /** Two computers share the one place for a second dial. A socket that opens for the first must not push the dial of the other out. */
    @Test
    fun rustKeepsTheRouteOfTheOtherComputer() = rustSupervisor().use { sup ->
        val link = sup.link!!
        val ids = listOf(ENV, OTHER)
        sup.syncCatalog(ids.map { SupervisorHostSpec(it, it, isHub = it == ENV, enabled = true, isDirectLan = false) }, ENV)
        link.setParallelReplacementEnabled(true, START)
        for (id in ids) {
            sup.requestConnect(id, START)
            sup.onSocketConnected(id, START)
        }
        link.onNetworkPathChange(START + 1_000)
        val first = sup.tick(START + 1_000).filterIsInstance<SupervisorAction.DialSocket>().single().environmentId
        val other = ids.single { it != first }
        link.onKeepalivePong(first, (sup.hostState(first) as SupervisorHostState.Connected).socketId, START + 1_200)
        val leg = sup.tick(START + 1_300).filterIsInstance<SupervisorAction.DialSocket>().single()
        assertEquals("The place is free again", other, leg.environmentId)
        sup.onSocketConnected(first, START + 1_400)
        link.onReplacementClosed(other, leg.socketId, 1006, "network_error", START + 1_500)
        sup.onSocketClosed(other, 1006, "network_error", START + 1_600)
        val again = sup.requestConnect(other, START + 12_000)
        assertTrue("${sup.hostState(other)}", again.any { it is SupervisorAction.DialSocket && it.environmentId == other })
    }

    /** The answer to the question of the old network says nothing about the new one, so a check that runs asks again. */
    @Test
    fun aPathChangeDuringACheckAsksAgainAndOnlyThatAnswerCounts() = phone { p, bridge ->
        val socket = p.connect()
        bridge.answers = false
        p.client.onNetworkAvailable()
        runCurrent()
        val before = bridge.pings.size
        assertTrue(before > 0)
        advanceTimeBy(300)
        p.client.onNetworkAvailable()
        runCurrent()
        if (DirectLinkHealthUniFfi.IS_DIRECT_COMPILED) assertTrue("A new ping for the new path", bridge.pings.size > before)
        bridge.pong(socket, before)
        runCurrent()
        assertEquals("An answer from before the change", LinkPhase.PROBING, p.health()?.phase)
        val asked = bridge.pings.size
        assertTrue(asked > before)
        bridge.pong(socket, asked)
        runCurrent()
        assertEquals(LinkPhase.CONNECTED, p.health()?.phase)
        assertFalse(p.isClosed(socket))
    }

    @Test
    fun theRelaysLimitForASocketOfReconnectStopsTheNextReconnect() = phone { p, _ ->
        val older = p.connect()
        p.reconnect()
        assertEquals("Dialled by the app, not by the supervisor", 2, p.dials())
        p.refuseDial(code = WS_CLOSE_OVER_CAP)
        p.reconnect()
        advanceTimeBy(5_000)
        p.reconnect()
        assertEquals(2, p.dials())
        assertEquals(older, p.attached())
        p.drop(older)
        p.reconnect()
        advanceTimeBy(50_000)
        p.reconnect()
        assertEquals("Not before the minute is over", 2, p.dials())
        advanceTimeBy(6_000)
        assertEquals("Then by itself", 3, p.dials())
    }

    @Test
    fun aReconnectThatFailsLeavesTheOpenSocketWatched() = phone { p, bridge ->
        val older = p.connect()
        p.reconnect()
        assertEquals(2, p.dials())
        p.refuseDial()
        advanceTimeBy(30_000)
        assertEquals(older, p.attached())
        assertFalse(p.isClosed(older))
        assertEquals(LinkPhase.CONNECTED, p.health()?.phase)
        assertEquals(false, p.health()?.showSlowNotice)
        val asked = bridge.pings.size
        bridge.answers = false
        advanceTimeBy(20_000)
        assertTrue("It is still asked", bridge.pings.size > asked)
        assertTrue("And replaced when it is silent", p.isClosed(older))
    }

    /** The phone has one route to a computer, and Rust rests a route for five minutes when a dial beside a working socket fails on it. */
    @Test
    fun aDialThatFailsAfterTheOpenSocketWasDroppedIsRepeated() = phone { p, _ ->
        p.connect()
        LiveGoatCoreClientRuntimeSocketLifecycle.teardownForRedial(p.client.runtime, Beta34Phone.HUB, "dropped by the app")
        advanceTimeBy(20_000)
        val dials = p.dials()
        assertTrue("Dialled again", dials > 1)
        p.refuseDial()
        advanceTimeBy(20_000)
        assertTrue("And again after that one failed", p.dials() > dials)
    }

    /** The network changes twice, and the socket of the first change opens. The supervisor waits for another one by then. */
    @Test
    fun aSocketOfAnEarlierNetworkChangeOutlivesTheCheckOfTheOlderOne() = phone { p, bridge ->
        p.connect()
        bridge.answers = false
        p.client.onNetworkAvailable()
        advanceTimeBy(600)
        p.client.onNetworkAvailable()
        runCurrent()
        bridge.answers = true
        val second = p.connect()
        repeat(20) {
            advanceTimeBy(1_000)
            assertFalse("Closed after ${it + 1} s", p.isClosed(second))
        }
        assertEquals(second, p.attached())
    }

    /** The open socket answered, so the supervisor gave the second one up. That one fails, and later the open one ends. */
    @Test
    fun aSocketThatEndsAfterAGoodNetworkChangeIsDialledAgain() = phone { p, _ ->
        val older = p.connect()
        p.client.onNetworkAvailable()
        runCurrent()
        assertEquals(2, p.dials())
        p.refuseDial()
        advanceTimeBy(30_000)
        assertEquals("The open one stays", older, p.attached())
        val dials = p.dials()
        p.drop(older)
        advanceTimeBy(20_000)
        assertTrue("Dialled again", p.dials() > dials)
        p.refuseDial()
        val again = p.dials()
        advanceTimeBy(20_000)
        assertTrue("And again after that one failed", p.dials() > again)
    }

    /** The same, but the open one ends while the second is still on its way. */
    @Test
    fun aSocketThatEndsBesideAGivenUpDialIsDialledAgain() = phone { p, _ ->
        val older = p.connect()
        p.client.onNetworkAvailable()
        runCurrent()
        assertEquals(2, p.dials())
        p.drop(older)
        p.refuseDial()
        advanceTimeBy(20_000)
        assertTrue("Dialled again", p.dials() > 2)
    }

    /** The older socket ends first, and the supervisor never heard of the one that is on its way. */
    @Test
    fun aSocketOfReconnectStartsOverWhenTheOlderOneEndedFirst() = phone { p, bridge ->
        val older = p.connect()
        bridge.answers = false
        p.leaveFor(20_000)
        p.reconnect()
        p.drop(older)
        bridge.answers = true
        val second = p.connect()
        advanceTimeBy(30_000)
        assertFalse(p.isClosed(second))
        assertEquals(second, p.attached())
        assertEquals(2, p.dials())
    }

    /** The check of the older socket must not end the socket that took its place. */
    @Test
    fun aSocketOfReconnectOutlivesTheCheckOfTheOlderOne() = phone { p, bridge ->
        val older = p.connect()
        bridge.answers = false
        p.leaveFor(20_000)
        advanceTimeBy(500)
        p.reconnect()
        assertEquals(2, p.dials())
        bridge.answers = true
        val second = p.connect()
        assertTrue(p.isClosed(older))
        repeat(30) {
            advanceTimeBy(1_000)
            assertFalse("Closed after ${it + 1} s", p.isClosed(second))
            assertEquals("Slow after ${it + 1} s", false, p.health()?.showSlowNotice)
        }
        assertEquals(second, p.attached())
        assertEquals("No third", 2, p.dials())
    }

    private fun rustPhone(body: suspend TestScope.(Beta34Phone, PingBridge) -> Unit) {
        assumeTrue("Needs the bindings of the host library", DirectLinkHealthUniFfi.IS_DIRECT_COMPILED)
        phone(body)
    }

    @Test
    fun rustWithdrawsASecondSocketWhoseLateOpenIsRefused() = rustPhone { p, bridge ->
        val older = p.connect()
        bridge.answers = false
        p.client.onNetworkAvailable()
        advanceTimeBy(600)
        val second = p.lastDial()
        p.client.onNetworkAvailable()
        runCurrent()
        assertEquals("One dial over the network of now", 3, p.dials())
        assertTrue(p.isClosed(second))
        p.opens(second)
        assertEquals(older, p.attached())
        val third = p.lastDial()
        bridge.pong(older, bridge.pings.size)
        p.opens(third)
        assertEquals("The older one answered", older, p.attached())
        assertTrue(p.isClosed(third) && !p.isClosed(older))
    }

    @Test
    fun rustRestartsAFirstDialOfTheNetworkBefore() = rustPhone { p, _ ->
        val first = p.lastDial()
        advanceTimeBy(100)
        p.client.onNetworkAvailable()
        runCurrent()
        assertEquals("Half a second belongs to it", 1, p.dials())
        advanceTimeBy(600)
        assertTrue(p.dials() == 2 && p.isClosed(first))
        p.opens(first)
        assertEquals(null, p.attached())
        val second = p.connect()
        advanceTimeBy(30_000)
        assertEquals(second, p.attached())
        assertEquals("The slot was handed over", 2, p.dials())
    }

    @Test
    fun rustLetsAFirstDialEndInTheBackground() = rustPhone { p, _ ->
        p.client.didEnterBackground()
        advanceTimeBy(1_000)
        p.opens(p.lastDial())
        assertEquals(p.lastDial(), p.attached())
    }

    /** On a slow link Rust gives the silent socket up before the second one is open. The second one is still wanted. */
    @Test
    fun rustTakesASecondSocketThatOpensAfterTheOlderOneWasGivenUp() = rustPhone { p, bridge ->
        val older = p.connect()
        p.reconnect()
        advanceTimeBy(8_100)
        assertTrue("The first try stalled, so the next one gets longer", p.dials() == 2 && p.isClosed(p.lastDial()))
        bridge.answers = false
        p.leaveFor(20_000)
        advanceTimeBy(15_000)
        assertEquals(3, p.dials())
        assertFalse("Given up", p.client.runtime.reconnect.supervisorState(Beta34Phone.HUB) is SupervisorHostState.Connected)
        assertEquals("But it waits for the second one", older, p.attached())
        p.client.runtime.run { reconnect.legs.await(Beta34Phone.HUB, "stale"); linkHealth.dialSecond(Beta34Phone.HUB, "stale") }
        assertFalse("Not the dial Rust waits for", p.client.runtime.reconnect.legs[Beta34Phone.HUB]?.id == "stale")
        bridge.answers = true
        val second = p.lastDial()
        p.opens(second)
        assertEquals(second, p.attached())
        assertTrue(p.isClosed(older) && !p.isClosed(second))
        assertTrue("Rust counts on it", p.client.runtime.reconnect.supervisorState(Beta34Phone.HUB) is SupervisorHostState.Connected)
        advanceTimeBy(30_000)
        assertEquals(second, p.attached())
        assertEquals("No further dial", 3, p.dials())
    }

    @Test
    fun rustActionsForAnotherComputerAreNotLost() = rustSupervisor().use { sup ->
        sup.syncCatalog(listOf(ENV, OTHER).map { SupervisorHostSpec(it, it, isHub = it == ENV, enabled = true, isDirectLan = false) }, ENV)
        sup.requestConnect(OTHER, START)
        sup.onSocketConnected(OTHER, START)
        assertTrue(sup.dials(START))
        sup.link!!.onNetworkPathChange(START + 1_000)
        sup.onSocketClosed(OTHER, 1006, "network_error", START + 1_100)
        val actions = sup.tick(START + 1_200).filter { ENV in "$it" }
        assertTrue("$actions", actions.any { it is SupervisorAction.CloseSocket } && actions.any { it is SupervisorAction.DialSocket })
    }

    private companion object {
        const val ENV = "env-joined"
        const val OTHER = "env-other"
        const val START = 100_000L
    }
}
