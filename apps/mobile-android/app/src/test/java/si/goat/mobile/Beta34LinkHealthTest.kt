package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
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
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.DirectLinkHealthUniFfi
import si.goat.mobile.core.transport.LinkHealth
import si.goat.mobile.core.transport.LinkPhase
import si.goat.mobile.core.transport.LinkProgress
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.LocalLinkHealth
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.transport.SocketLinkHealth
import si.goat.mobile.core.transport.SupervisorAction
import si.goat.mobile.core.transport.SupervisorEvictionKind
import si.goat.mobile.core.transport.SupervisorFleetBinding
import si.goat.mobile.core.transport.SupervisorFleetConfig
import si.goat.mobile.core.transport.SupervisorHostState
import si.goat.mobile.core.transport.SupervisorLinkBinding
import si.goat.mobile.core.transport.createFallbackSupervisorBinding

/** Android .34: what the supervisor hears about each connection, and when a connection may be called slow. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], instrumentedPackages = ["si.goat.mobile.beta34link"])
class Beta34LinkHealthTest {
    @Before fun setUp() = Dispatchers.setMain(UnconfinedTestDispatcher())
    @After fun tearDown() = Dispatchers.resetMain()

    private fun phone(bridge: FakeNativeClientBridge = FakeNativeClientBridge(), body: suspend TestScope.(Beta34Phone) -> Unit) =
        runTest(UnconfinedTestDispatcher()) {
            val phone = Beta34Phone(this, bridge)
            runCurrent()
            try {
                body(phone)
            } finally {
                phone.client.didEnterBackground()
            }
        }

    // ---- When a connection is slow ----

    private class Rules(var isUp: Boolean = true) {
        val link = LocalLinkHealth({ isUp }, { if (isUp) listOf(ENV) else emptyList() }, { true }, { SupervisorHostState.Disconnected })
        fun at(nowMs: Long): LinkHealth = link.linkHealth(ENV, nowMs)
    }

    @Test
    fun aQuestionAndAListOnTheirWaySayNothing() {
        val rules = Rules()
        rules.link.setHostSyncing(ENV, true, 0)
        assertEquals(LinkPhase.SYNCING, rules.at(60_000).phase)
        assertFalse("However long the list takes", rules.at(60_000).showSlowNotice)
        rules.link.noteAsked(ENV, 60_000)
        assertEquals(LinkPhase.PROBING, rules.at(63_900).phase)
        assertFalse(rules.at(63_900).showSlowNotice)
        rules.link.onKeepalivePong(ENV, "s", 64_000)
        rules.link.setHostSyncing(ENV, false, 64_000)
        assertEquals(LinkPhase.CONNECTED, rules.at(90_000).phase)
    }

    @Test
    fun bytesThatArriveOrLeaveAreNoSlowConnection() {
        val rules = Rules()
        rules.link.noteAsked(ENV, 0)
        rules.link.onInboundProgress(ENV, "s", idleMs = 200, uplinkBusy = false, nowMs = 20_000)
        assertEquals(LinkPhase.PROBING, rules.at(20_000).phase)
        rules.link.onInboundProgress(ENV, "s", idleMs = 20_000, uplinkBusy = true, nowMs = 40_000)
        assertFalse(rules.at(40_000).showSlowNotice)
        rules.link.onInboundProgress(ENV, "s", idleMs = 20_000, uplinkBusy = false, nowMs = 40_000)
        assertEquals(LinkPhase.DEGRADED, rules.at(40_000).phase)
        assertTrue(rules.at(40_000).showSlowNotice)
    }

    @Test
    fun aLostConnectionIsSlowAfterThreeSeconds() {
        val rules = Rules(isUp = false)
        rules.link.noteLost(ENV, 0)
        assertEquals(LinkPhase.RECONNECTING, rules.at(2_999).phase)
        assertFalse(rules.at(2_999).showSlowNotice)
        assertTrue(rules.at(3_000).showSlowNotice)
        rules.link.setForegroundKeepaliveEnabled(false, 5_000)
        assertEquals(LinkPhase.SUSPENDED, rules.at(90_000).phase)
        rules.link.setForegroundKeepaliveEnabled(true, 90_000)
        assertFalse("Time in the background does not count", rules.at(92_000).showSlowNotice)
    }

    @Test
    fun theNoticeFollowsTheConnection() = phone { p ->
        val seen = mutableListOf<Boolean>()
        val watch = launch { p.client.runtime.linkHealth.observeSlowNotice(Beta34Phone.HUB).toList(seen) }
        val socket = p.connect()
        p.client.observeThread("${Beta34Phone.HUB}::thr-slow")
        advanceTimeBy(20_000)
        assertEquals("A page that takes long over a connection that answers", listOf(false), seen)
        p.drop(socket)
        advanceTimeBy(2_900)
        assertEquals(listOf(false), seen)
        advanceTimeBy(300)
        assertEquals(listOf(false, true), seen)
        p.connect()
        assertEquals(listOf(false, true, false), seen)
        watch.cancel()
    }

    // ---- What the supervisor hears ----

    /** The stand-in supervisor with link rules that write down what they hear. */
    private class Recorder(private val inner: SupervisorFleetBinding = createFallbackSupervisorBinding(SupervisorFleetConfig(rngSeed = 1L))) :
        SupervisorFleetBinding by inner, SupervisorLinkBinding {
        val heard = mutableListOf<String>()
        var next: List<SupervisorAction> = emptyList()
        var onReturn: List<SupervisorAction> = emptyList()
        var onOpened: List<SupervisorAction> = emptyList()
        var deadlineMs: Long? = null
        var blockedUntilMs: Long? = null
        override val link: SupervisorLinkBinding get() = this
        override val ownsKeepaliveDeadline = true
        override fun tick(nowMs: Long): List<SupervisorAction> { heard += "tick"; return inner.tick(nowMs) + next.also { next = emptyList() } }
        override fun setForeground(active: Boolean, nowMs: Long) = inner.setForeground(active, nowMs) + if (active) onReturn else emptyList()
        override fun onSocketConnected(environmentId: String, nowMs: Long) = inner.onSocketConnected(environmentId, nowMs) + onOpened
        override fun setForegroundKeepaliveEnabled(enabled: Boolean, nowMs: Long) { heard += "keepalive $enabled" }
        override fun setParallelReplacementEnabled(enabled: Boolean, nowMs: Long) { heard += "parallel $enabled" }
        override fun onForegroundWake(nowMs: Long) { heard += "wake" }
        override fun onNetworkPathChange(nowMs: Long) { heard += "path" }
        override fun onInboundProgress(environmentId: String, socketId: String, idleMs: Long, uplinkBusy: Boolean, nowMs: Long) {
            heard += "progress $idleMs $uplinkBusy"
        }
        override fun onKeepalivePong(environmentId: String, socketId: String, nowMs: Long) { heard += "pong" }
        override fun setHostSyncing(environmentId: String, syncing: Boolean, nowMs: Long) { heard += "syncing $syncing" }
        override fun linkHealth(environmentId: String, nowMs: Long) = LinkHealth(environmentId, LinkPhase.CONNECTED, dialBlockedUntilMs = blockedUntilMs)
        override fun nextDeadlineMs(nowMs: Long): Long? = deadlineMs?.takeIf { it > nowMs }
        override fun onReplacementClosed(environmentId: String, socketId: String, closeCode: Int?, reason: String, nowMs: Long) { heard += "closed $socketId" }
    }

    private class Wires(scope: TestScope, val recorder: Recorder = Recorder()) {
        var isUp = false
        val seconds = mutableListOf<Pair<String, String?>>()
        var evictions = 0
        private val host = PersistedPairedHost(ENV, "Mac", "node", "key", "dev", listOf("wss://relay.example"), emptyList(), ConnectionRouteKind.PEN_RELAY)
        val reconnect = LiveGoatCoreClientReconnect(
            scope = scope.backgroundScope, hostLookup = { host }, allHostsProvider = { listOf(host) }, isConnected = { isUp }, hasPendingSocket = { false },
            reconnectHost = {}, clockMs = { scope.testScheduler.currentTime }, supervisorOverride = recorder,
            linkProgressOf = { LinkProgress(idleMs = 700, uplinkBusy = true) }, onReplacementDue = { id, leg -> seconds += id to leg },
        )

        fun connect() {
            isUp = true
            reconnect.reserveSlotForDial(ENV, isExplicitDemand = true)
            reconnect.onConnected(ENV)
            reconnect.registerKeepaliveMonitor(LiveGoatCoreClientReconnect.SocketMonitor(
                ENV, false, { isUp }, { 0L }, { "question" }, {}, {}, {}, { evictions += 1 }, { false },
            ))
        }
    }

    @Test
    fun everyTickComesAfterTheProgressOfTheSocket() = runTest(UnconfinedTestDispatcher()) {
        val wires = Wires(this)
        assertEquals(listOf("keepalive true", "parallel true"), wires.recorder.heard)
        wires.connect()
        wires.recorder.heard.clear()
        wires.recorder.deadlineMs = 1_500
        wires.reconnect.onNetworkPathChange(0)
        assertEquals(listOf("path", "progress 700 true", "tick"), wires.recorder.heard)
        wires.recorder.heard.clear()
        advanceTimeBy(1_400)
        assertEquals("Nothing before the deadline", emptyList<String>(), wires.recorder.heard)
        advanceTimeBy(200)
        assertEquals("At the deadline", listOf("progress 700 true", "tick"), wires.recorder.heard)
        wires.reconnect.setForeground(false)
        wires.recorder.heard.clear()
        wires.recorder.deadlineMs = 5_000
        advanceTimeBy(60_000)
        assertEquals("No timer in the background", emptyList<String>(), wires.recorder.heard)
    }

    @Test
    fun theSupervisorAsksForASecondSocketAndReplacesOnlyTheOlderOne() = runTest(UnconfinedTestDispatcher()) {
        val wires = Wires(this)
        wires.connect()
        val inUse = (wires.recorder.hostState(ENV) as SupervisorHostState.Connected).socketId
        wires.recorder.next = listOf(SupervisorAction.DialSocket(ENV, "leg-2", 0))
        wires.reconnect.tickSupervisor(10)
        assertEquals(listOf<Pair<String, String?>>(ENV to "leg-2"), wires.seconds)
        wires.recorder.next = listOf(SupervisorAction.CloseSocket(ENV, "older-leg", SupervisorEvictionKind.REPLACED))
        wires.reconnect.tickSupervisor(20)
        assertEquals("It counts on another socket already", 0, wires.evictions)
        wires.recorder.next = listOf(SupervisorAction.CloseSocket(ENV, inUse, SupervisorEvictionKind.IDLE))
        wires.reconnect.tickSupervisor(30)
        assertEquals(1, wires.evictions)
    }

    /** An answer from a notification opened it. The supervisor hears of it now, and may give its slot to it. */
    @Test
    fun aConnectionFromTheBackgroundIsNotDialledAgainAndEndsTheOneItPushesOut() = runTest(UnconfinedTestDispatcher()) {
        val wires = Wires(this)
        var pushedOut = 0
        wires.reconnect.registerKeepaliveMonitor(LiveGoatCoreClientReconnect.SocketMonitor(
            "other", false, { true }, { 0L }, { "question" }, {}, {}, {}, { pushedOut += 1 }, { false },
        ))
        wires.reconnect.setForeground(false)
        wires.isUp = true
        wires.reconnect.onConnected(ENV)
        wires.recorder.onReturn = listOf(SupervisorAction.DialSocket(ENV, "leg-2", 0))
        wires.recorder.onOpened = listOf(SupervisorAction.CloseSocket("other", "other-leg", SupervisorEvictionKind.IDLE))
        wires.reconnect.setForeground(true)
        assertEquals("No second dial", emptyList<Pair<String, String?>>(), wires.seconds)
        assertEquals("The other one ends", 1, pushedOut)
    }

    @Test
    fun noDialWhileTheRelayRefuses() = runTest(UnconfinedTestDispatcher()) {
        val wires = Wires(this)
        wires.recorder.blockedUntilMs = 60_000
        assertFalse(wires.reconnect.reserveSlotForDial(ENV, isExplicitDemand = true, nowMs = 59_999).permitted)
        assertFalse(wires.reconnect.mayDialSecond(ENV, 59_999))
        assertTrue(wires.reconnect.reserveSlotForDial(ENV, isExplicitDemand = true, nowMs = 60_000).permitted)
        assertTrue(wires.reconnect.mayDialSecond(ENV, 60_000))
    }

    @Test
    fun aThreadAndABotThatLoadCountAsSyncing() = phone { p ->
        p.connect()
        val answer = kotlinx.coroutines.CompletableDeferred<Unit>()
        fun phase() = p.client.runtime.linkHealth.health(Beta34Phone.HUB)?.phase
        val one = async { p.client.runtime.fastRecovery.watching(Beta34Phone.HUB, { true }) { answer.await() } }
        val two = async { p.client.runtime.fastRecovery.watching(Beta34Phone.HUB, { true }) { } }
        two.await()
        assertEquals("One of them still loads", LinkPhase.SYNCING, phase())
        answer.complete(Unit)
        one.await()
        assertEquals(LinkPhase.CONNECTED, phase())
    }

    // ---- client-ping/1 ----

    private class PingBridge : FakeNativeClientBridge() {
        val pings = mutableListOf<String>()
        val offers = mutableListOf<Boolean>()
        var isGranted = true
        var idleMs: Long? = null
        override fun offerTransportCapabilitiesWithPing(
            socketId: String, reqId: String, includeZstd: Boolean, includeSchemaBinary: Boolean, includeTerminalBinary: Boolean, includeClientPing: Boolean,
        ): Boolean { offers += includeClientPing; return true }
        override fun isClientPingGranted(socketId: String) = isGranted
        override fun sendClientPing(socketId: String): Long { pings += socketId; return pings.size.toLong() }
        override fun socketLinkHealth(socketId: String) = idleMs?.let { SocketLinkHealth(socketId, it, uplinkBusy = false) }
    }

    @Test
    fun aComputerThatKnowsPingsIsAskedWithThem() {
        val bridge = PingBridge()
        phone(bridge) { p ->
            val socket = p.connect()
            assertEquals("The first offer names it", listOf(true), bridge.offers)
            p.client.runtime.fastRecovery.probeNow(Beta34Phone.HUB)
            assertEquals(listOf(socket), bridge.pings)
            assertTrue("No subscription for it", bridge.sentRawTextFrames.none { "link-check-" in it.second })
            p.frame("""{"type":"client_pong","id":1,"clientTsMs":1,"hostTsMs":2}""")
            advanceTimeBy(5_000)
            assertFalse(p.isClosed(socket))
        }
    }

    @Test
    fun thePongOfAnOlderPingEndsNoQuestion() {
        val bridge = PingBridge()
        phone(bridge) { p ->
            val socket = p.connect()
            p.client.runtime.fastRecovery.probeNow(Beta34Phone.HUB)
            p.frame("""{"type":"client_pong","id":1,"clientTsMs":1,"hostTsMs":2}""")
            advanceTimeBy(200)
            p.client.runtime.fastRecovery.probeNow(Beta34Phone.HUB)
            assertEquals(2, bridge.pings.size)
            p.frame("""{"type":"client_pong","id":1,"clientTsMs":1,"hostTsMs":2}""")
            p.assertStillAsked()
            advanceTimeBy(3_300)
            assertTrue(p.isClosed(socket))
        }
    }

    private fun FakeNativeClientBridge.pong(p: Beta34Phone, id: Int) = p.frame("""{"type":"client_pong","id":$id,"clientTsMs":1,"hostTsMs":2}""")
    private fun Beta34Phone.phase() = client.runtime.linkHealth.health(Beta34Phone.HUB)?.phase
    /** Rust shows only the questions it asked for itself. Those are in [Beta34JoinedLinkTest]. */
    private fun Beta34Phone.assertStillAsked() {
        if (!DirectLinkHealthUniFfi.IS_DIRECT_COMPILED) assertEquals(LinkPhase.PROBING, phase())
    }

    @Test
    fun aPongFromBeforeThePauseProvesNothingAfterIt() {
        val bridge = PingBridge()
        phone(bridge) { p ->
            val older = p.connect()
            p.client.runtime.fastRecovery.probeNow(Beta34Phone.HUB)
            p.leaveFor(20_000)
            assertTrue("Asked again after the pause", bridge.pings.size > 1)
            bridge.pong(p, 1)
            assertEquals(LinkPhase.PROBING, p.phase())
            advanceTimeBy(1_100)
            assertEquals("Still in doubt, so a second socket is dialled", 2, p.dials())
            bridge.pong(p, bridge.pings.size)
            assertEquals(LinkPhase.CONNECTED, p.phase())
            assertFalse(p.isClosed(older))
        }
    }

    @Test
    fun onlyThePongOfTheLastPingReachesTheSupervisor() {
        val bridge = PingBridge()
        phone(bridge) { p ->
            p.connect()
            val recovery = p.client.runtime.fastRecovery
            recovery.probeNow(Beta34Phone.HUB)
            requireNotNull(recovery.askQuietly(p.client.runtime.attachedSockets.getValue(Beta34Phone.HUB)))
            assertEquals(2, bridge.pings.size)
            bridge.pong(p, 1)
            p.assertStillAsked()
            bridge.pong(p, 3)
            assertEquals("A later one covers it", LinkPhase.CONNECTED, p.phase())
        }
    }

    /** One large frame at 30 KB/s: no frame arrives for a minute, and its bytes do all the time. */
    @Test
    fun aLargeFrameOnItsWayKeepsTheSocket() {
        val bridge = PingBridge()
        phone(bridge) { p ->
            val socket = p.connect()
            bridge.idleMs = 100
            p.client.runtime.fastRecovery.probeNow(Beta34Phone.HUB)
            advanceTimeBy(60_000)
            assertFalse(p.isClosed(socket))
            assertEquals(false, p.client.runtime.linkHealth.health(Beta34Phone.HUB)?.showSlowNotice)
            bridge.idleMs = 60_000
            advanceTimeBy(8_000)
            assertTrue(p.isClosed(socket))
        }
    }

    /** The computer agrees some time after the socket is open, so every question looks again. */
    @Test
    fun aGrantThatComesLateCountsFromTheNextQuestionOn() {
        val bridge = PingBridge().apply { isGranted = false }
        phone(bridge) { p ->
            p.connect()
            val recovery = p.client.runtime.fastRecovery
            recovery.probeNow(Beta34Phone.HUB)
            advanceTimeBy(200)
            assertTrue(bridge.pings.isEmpty())
            bridge.isGranted = true
            recovery.probeNow(Beta34Phone.HUB)
            assertEquals(1, bridge.pings.size)
        }
    }

    @Test
    fun aComputerWithoutPingsAnswersASubscription() {
        val bridge = PingBridge().apply { isGranted = false }
        phone(bridge) { p ->
            p.connect()
            p.client.runtime.fastRecovery.probeNow(Beta34Phone.HUB)
            assertTrue(bridge.pings.isEmpty())
            assertTrue(bridge.sentRawTextFrames.any { "link-check-" in it.second })
            assertNull("Answered", p.client.runtime.linkHealth.health(Beta34Phone.HUB)?.takeIf { it.phase != LinkPhase.CONNECTED })
        }
    }

    private companion object {
        const val ENV = "env-one"
    }
}
