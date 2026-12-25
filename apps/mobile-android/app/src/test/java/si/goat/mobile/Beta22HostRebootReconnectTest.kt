package si.goat.mobile

import si.goat.mobile.testsupport.InMemorySecretStore as MemoryStore
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeClientFfiSession
import si.goat.mobile.core.ffi.PenOpenSocketRequest
import si.goat.mobile.core.ffi.RustManagedSocketInfo
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveHostRpcSessionCoordinator
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PairingHostPersistence
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.SupervisorHostState
import si.goat.mobile.features.devtools.CoreValueResult
import java.lang.reflect.Proxy
import java.util.concurrent.ConcurrentHashMap

/**
 * A machine that reboots or updates GOAT comes back on the phone by itself, and a pull to refresh always
 * redials: no path may need the app to be killed. Covers the paired machine itself and a machine reached
 * through another one (relayed).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta22HostRebootReconnectTest {

    /** The native client keeps its own "revoked" mark after any 4401 and refuses to attach later sockets. */
    private class LatchingBridge(val fake: FakeNativeClientBridge) : NativeClientBridge by fake {
        val latched: MutableSet<String> = ConcurrentHashMap.newKeySet()
        val dialsWhileLatched = mutableListOf<String>()
        override fun clearHostRevocation(environmentId: String): Boolean = latched.remove(environmentId)
        override fun openManagedSocket(environmentId: String, options: PenOpenSocketRequest, nowMs: Long) {
            if (environmentId in latched) dialsWhileLatched += options.socketId
            fake.openManagedSocket(environmentId, options, nowMs)
        }
    }

    private fun pairedStore(ids: List<String>) = MemoryStore().apply {
        putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray(ids.map { id ->
                JSONObject().put("environmentId", id).put("label", "Host " + id).put("nodeId", "node-" + id)
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                    .put("deviceId", "dev-" + id).put("relays", JSONArray().put("wss://relay.example.test"))
                    .put("direct", JSONArray())
            }).toString(),
        )
    }

    private inner class Phone(val scope: TestScope, ids: List<String>, latching: Boolean = false) {
        val bridge = FakeNativeClientBridge()
        val latch = LatchingBridge(bridge)
        private var revision = 0L
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = if (latching) latch else bridge,
            secretStore = pairedStore(ids),
            ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler),
            clockMs = { START_MS + scope.testScheduler.currentTime },
        )

        fun dials(id: String = HUB) = bridge.openedManagedSockets.count { it.first == id }
        fun lastSocket(id: String = HUB) = bridge.openedManagedSockets.last { it.first == id }.second.socketId
        fun subscriptionsOn(socketId: String) = bridge.sentSubscriptions.filter { it.socketId == socketId }
        fun isOnline(id: String = HUB) = client.workspace.value.hosts.single { it.id == id }.isOnline

        private fun state(id: String, socketId: String, connected: Boolean, code: Int? = null) {
            revision += 1L
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = id, socketId = socketId,
                    connected = connected, attachmentEpoch = if (connected) revision else 0L, closeCode = code, revision = revision,
                ),
            )
            scope.runCurrent()
        }

        fun connect(id: String = HUB): String = lastSocket(id).also { state(id, it, connected = true) }

        /** What a computer says first on every connection. The phone asks for cards after it. */
        fun hello() = frame(JSONObject().put("type", "phone_hello").put("environmentId", HUB).put("hello", JSONObject().put("capabilities", JSONArray())))

        /** The close as the app sees it: the detail callback first, then the socket state change. */
        fun close(id: String, socketId: String, code: Int, refusal: String? = null) {
            bridge.emitCloseDetail(id, socketId, code, "", refusal)
            state(id, socketId, connected = false, code = code)
        }

        fun frame(json: JSONObject, id: String = HUB, socketId: String = lastSocket(id)) {
            bridge.emitInboundFrame(id, socketId, json.toString())
            scope.runCurrent()
        }

        /** Answers every open status question on the socket, like a live host does. */
        fun answerStatusQuestions(socketId: String, id: String = HUB) {
            bridge.sentRawTextFrames.filter { it.first == socketId }.map { JSONObject(it.second) }
                .filter { it.optString("type") == LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS }
                .forEach { frame(JSONObject().put("type", "host_status").put("subId", it.getString("subId")), id, socketId) }
        }

        fun pull(): Deferred<CoreActionResult> =
            scope.async { client.refreshWorkspace() }.also { scope.runCurrent() }

        fun fleet(state: String) = frame(
            JSONObject().put("type", "fleet_summary").put("subId", "fleet").put("seq", ++revision).put(
                "machines",
                JSONArray().put(
                    JSONObject().put("machine", JSONObject().put("nodeId", PEER).put("name", "Peer")).put("state", state),
                ),
            ),
        )

        /** Opens the relayed thread on screen and returns the id of its subscription. */
        fun openPeerThread(): String {
            fleet("online")
            // Beta .24 subscribes once the first page is there.
            bridge.rpcResponder = { request ->
                if (request.method != "read_page") true to "{}"
                else true to """{"hasMore":false,"lines":[{"seq":1,"type":"item.completed","item":{"id":"m-1","type":"assistant_message","text":"Hi"}}]}"""
            }
            scope.backgroundScope.launch(UnconfinedTestDispatcher(scope.testScheduler)) {
                client.observeThread(PEER_THREAD).collect()
            }
            scope.runCurrent()
            assertEquals(1, peerSubscriptions().size)
            bridge.rpcResponder = null
            return client.runtime.threadSubIdsByScopedId.getValue(PEER_THREAD).second
        }

        fun peerSubscriptions() = bridge.sentSubscriptions.filter {
            it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD && JSONObject(it.paramsJson!!).getString("threadId") == "thr-1"
        }

        fun peerThreadFailed(subId: String, code: String = "remote_unreachable") = frame(
            JSONObject().put("type", "error").put("subId", subId).put("code", code).put("message", "Peer is offline or unreachable"),
        )

        suspend fun stop() = client.workspace.value.hosts.forEach { client.disconnectHost(it.id) }
    }

    private fun phoneTest(ids: List<String> = listOf(HUB), latching: Boolean = false, body: suspend TestScope.(Phone) -> Unit) = runTest {
        val phone = Phone(this, ids, latching)
        runCurrent()
        try {
            body(phone)
        } finally {
            phone.stop()
        }
    }

    // ---- GOAT on the machine quits, updates or restarts (Pen closes with 4401) ----

    @Test
    fun aSessionEndedByAGoatUpdateIsRedialedAndSubscribesAgain() = phoneTest { phone ->
        val old = phone.connect()
        phone.client.observeThread(HUB + "::local-1")
        phone.close(HUB, old, 4401)
        assertFalse("an unexplained 4401 is a restart, never a removed phone",
            phone.client.workspace.value.connectionState is CoreConnectionState.AuthExpired)
        assertFalse(phone.client.workspace.value.hosts.single().authExpired)

        advanceTimeBy(3_500L)
        runCurrent()
        assertEquals("the phone redials by itself", 2, phone.dials())

        val fresh = phone.connect()
        assertTrue(phone.isOnline())
        phone.hello()
        assertTrue("the new session must carry the card list",
            phone.subscriptionsOn(fresh).any { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS })
        phone.bridge.rpcResponder = { true to "{}" }
        val answer = phone.client.runtime.performCanonicalRpc(HUB, "list_files", JSONObject(), null)
        assertTrue("requests work again after the restart: " + answer, answer is CoreValueResult.Success)
    }

    @Test
    fun aMachineThatIsStillStartingIsAskedEveryFiveSecondsUntilItIsBack() = phoneTest { phone ->
        phone.close(HUB, phone.connect(), 4401)
        advanceTimeBy(3_500L)
        repeat(20) { round ->
            val before = phone.dials()
            phone.close(HUB, phone.lastSocket(), 4401, "unregistered")
            assertFalse(phone.client.workspace.value.hosts.single().authExpired)
            advanceTimeBy(5_500L)
            runCurrent()
            assertEquals("recheck " + round, before + 1, phone.dials())
        }
        phone.connect()
        assertTrue(phone.isOnline())
    }

    @Test
    fun onlyAnUnlistedAnswerStopsTheRedials() = phoneTest { phone ->
        phone.close(HUB, phone.lastSocket(), 4401, "unlisted")
        assertTrue(phone.client.workspace.value.connectionState is CoreConnectionState.AuthExpired)
        val dials = phone.dials()
        advanceTimeBy(120_000L)
        phone.client.onNetworkAvailable()
        val result = phone.pull()
        advanceTimeBy(20_000L)
        runCurrent()
        assertTrue(result.await() is CoreActionResult.Unavailable)
        assertEquals(dials, phone.dials())
    }

    @Test
    fun aRefusalWithoutAReasonNamesBothCausesAndKeepsAsking() = phoneTest { phone ->
        phone.close(HUB, phone.lastSocket(), 4401)
        val state = phone.client.workspace.value.connectionState
        assertTrue(state.toString(), state is CoreConnectionState.Error && "pair this phone again" in state.message)
        advanceTimeBy(30_500L)
        runCurrent()
        assertEquals(2, phone.dials())
    }

    /** The native client reports the closed socket first and its reason after that; the reason is already on record. */
    @Test
    fun theReasonOnRecordDecidesWhenTheStateChangeComesFirst() {
        for ((reason, revoked) in listOf("unlisted" to true, "unregistered" to false)) runTest {
            val session = Proxy.newProxyInstance(javaClass.classLoader, arrayOf(NativeClientFfiSession::class.java)) { _, method, args ->
                when (method.name) {
                    "managedSocketInfo" -> RustManagedSocketInfo(HUB, args[0] as String, 1L, 0L, false, "", 4401, "", true, reason, null)
                    else -> when (method.returnType) {
                        java.lang.Boolean.TYPE -> false
                        java.lang.Long.TYPE -> 0L
                        java.lang.Integer.TYPE -> 0
                        List::class.java -> emptyList<Any>()
                        else -> null
                    }
                }
            } as NativeClientFfiSession
            val client = LiveGoatCoreClient(
                penChannel = PenChannel.DEV, bridge = UniFFINativeClientBridge.createForTest(session), secretStore = pairedStore(listOf(HUB)),
                ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { START_MS + testScheduler.currentTime },
            )
            try {
                runCurrent()
                client.runtime.pendingSockets[HUB] = "pen-hub-dial"
                client.runtime.handleTerminalSocketClose(HUB, "pen-hub-dial", 0L, 4401, null)
                assertEquals(reason, revoked, client.runtime.reconnect.isRevoked(HUB))
            } finally {
                client.runtime.scope.cancel()
            }
        }
    }

    @Test
    fun theSessionCoordinatorOnlyLatchesAnUnlistedPhone() {
        val coordinator = LiveHostRpcSessionCoordinator()
        for (refusal in listOf(null, "unregistered")) {
            coordinator.attachSocket(HUB, "s1")
            coordinator.registerSubscription("ws:cards:" + HUB, HUB, "s1", null, "subscribe_cards", null, null)
            coordinator.onSocketClosed(HUB, "s1", closeCode = 4401, refusalReason = refusal)
            assertFalse("refusal " + refusal, coordinator.isRevoked(HUB))
            val epoch = coordinator.attachSocket(HUB, "s2")
            assertEquals(1, coordinator.replaySubscriptionsForEnvironment(HUB, "s2", epoch).size)
        }
        // The answer of a refused dial arrives before any socket was attached.
        coordinator.onSocketClosed(HUB, "s2", closeCode = 1006)
        coordinator.onSocketClosed(HUB, "s3", closeCode = 4401, refusalReason = "unlisted")
        assertTrue(coordinator.isRevoked(HUB))
    }

    @Test
    fun everyRedialClearsTheNativeRevocationMark() = phoneTest(latching = true) { phone ->
        val old = phone.connect()
        phone.latch.latched += HUB
        phone.close(HUB, old, 4401)
        advanceTimeBy(3_500L)
        runCurrent()
        assertEquals(2, phone.dials())
        assertEquals("a redial while the native mark is set can never attach", emptyList<String>(), phone.latch.dialsWhileLatched)
    }

    // ---- Pull to refresh ----

    @Test
    fun pullingOnADeadLinkClosesItAndDialsAFreshOne() = phoneTest { phone ->
        phone.bridge.answersLinkQuestions = false
        val dead = phone.connect()
        val result = phone.pull()
        advanceTimeBy(5_500L)
        runCurrent()
        assertTrue("the silent socket is closed", phone.bridge.closedSocketIds.any { it.first == dead })
        assertEquals("and replaced", 2, phone.dials())
        val fresh = phone.connect()
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(CoreActionResult.Accepted, result.await())
        phone.hello()
        assertTrue(phone.subscriptionsOn(fresh).any { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS })
    }

    @Test
    fun pullingWhileTheMachineIsStillDownEndsInTimeAndKeepsRetrying() = phoneTest { phone ->
        phone.bridge.answersLinkQuestions = false
        phone.connect()
        val started = testScheduler.currentTime
        val result = phone.pull().await()
        assertTrue(result.toString(), result is CoreActionResult.Unavailable)
        assertTrue(testScheduler.currentTime - started <= 10_500L)
        phone.close(HUB, phone.lastSocket(), 1006)
        val dials = phone.dials()
        advanceTimeBy(5_000L)
        runCurrent()
        assertTrue("retries go on after the pull gave up", phone.dials() > dials)
    }

    @Test
    fun pullingKeepsALinkThatAnswers() = phoneTest { phone ->
        val live = phone.connect()
        phone.hello()
        val cards = phone.subscriptionsOn(live).count { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS }
        val result = phone.pull()
        phone.answerStatusQuestions(live)
        assertEquals(CoreActionResult.Accepted, result.await())
        assertEquals("no redial of a healthy link", 1, phone.dials())
        assertFalse(phone.bridge.closedSocketIds.any { it.first == live })
        assertEquals("the list is asked for again", cards + 1,
            phone.subscriptionsOn(live).count { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS })
    }

    @Test
    fun framesThatWereAlreadyOnTheWayDoNotProveALiveLink() = phoneTest { phone ->
        phone.bridge.answersLinkQuestions = false
        val dead = phone.connect()
        phone.pull()
        advanceTimeBy(1_000L)
        phone.frame(JSONObject().put("type", "usage").put("subId", "old"), socketId = dead)
        advanceTimeBy(4_500L)
        runCurrent()
        assertTrue(phone.bridge.closedSocketIds.any { it.first == dead })
    }

    private fun TestScope.tripCircuit(phone: Phone) {
        repeat(5) {
            phone.close(HUB, phone.lastSocket(), 1006)
            if (it < 4) { advanceTimeBy(30_500L); runCurrent() }
        }
        assertTrue(phone.client.runtime.reconnect.supervisorState(HUB) is SupervisorHostState.CircuitOpen)
    }

    @Test
    fun pullingSkipsTheRetryPauseAfterManyFailedDials() = phoneTest { phone ->
        tripCircuit(phone)
        val dials = phone.dials()
        val result = phone.pull()
        assertEquals("the pull dials at once", dials + 1, phone.dials())
        phone.connect()
        advanceTimeBy(200L)
        assertEquals(CoreActionResult.Accepted, result.await())
    }

    @Test
    fun openingTheAppSkipsTheRetryPauseToo() = phoneTest { phone ->
        tripCircuit(phone)
        phone.client.didEnterBackground()
        val dials = phone.dials()
        phone.client.didBecomeActive()
        runCurrent()
        assertEquals(dials + 1, phone.dials())
    }

    @Test
    fun pullingRespectsTheRelayLimit() = phoneTest { phone ->
        phone.close(HUB, phone.connect(), 4430, "ERR_PEN_OVER_CAP")
        val dials = phone.dials()
        val result = phone.pull().await()
        assertTrue(result is CoreActionResult.Unavailable)
        assertEquals("the relay asked for 60 seconds", dials, phone.dials())
    }

    @Test
    fun pullingDoesNotRestartADialThatJustBegan() = phoneTest { phone ->
        val dialing = phone.lastSocket()
        val result = phone.pull()
        assertEquals(1, phone.dials())
        assertFalse(phone.bridge.closedSocketIds.any { it.first == dialing })
        phone.connect()
        advanceTimeBy(200L)
        assertEquals(CoreActionResult.Accepted, result.await())
    }

    @Test
    fun pullingReplacesADialThatHangs() = phoneTest { phone ->
        val hung = phone.lastSocket()
        advanceTimeBy(6_000L) // After eight seconds it is replaced without a pull.
        phone.pull()
        assertTrue(phone.bridge.closedSocketIds.any { it.first == hung })
        assertEquals(2, phone.dials())
    }

    @Test
    fun pullingRedialsTheSelectedMachineAfterALongOutageWithTwoMachines() = phoneTest(listOf(HUB, OTHER)) { phone ->
        phone.connect(OTHER)
        phone.close(HUB, phone.connect(HUB), 1006)
        repeat(4) { advanceTimeBy(30_500L); runCurrent(); phone.close(HUB, phone.lastSocket(HUB), 1006) }
        val dials = phone.dials(HUB)
        phone.pull()
        assertEquals(dials + 1, phone.dials(HUB))
    }

    @Test
    fun aMachineThatIsOffDoesNotHoldUpAnApprovalOnTheConnectedOne() = phoneTest(listOf(HUB, OTHER)) { phone ->
        phone.close(HUB, phone.connect(HUB), 1006)
        val other = phone.connect(OTHER)
        val dials = phone.dials(HUB)
        val result = phone.pull()
        phone.answerStatusQuestions(other, OTHER)
        assertEquals(dials + 1, phone.dials(HUB))
        assertTrue(result.isCompleted)
        assertEquals(CoreActionResult.Accepted, result.await())
    }

    // ---- Links that die next to a connected machine ----

    @Test
    fun reconnectingADeadLinkClosesItSoTheNextRetriesAreNotBlocked() = phoneTest { phone ->
        val dead = phone.connect()
        phone.bridge.answersLinkQuestions = false
        phone.client.reconnectActiveHost()
        runCurrent()
        assertFalse("It stays until the new one is open", phone.bridge.closedSocketIds.any { it.first == dead })
        val dials = phone.dials()
        phone.close(HUB, phone.lastSocket(), 1006)
        advanceTimeBy(5_000L)
        runCurrent()
        assertTrue("It gave no answer", phone.bridge.closedSocketIds.any { it.first == dead })
        assertFalse(phone.isOnline())
        assertTrue("a failed reconnect is retried", phone.dials() > dials)
    }

    @Test
    fun aRebootedMachineIsRedialedEvenWhileAnotherOneStillListsItAsOnline() = phoneTest(listOf(HUB, PEER)) { phone ->
        phone.connect(HUB)
        val peer = phone.connect(PEER)
        phone.fleet("online")
        phone.close(PEER, peer, 1006)
        val dials = phone.dials(PEER)
        advanceTimeBy(5_000L)
        runCurrent()
        assertTrue(phone.dials(PEER) > dials)
    }

    @Test
    fun aHungDialIsReplacedWhileAnotherMachineIsConnected() = phoneTest(listOf(HUB, OTHER)) { phone ->
        phone.close(HUB, phone.connect(HUB), 1006)
        advanceTimeBy(1_000L)
        runCurrent()
        val hung = phone.lastSocket(HUB)
        phone.connect(OTHER)
        repeat(20) {
            advanceTimeBy(5_000L)
            runCurrent()
            phone.answerStatusQuestions(phone.lastSocket(OTHER), OTHER)
        }
        assertTrue(phone.bridge.closedSocketIds.any { it.first == hung })
        assertTrue(phone.lastSocket(HUB) != hung)
    }

    // ---- A machine reached through another one reboots ----

    @Test
    fun aRelayedThreadSubscribesAgainAfterItsMachineWasUnreachable() = phoneTest { phone ->
        phone.connect()
        val first = phone.openPeerThread()
        phone.peerThreadFailed(first)
        advanceTimeBy(1_100L)
        runCurrent()
        assertEquals("first retry after 1 s", 2, phone.peerSubscriptions().size)
        phone.peerThreadFailed(phone.client.runtime.threadSubIdsByScopedId.getValue(PEER_THREAD).second)
        advanceTimeBy(1_100L)
        runCurrent()
        assertEquals("the second one waits 2 s", 2, phone.peerSubscriptions().size)
        advanceTimeBy(1_000L)
        runCurrent()
        assertEquals(3, phone.peerSubscriptions().size)
        phone.frame(JSONObject().put("type", "thread_caught_up").put("threadId", "thr-1")
            .put("machine", JSONObject().put("nodeId", PEER).put("name", "Peer"))
            .put("subId", phone.client.runtime.threadSubIdsByScopedId.getValue(PEER_THREAD).second))
        advanceTimeBy(60_000L)
        runCurrent()
        assertEquals("caught up: no more retries", 3, phone.peerSubscriptions().size)
    }

    @Test
    fun aRelayedThreadResumesAtOnceWhenItsMachineIsLinkedAgain() = phoneTest { phone ->
        phone.connect()
        var sub = phone.openPeerThread()
        repeat(5) {
            phone.peerThreadFailed(sub)
            advanceTimeBy(30_500L)
            runCurrent()
            sub = phone.client.runtime.threadSubIdsByScopedId.getValue(PEER_THREAD).second
        }
        phone.peerThreadFailed(sub)
        val before = phone.peerSubscriptions().size
        phone.frame(JSONObject().put("type", "cards_reset").put("subId", "cards").put("reason", "initial").put("epoch", "e2")
            .put("machine", JSONObject().put("nodeId", PEER).put("name", "Peer")))
        assertEquals(before + 1, phone.peerSubscriptions().size)
    }

    @Test
    fun aRelayedThreadResumesWhenTheFleetReportsItsMachineBack() = phoneTest { phone ->
        phone.connect()
        phone.openPeerThread()
        phone.fleet("offline")
        assertEquals(1, phone.peerSubscriptions().size)
        phone.fleet("online")
        assertEquals(2, phone.peerSubscriptions().size)
        phone.fleet("online")
        assertEquals("once per return", 2, phone.peerSubscriptions().size)
    }

    @Test
    fun pullingAsksAgainForARelayedThreadTheHubGaveUpOn() = phoneTest { phone ->
        val live = phone.connect()
        phone.openPeerThread()
        val before = phone.peerSubscriptions().size
        val result = phone.pull()
        phone.answerStatusQuestions(live)
        result.await()
        assertTrue(phone.peerSubscriptions().size > before)
    }

    @Test
    fun otherThreadErrorsAreNotRetried() = phoneTest { phone ->
        phone.connect()
        phone.peerThreadFailed(phone.openPeerThread(), code = "remote_outdated")
        advanceTimeBy(60_000L)
        runCurrent()
        assertEquals(1, phone.peerSubscriptions().size)
    }

    private companion object {
        const val START_MS = 1_766_000_000_000L
        const val HUB = "hub"
        const val OTHER = "other"
        const val PEER = "peer"
        const val PEER_THREAD = "peer::thr-1"
    }

    // ---- Why a machine could not be reached ----

    @Test
    fun settingsLearnsThatTheMachineIsOfflineOrTheRelayIsBusy() = phoneTest { phone ->
        fun cause() = (phone.client.runtime.connectionStateFor(HUB) as SupervisorHostState.Backoff).lastError
        for (code in listOf(4404, 4429)) {
            val dials = phone.dials()
            phone.close(HUB, phone.lastSocket(), code)
            assertEquals("closed $code", cause())
            advanceTimeBy(2_000L)
            runCurrent()
            assertTrue("still retried", phone.dials() > dials)
        }
        phone.close(HUB, phone.lastSocket(), 1006)
        assertEquals("an older cause is not repeated", "transport_closed", cause())
    }

    @Test
    fun theCauseReplacesOnlyWhatTheNativeSupervisorFlattened() {
        val backoff = SupervisorHostState.Backoff(1, 5L, "transport_closed")
        assertEquals(backoff.copy(lastError = "closed 4404"), LiveGoatCoreClientRuntime.withCloseCause(backoff, "closed 4404"))
        val limited = backoff.copy(lastError = "ERR_PEN_OVER_CAP")
        assertEquals(limited, LiveGoatCoreClientRuntime.withCloseCause(limited, "closed 4404"))
    }

    @Test
    fun pairingWhileGoatIsClosedAsksToOpenIt() {
        fun text(message: String) = PairingHostPersistence.sanitizePairingError(IllegalStateException(message), "fallback")
        assertEquals(
            "GOAT is not running on that computer right now. Open it there, then try again.",
            text("ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: the machine is not registered right now (4401)"),
        )
        assertTrue("already used" in text("ERR_PEN_REFUSED: the invite was used (4401)"))
    }
}
