package si.goat.mobile

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.RustTerminalBinaryOutputFrame
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.TerminalT1FfiHooks
import si.goat.mobile.features.devtools.terminal.TerminalKey
import si.goat.mobile.features.devtools.terminal.TerminalSubscriptionRoutes
import si.goat.mobile.features.devtools.terminal.TerminalViewModel
import si.goat.mobile.features.devtools.terminal.hasOpenTerminal
import si.goat.mobile.features.devtools.terminal.remainingAfter
import si.goat.mobile.features.devtools.terminal.terminalRawOutput

/** Beta .25, lane A4: terminals of several computers, live view input, and artifacts. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class Beta25TerminalLiveViewArtifactsTest {

    // ---- D4-NEW-05: every computer has its own t1 ----

    @Test
    fun twoComputersKeepTheirOwnT1() = phoneTest(STUDIO, LAPTOP) { phone ->
        val studio = phone.open(STUDIO)
        val laptop = phone.open(LAPTOP)
        phone.output(STUDIO, STUDIO, "studio one\n")
        phone.output(LAPTOP, LAPTOP, "laptop one\n")
        phone.output(STUDIO, STUDIO, "studio two\n")
        assertEquals(listOf("studio one", "studio two"), studio.lines())
        assertEquals(listOf("laptop one"), laptop.lines())
        assertEquals("studio one\nstudio two\n", studio.emulatorText())
        assertEquals("laptop one\n", laptop.emulatorText())

        studio.sendLiveInput("s")
        laptop.sendLiveInput("l")
        phone.settle()
        assertEquals(listOf("s"), phone.sent(STUDIO, "terminal_input").map { it.getString("data") })
        assertEquals(listOf("l"), phone.sent(LAPTOP, "terminal_input").map { it.getString("data") })

        studio.resizeActiveSession(50, 20)
        phone.settle()
        laptop.resizeActiveSession(70, 30)
        phone.settle()
        assertEquals(listOf(50), phone.sent(STUDIO, "terminal_resize").map { it.getInt("cols") })
        assertEquals(listOf(70), phone.sent(LAPTOP, "terminal_resize").map { it.getInt("cols") })
        assertEquals(50, studio.uiState.value.activeSession?.dimensions?.cols)
        assertEquals(70, laptop.uiState.value.activeSession?.dimensions?.cols)
        assertTrue("only the host's own id goes on the wire", phone.allSent().all { it.optString("terminalId", "t1") == "t1" })

        studio.requestKillActiveSession()
        studio.confirmKillSession()
        phone.settle()
        assertEquals(listOf(STUDIO), phone.bridge.sentRpcs.filter { it.method == "terminal_close" }.map { it.environmentId })
        phone.output(LAPTOP, LAPTOP, "laptop two\n")
        assertEquals("closing one leaves the other", listOf("laptop one", "laptop two"), laptop.lines())
    }

    @Test
    fun aRelayedT1StaysApartFromTheRelaysOwnT1() = phoneTest(STUDIO) { phone ->
        val own = phone.open(STUDIO)
        val mini = phone.open(MINI)
        val tower = phone.open(TOWER)
        // All three come over the connection to the Studio, and only the subscription says whose they are.
        phone.output(STUDIO, STUDIO, "own\n")
        phone.output(STUDIO, MINI, "mini\n")
        phone.output(STUDIO, TOWER, "tower\n")
        assertEquals(listOf("own"), own.lines())
        assertEquals(listOf("mini"), mini.lines())
        assertEquals(listOf("tower"), tower.lines())

        mini.sendLiveInput("m")
        own.sendLiveInput("o")
        phone.settle()
        val inputs = phone.sent(STUDIO, "terminal_input").associate { it.getString("data") to it.optJSONObject("machine")?.getString("nodeId") }
        assertEquals(mapOf("m" to MINI, "o" to null), inputs)

        // Its last frames can arrive after the screen is gone.
        val left = phone.subscription(STUDIO, MINI)
        mini.onCleared()
        phone.frame(STUDIO, JSONObject().put("type", "terminal_output").put("subId", left).put("terminalId", "t1").put("data", "late\n").put("cursor", cursor(99L)))
        assertEquals(listOf("own"), own.lines())
    }

    @Test
    fun aRelayedTerminalIsListedUnderItsOwnComputer() = phoneTest(STUDIO) { phone ->
        phone.open(STUDIO)
        phone.open(MINI)
        phone.status(STUDIO, STUDIO, blocked = false)
        phone.status(STUDIO, MINI, blocked = true)
        val rows = checkNotNull(phone.client.threadsTerminals).value.associate { it.environmentId to it.needsYou }
        assertEquals(mapOf(STUDIO to false, MINI to true), rows)
    }

    @Test
    fun binaryOutputAlsoReachesTheRightComputer() = phoneTest(STUDIO) { phone ->
        val own = phone.open(STUDIO)
        val mini = phone.open(MINI)
        var next: RustTerminalBinaryOutputFrame? = null
        val store = LiveThreadsTerminalsStore(
            phone.client.runtime,
            TerminalT1FfiHooks(isBinaryFrame = { true }, decodeBinaryFrame = { next }),
        )
        fun deliver(computer: String, text: String) {
            next = RustTerminalBinaryOutputFrame(
                subId = phone.subscription(STUDIO, computer), terminalId = "t1", epoch = 7L, position = text.length.toLong(),
                gap = false, reset = false, data = text.toByteArray(),
            )
            assertNotNull(store.handleInboundTerminalBinaryFrame(STUDIO, byteArrayOf(1)))
            phone.settle()
        }
        deliver(STUDIO, "own\n")
        deliver(MINI, "mini\n")
        assertEquals(listOf("own"), own.lines())
        assertEquals(listOf("mini"), mini.lines())
    }

    @Test
    fun aBareIdNeverPicksAComputerByItself() = phoneTest(STUDIO, LAPTOP) { phone ->
        phone.open(STUDIO)
        assertTrue("one t1 is enough to know", phone.client.sendTerminalInput("t1", "a") is CoreValueResult.Success)
        phone.open(LAPTOP)
        assertTrue(phone.client.sendTerminalInput("t1", "b") is CoreValueResult.Failure)
        assertTrue(phone.client.closeTerminalSession("t1") is CoreValueResult.Failure)
        assertEquals(listOf("a"), phone.allSent().filter { it.optString("type") == "terminal_input" }.map { it.getString("data") })
    }

    @Test
    fun framesAroundAReconnectStayWithTheirComputer() {
        val routes = TerminalSubscriptionRoutes()
        val current = mutableMapOf<String, String>()
        routes.currentSubscriptionId = { _, scope -> current[scope] }
        val own = TerminalKey(STUDIO, "t1")
        val mini = TerminalKey(MINI, "t1")
        fun owner(subId: String) = routes.ownerOf(STUDIO, "t1", JSONObject().put("subId", subId))
        fun follow(key: TerminalKey, subId: String) { routes.follow(key, STUDIO); routes.bind(key, subId); current[key.scopeId] = subId }
        follow(own, "s1")
        // The answer that names Mini's subscription is still on its way when its first frame arrives.
        routes.follow(mini, STUDIO)
        assertEquals(mini, owner("s2"))
        routes.bind(mini, "s2")
        // The connection comes back with new ids, and Mini's screen closes before a frame has used its new one.
        current[own.scopeId] = "s3"
        current[mini.scopeId] = "s4"
        routes.release(mini, "s2")
        assertEquals("a late frame is not shown on the Studio's screen", mini, owner("s4"))
        assertEquals(own, owner("s3"))
    }

    // ---- #7062: a subscription resumes where the output on this phone ends ----

    @Test
    fun aNewSubscriptionResumesWhereTheOutputEnds() = phoneTest(STUDIO) { phone ->
        val studio = phone.open(STUDIO)
        assertNull("the first one gets everything", phone.subscriptions().single().cursor)
        phone.output(STUDIO, STUDIO, "one\n")

        studio.reconnectActiveSession()
        phone.settle()
        assertEquals(4L, JSONObject(checkNotNull(phone.subscriptions().last().cursor)).getLong("position"))
        assertEquals(7L, JSONObject(checkNotNull(phone.subscriptions().last().cursor)).getLong("epoch"))
        phone.output(STUDIO, STUDIO, "two\n")
        assertEquals(listOf("one", "two"), studio.lines())

        val before = phone.subscriptions().size
        phone.dropAndReturn(STUDIO)
        assertTrue("the connection sends it again", phone.subscriptions().size > before)
        assertEquals(8L, JSONObject(checkNotNull(phone.subscriptions().last().cursor)).getLong("position"))
        phone.output(STUDIO, STUDIO, "three\n")
        assertEquals(listOf("one", "two", "three"), studio.lines())
        assertEquals("one\ntwo\nthree\n", studio.emulatorText())
    }

    // ---- Beta .26, 2.3: closing exactly the terminal of the row ----

    private fun Phone.closes() = bridge.sentRpcs.filter { it.method == "terminal_close" }
    private fun Phone.rows() = checkNotNull(client.threadsTerminals).value.map { it.environmentId }.toSet()

    @Test
    fun aRelayedRowClosesOnItsOwnComputer() = phoneTest(STUDIO) { phone ->
        phone.open(STUDIO)
        phone.open(MINI)
        assertEquals(setOf(STUDIO, MINI), phone.rows())
        assertTrue(phone.client.closeTerminal(MINI, "thr-1", "t1") is CoreValueResult.Success)
        val sent = phone.closes().single()
        val params = JSONObject(sent.paramsJson)
        assertEquals("it goes over the Studio", STUDIO, sent.environmentId)
        assertEquals(MINI, params.getJSONObject("machine").getString("nodeId"))
        assertEquals("thr-1" to "t1", params.getString("threadId") to params.getString("terminalId"))
        assertEquals("the Studio's own t1 stays", setOf(STUDIO), phone.rows())
    }

    @Test
    fun aDirectCloseSaysTheThreadToo() = phoneTest(STUDIO, LAPTOP) { phone ->
        phone.open(LAPTOP)
        assertTrue(phone.client.closeTerminal(LAPTOP, "$LAPTOP::thr-1", "t1") is CoreValueResult.Success)
        val sent = phone.closes().single()
        val params = JSONObject(sent.paramsJson)
        assertEquals(LAPTOP, sent.environmentId)
        assertEquals("thr-1", params.getString("threadId"))
        assertFalse(params.has("machine"))
    }

    @Test
    fun anUnresolvedCloseIsNeverSentToAnotherComputer() = phoneTest(STUDIO) { phone ->
        phone.open(STUDIO)
        for ((computer, thread) in listOf("ghost" to "thr-1", "" to "thr-1", STUDIO to "")) {
            assertTrue("$computer/$thread", phone.client.closeTerminal(computer, thread, "t1") is CoreValueResult.Failure)
        }
        assertTrue(phone.client.closeTerminalSession("unknown") is CoreValueResult.Failure)
        assertTrue(phone.closes().isEmpty())
        assertEquals(setOf(STUDIO), phone.rows())
    }

    @Test
    fun lateFramesDoNotBringAClosedTerminalBack() = phoneTest(STUDIO) { phone ->
        phone.open(STUDIO)
        val sub = phone.subscription(STUDIO, STUDIO)
        assertNotNull(phone.client.runtime.frames.terminalState.getSession(TerminalKey(STUDIO, "t1").address))
        phone.client.closeTerminal(STUDIO, "thr-1", "t1")
        assertTrue(phone.rows().isEmpty())
        fun late(type: String) = JSONObject().put("type", type).put("subId", sub).put("terminalId", "t1").put("threadId", "thr-1")
        phone.frame(STUDIO, late("terminal_output").put("data", "late\n").put("cursor", cursor(9L)))
        phone.frame(STUDIO, late("terminal_status").put("status", "running").put("live", true))
        phone.frame(STUDIO, late("terminal_exited").put("exitCode", 0))
        phone.frame(STUDIO, late("terminal_status").put("status", "exited").put("live", false))
        assertTrue(phone.rows().isEmpty())
        assertNull(phone.client.runtime.frames.terminalState.getSession(TerminalKey(STUDIO, "t1").address))
    }

    @Test
    fun onlyAListAskedForAfterTheCloseCanShowTheNumberAgain() = phoneTest(STUDIO) { phone ->
        phone.open(STUDIO)
        val row = checkNotNull(phone.client.runtime.frames.terminalState.getSession(TerminalKey(STUDIO, "t1").address))
        val store = LiveThreadsTerminalsStore(phone.client.runtime)
        val closures = phone.client.runtime.frames.terminalState.closures
        val before = closures.now()
        phone.client.closeTerminal(STUDIO, "thr-1", "t1")
        store.recordListedForThread(STUDIO, "thr-1", listOf(row), askedAt = before)
        assertTrue(store.threadsTerminals.value.isEmpty())
        // The host gives a free number away again.
        store.recordListedForThread(STUDIO, "thr-1", listOf(row), askedAt = closures.now())
        assertEquals(listOf("t1"), store.threadsTerminals.value.map { it.sessionId })
    }

    @Test
    fun aListAskedForAfterACloseNeverSharesAnOlderAnswer() {
        assertFalse(si.goat.mobile.core.rpc.LiveGoatCoreClientRpc.isSingleFlightReadMethod("terminal_list", "terminal_list"))
    }

    @Test
    fun aRefusedCloseKeepsTheRowAndOneAlreadyGoneIsClosed() = phoneTest(STUDIO) { phone ->
        phone.open(STUDIO)
        val usual = checkNotNull(phone.bridge.rpcResponder)
        var listed = true
        phone.bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "terminal_close" -> false to "not_allowed"
                "terminal_list" -> true to JSONObject().put("terminals", JSONArray().apply { if (listed) put(JSONObject().put("terminalId", "t1").put("threadId", "thr-1").put("status", "running")) }).toString()
                else -> usual(rpc)
            }
        }
        assertTrue(phone.client.closeTerminal(STUDIO, "thr-1", "t1") is CoreValueResult.Failure)
        assertEquals("it still runs", setOf(STUDIO), phone.rows())
        listed = false
        assertTrue(phone.client.closeTerminal(STUDIO, "thr-1", "t1") is CoreValueResult.Success)
        assertTrue(phone.rows().isEmpty())
    }

    @Test
    fun afterACloseOnlyTerminalsOfThisScreenStay() {
        fun item(id: String, computer: String) = TerminalSessionItem(id, computer, "thr", "/w", TerminalStatus.RUNNING, metadata = TerminalMetadata("Shell", 0, 10))
        val answer = TerminalSnapshot(1L, "t9", sessions = listOf(item("t9", STUDIO), item("t2", LAPTOP), item("t2", STUDIO)))
        val left = answer.remainingAfter("t1", shown = listOf(item("t1", STUDIO), item("t2", STUDIO)))
        assertEquals("t9 belongs to another thread, and the laptop has its own t2", listOf(STUDIO to "t2"), left.sessions.map { it.environmentId to it.sessionId })
        assertEquals("t2", left.activeSessionId)
        assertFalse(answer.remainingAfter("t1", shown = listOf(item("t1", STUDIO))).hasOpenTerminal)
    }

    @Test
    fun theScreenLeavesWithItsLastTerminal() = phoneTest(STUDIO) { phone ->
        val screen = phone.open(STUDIO)
        screen.requestKillActiveSession()
        assertEquals("a running one asks first", "t1", screen.uiState.value.pendingKillSessionId)
        assertTrue(phone.closes().isEmpty())
        screen.confirmKillSession()
        phone.settle()
        assertEquals(1, phone.closes().size)
        assertTrue(screen.uiState.value.exitNavigationPending)
    }

    // ---- A phone, its paired computers, and two behind the Studio ----

    private class MemoryStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean { map[key] = value; return true }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private fun cursor(position: Long) = JSONObject().put("epoch", 7L).put("position", position)

    private inner class Phone(private val scope: TestScope, private val paired: List<String>) {
        val bridge = FakeNativeClientBridge()
        private var revision = 0L
        private val positions = HashMap<String, Long>()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = pairedStore(paired),
            ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler), clockMs = { START_MS + scope.testScheduler.currentTime },
        ).also { it.runtime.frames.hostFrameRouterOverride = ::routed }

        fun settle() { scope.advanceTimeBy(300); scope.runCurrent() }

        private fun socket(computer: String) = bridge.openedManagedSockets.last { it.first == computer }.second.socketId

        private fun state(computer: String, connected: Boolean) {
            revision += 1L
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = computer, socketId = socket(computer), connected = connected,
                    attachmentEpoch = if (connected) revision else 0L, closeCode = if (connected) null else 1006, revision = revision,
                ),
            )
            scope.runCurrent()
        }

        fun connect() {
            paired.forEach { state(it, connected = true) }
            for (relayed in listOf(MINI, TOWER)) {
                frame(
                    STUDIO,
                    JSONObject().put("type", "fleet_delta").put("subId", "fleet").put("seq", ++revision)
                        .put("machines", JSONArray().put(JSONObject().put("machine", machine(relayed)).put("state", "online"))),
                )
            }
            frame(
                STUDIO,
                JSONObject().put("type", "fleet_summary").put("subId", "fleet").put("seq", ++revision).put(
                    "machines",
                    JSONArray(listOf(MINI, TOWER).map { JSONObject().put("machine", machine(it)).put("state", "online") }),
                ),
            )
            bridge.rpcResponder = { rpc ->
                val open = JSONObject().put("terminalId", "t1").put("threadId", "thr-1").put("cwd", "/work").put("title", "Shell")
                    .put("cols", 80).put("rows", 24).put("status", "running").put("live", true)
                val gone = bridge.sentRpcs.any { it.method == "terminal_close" && it.environmentId == rpc.environmentId }
                val listed = if (gone) JSONArray() else JSONArray().put(open)
                true to (if (rpc.method == "terminal_list") JSONObject().put("terminals", listed) else JSONObject()).toString()
            }
        }

        fun dropAndReturn(computer: String) {
            state(computer, connected = false)
            scope.advanceTimeBy(5_000)
            state(computer, connected = true)
            settle()
        }

        private fun machine(id: String) = JSONObject().put("nodeId", id).put("name", id)

        fun open(computer: String): TerminalViewModel {
            val screen = CoroutineScope(scope.backgroundScope.coroutineContext + UnconfinedTestDispatcher(scope.testScheduler))
            return TerminalViewModel("$computer::thr-1", client, screen, computer).also {
                it.load()
                settle()
                assertEquals(computer, "t1", it.uiState.value.activeSession?.sessionId)
            }
        }

        fun subscriptions() = bridge.sentSubscriptions.filter { it.topic == "subscribe_terminal" }

        fun subscription(transport: String, computer: String): String {
            val sent = subscriptions().last {
                it.environmentId == transport && JSONObject(it.paramsJson.orEmpty()).optJSONObject("machine")?.optString("nodeId") == computer.takeIf { c -> c != transport }
            }
            return checkNotNull(client.runtime.rpcCoordinator.subscriptionIdForScope(transport, sent.scopeId))
        }

        fun frame(transport: String, json: JSONObject) {
            bridge.emitInboundFrame(transport, socket(transport), json.toString())
            settle()
        }

        private fun part(type: String, transport: String, computer: String) =
            JSONObject().put("type", type).put("subId", subscription(transport, computer)).put("terminalId", "t1")

        fun output(transport: String, computer: String, text: String) {
            val position = (positions[computer] ?: 0L) + text.length
            positions[computer] = position
            frame(transport, part("terminal_output", transport, computer).put("data", text).put("cursor", cursor(position)))
        }

        fun status(transport: String, computer: String, blocked: Boolean) = frame(
            transport,
            part("terminal_status", transport, computer).put("status", "running").put("live", true)
                .put("programState", JSONObject().put("state", if (blocked) "blocked" else "working")),
        )

        fun allSent() = bridge.sentRawTextFrames.map { JSONObject(it.second) }.filter { it.has("terminalId") }

        fun sent(computer: String, type: String) = bridge.sentRawTextFrames.filter { it.first == socket(computer) }
            .map { JSONObject(it.second) }.filter { it.optString("type") == type }

        suspend fun stop() = client.workspace.value.hosts.forEach { client.disconnectHost(it.id) }

        fun TerminalViewModel.text() = client.terminalRawOutput(address("t1"))?.readFrom(null)?.data
    }

    private fun TerminalViewModel.lines() = uiState.value.activeSession?.outputLines?.map { it.text }

    private fun phoneTest(vararg paired: String, body: suspend TestScope.(Phone) -> Unit) = runTest {
        val phone = Phone(this, paired.toList())
        runCurrent()
        phone.connect()
        shownBy = phone
        try {
            body(phone)
        } finally {
            phone.stop()
        }
    }

    private var shownBy: Phone? = null
    private fun TerminalViewModel.emulatorText(): String? = checkNotNull(shownBy).run { text() }

    private fun pairedStore(ids: List<String>) = MemoryStore().apply {
        putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray(ids.map { id ->
                JSONObject().put("environmentId", id).put("label", id).put("nodeId", "node-$id")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                    .put("deviceId", "dev-$id").put("relays", JSONArray().put("wss://relay.example.test")).put("direct", JSONArray())
            }).toString(),
        )
    }

    private companion object {
        const val START_MS = 1_766_000_000_000L
        const val STUDIO = "studio"
        const val LAPTOP = "laptop"
        const val MINI = "mini"
        const val TOWER = "tower"
    }
}
