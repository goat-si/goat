package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.bots.BotCreationResult
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPersistence
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.bots.botStatusLine
import si.goat.mobile.features.bots.tab.BotsRosterController
import si.goat.mobile.features.bots.tab.botSearchSections
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.features.bots.chat.GoatBotOnScreenTracker
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.features.bots.newBotUnavailable

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveBotRosterTest {
    private class Store : SecureSecretStore {
        val data = mutableMapOf<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
        override fun remove(key: String) = data.remove(key) != null
    }

    @Test
    fun cardsScopesCutoverAndReceiptsStayOnTheChosenMachine() = runTest(UnconfinedTestDispatcher()) {
        val store = Store()
        CutoverPairedMachineStore(store).savePairedMachines(listOf("a", "b").map {
            CutoverPairedMachineRecord(it, "Machine $it", it.repeat(26), it.repeat(43), "dev-$it",
                listOf("wss://relay.example.com"), emptyList(), ConnectionRouteKind.PEN_RELAY, null)
        })
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val gate = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Running)
        val client = CutoverGatedGoatCoreClient(PenChannel.DEV, gate, {
            LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        }, backgroundScope, dispatcher)
        assertFalse(client.botCreationAvailability("a").canCreate)
        assertTrue(client.retryBotRoster() is CoreActionResult.Unavailable)
        assertTrue(bridge.openedManagedSockets.isEmpty())
        gate.value = CutoverMigrationState.NoLegacyData
        val sockets = bridge.openedManagedSockets.associate { it.first to it.second.socketId }
        fun emit(id: String, frame: String) = bridge.emitInboundFrame(id, sockets.getValue(id), frame)
        fun profile(name: String) = """{"type":"bot_changed","subId":"c","bot":{"role":"main","name":"$name","botId":"one","sessionThreadId":"thread","face":{"shape":"round"},"defaultModelSelection":{"instanceId":"p","model":"actual"}}}"""
        val caughtUp = """{"type":"cards_caught_up","subId":"c"}"""
        emit("a", """{"type":"phone_hello","scopes":["orchestration:operate"]}""")
        emit("b", """{"type":"phone_hello","scopes":["orchestration:read"]}""")
        assertEquals(CoreActionResult.Accepted, client.selectBotRosterMachine("a"))
        emit("a", profile("Alpha"))
        assertEquals(BotRosterPhase.READY, client.botRoster.value.phase)
        assertTrue(client.botRoster.value.reading)
        assertFalse(client.botCreationAvailability("a").canCreate)
        emit("a", caughtUp)
        emit("b", profile("Beta"))
        emit("b", caughtUp)
        emit("a", """{"type":"card_changed","card":{"id":"thread","status":"running","activeRunStartedAt":"2026-01-01T00:00:00Z","latestAnswerExcerpt":"Report"}}""")
        assertTrue(client.botRoster.value.entries.single().working)
        assertEquals(1767225600000L, client.botRoster.value.entries.single().startedAtMs)
        assertEquals("Alpha", client.botRoster.value.entries.single().name)
        assertFalse(client.botCreationAvailability("b").canCreate)
        assertTrue(client.createBot("b", "New", "", "bean") is CoreValueResult.Failure)
        assertTrue(bridge.sentRpcs.none { it.method == "create_bot" })
        bridge.rpcResponder = { true to "{}" }
        assertTrue(client.createBot("a", "New", "", "bean", "retry") is CoreValueResult.Failure)
        val sent = bridge.sentRpcs.last()
        assertEquals("a", sent.environmentId)
        assertEquals("retry", sent.clientRequestId)
        assertEquals("actual", JSONObject(sent.paramsJson).getJSONObject("modelSelection").getString("model"))
        bridge.rpcResponder = { true to """{"botId":"new","threadId":"new-thread"}""" }
        assertEquals(CoreValueResult.Success(BotCreationResult("new", "new-thread")), client.createBot("a", "New", "", "bean", "retry"))
        emit("a", """{"type":"providers","providers":[{"instanceId":"q","models":[{"id":"chosen"}]}]}""")
        val choice = client.botCreationModels("a").single()
        client.createBotWithProfile("a", BotCreationProfile("Two", "Work", "round", modelId = choice.id), "other")
        assertEquals("q", JSONObject(bridge.sentRpcs.last().paramsJson).getJSONObject("modelSelection").getString("instanceId"))
        client.selectBotRosterMachine("b")
        assertEquals("Beta", client.botRoster.value.entries.single().name)
        emit("a", """{"type":"bot_removed","subId":"c","botId":"one"}""")
        assertEquals("Beta", client.botRoster.value.entries.single().name)
        emit("b", """{"type":"cards_reset","subId":"c"}""")
        assertTrue(client.botRoster.value.entries.isEmpty())
        assertEquals(BotRosterPhase.PENDING, client.botRoster.value.phase)
        val subsBeforeRetry = bridge.sentSubscriptions.count { it.environmentId == "b" && it.topic == "subscribe_cards" }
        assertEquals(CoreActionResult.Accepted, client.retryBotRoster())
        assertTrue(
            "retryBotRoster on a connected direct socket refreshes subscribe_cards in place",
            bridge.sentSubscriptions.count { it.environmentId == "b" && it.topic == "subscribe_cards" } > subsBeforeRetry,
        )
        emit("b", caughtUp)
        assertTrue(client.botRoster.value.entries.isEmpty())
        client.selectBotRosterMachine("a")
        emit("a", profile("A"))
        assertEquals("A", client.botRoster.value.entries.single().name)
        gate.value = CutoverMigrationState.Running
        assertFalse(client.botCreationAvailability("a").canCreate)
        assertTrue(client.botRoster.value.entries.isEmpty())
    }

    @Test
    fun aNewBotIsOnlyRefusedOnceTheComputerAnswered() = runTest(UnconfinedTestDispatcher()) {
        val store = Store()
        CutoverPairedMachineStore(store).savePairedMachines(listOf(
            CutoverPairedMachineRecord("a", "Machine a", "a".repeat(26), "a".repeat(43), "dev-a", listOf("wss://relay.example.com"), emptyList(), ConnectionRouteKind.PEN_RELAY, null),
        ))
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val client = CutoverGatedGoatCoreClient(PenChannel.DEV, MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData), {
            LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        }, backgroundScope, dispatcher)
        val socket = bridge.openedManagedSockets.single().second.socketId
        fun emit(frame: String) = bridge.emitInboundFrame("a", socket, frame)
        client.selectBotRosterMachine("a")
        val syncing = "Syncing your bots and recent activity."
        emit("""{"type":"phone_hello","scopes":["orchestration:operate"]}""")
        emit("""{"type":"bot_changed","subId":"c","bot":{"role":"main","name":"Alpha","botId":"one","sessionThreadId":"thread","face":{"shape":"round"}}}""")
        emit("""{"type":"cards_caught_up","subId":"c"}""")
        assertEquals("the bots came before the models", syncing, newBotUnavailable(client.botRoster.value))
        assertFalse(client.botCreationAvailability("a").canCreate)
        emit("""{"type":"providers","providers":[]}""")
        assertEquals("Machine a has no model for a new bot", newBotUnavailable(client.botRoster.value))
        emit("""{"type":"providers","providers":[{"instanceId":"q","models":[{"id":"chosen"}]}]}""")
        assertEquals(null, newBotUnavailable(client.botRoster.value))
        assertTrue(client.botCreationAvailability("a").canCreate)
        emit("""{"type":"phone_hello","scopes":["orchestration:read"]}""")
        emit("""{"type":"cards_caught_up","subId":"c"}""")
        assertEquals("You don't have permission to add bots on Machine a", newBotUnavailable(client.botRoster.value))
    }

    @Test
    fun rowsFollowTheSharedRulesForOpenChatsRequestsAndTheChatOnScreen() = runTest(UnconfinedTestDispatcher()) {
        val store = Store()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(CutoverPairedMachineRecord("a", "Mac", "a".repeat(26), "a".repeat(43), "dev", listOf("wss://relay.example.com"), emptyList(), ConnectionRouteKind.PEN_RELAY, null)),
        )
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, UnconfinedTestDispatcher(testScheduler))
        fun emit(frame: String) = bridge.emitInboundFrame("a", bridge.openedManagedSockets.last().second.socketId, frame)
        fun bot(id: String, role: String, tabs: String = "") =
            emit("""{"type":"bot_changed","subId":"c","bot":{"role":"$role","name":"$id","botId":"$id","sessionThreadId":"s-$id","chatTabs":[$tabs],"face":{"shape":"round"}}}""")
        fun card(id: String, fields: String) = emit("""{"type":"card_changed","card":{"id":"$id",$fields}}""")
        emit("""{"type":"phone_hello","scopes":["orchestration:operate"]}""")
        assertEquals(CoreActionResult.Accepted, client.selectBotRosterMachine("a"))
        bot("Zoe", "member"); bot("bea", "member", """{"tabId":"t","threadId":"extra","title":"Chat 2"}"""); bot("GOAT", "main")
        emit("""{"type":"cards_caught_up","subId":"c"}""")
        fun bea() = client.botRoster.value.entries.single { it.id == "bea" }
        assertEquals(listOf("GOAT", "bea", "Zoe"), client.botRoster.value.entries.map { it.id })
        card("extra", """"botId":"bea","status":"running"""")
        assertTrue("A run in another open chat", bea().working)
        card("extra", """"botId":"bea","status":"queued","workspace":{"preparation":"failed"}""")
        assertFalse("A chat without a workspace does no work", bea().working)
        card("w1", """"botId":"bea","status":"needs_you","openAsks":1""")
        assertEquals("1 item needs you", botStatusLine(bea(), "Mac", 0L).subtitle)
        card("s-bea", """"botId":"bea","status":"idle","unread":true""")
        val release = GoatBotOnScreenTracker.markOnScreen("a", "s-bea")
        try {
            assertFalse("The chat on screen is read", bea().unread)
            card("extra", """"botId":"bea","status":"idle","unread":true""")
            assertTrue("The other chat of the same bot is not", bea().unread)
        } finally {
            release()
        }
    }

    /** The roster the owner reported. The bot that replied last was the lowest one. */
    @Test
    fun botsAreListedNewestFirstAndOnlyAMessageOrARunMovesOne() = runTest(UnconfinedTestDispatcher()) {
        val store = Store()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(CutoverPairedMachineRecord("a", "Mac", "a".repeat(26), "a".repeat(43), "dev", listOf("wss://relay.example.com"), emptyList(), ConnectionRouteKind.PEN_RELAY, null)),
        )
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, UnconfinedTestDispatcher(testScheduler))
        fun emit(frame: String) = bridge.emitInboundFrame("a", bridge.openedManagedSockets.last().second.socketId, frame)
        fun card(id: String, activity: String?, updated: String? = activity, created: String? = null) = emit(
            JSONObject().put("type", "card_changed").put(
                "card",
                JSONObject().put("id", "s-$id").put("kind", "bot").put("botId", id).put("status", "idle").put("lastActivityAt", activity).put("updatedAt", updated)
                    .put("createdAt", created),
            ).toString(),
        )
        emit("""{"type":"phone_hello","scopes":["orchestration:operate"]}""")
        assertEquals(CoreActionResult.Accepted, client.selectBotRosterMachine("a"))
        // A roster from the last launch. Its times count until the cards arrive.
        val times = mapOf("goat" to 1L, "a" to 40L, "b" to 10L, "c" to 30L, "d" to 20L)
        BotRosterPersistence.shared.save("a", "Mac", times.map { (id, at) -> BotRosterEntry(id, id, isMain = id == "goat", lastActivityAtMs = at) })
        for ((id, name) in listOf("goat" to "GOAT", "a" to "New bot", "b" to "New bot 2", "c" to "셔플", "d" to "아이린", "x" to "No time", "y" to "Unused")) {
            val role = if (id == "goat") "main" else "member"
            emit("""{"type":"bot_changed","subId":"c","bot":{"role":"$role","name":"$name","botId":"$id","sessionThreadId":"s-$id","face":{"shape":"round"}}}""")
        }
        emit("""{"type":"cards_caught_up","subId":"c"}""")
        val controller = BotsRosterController(InMemoryFleetKeyValueStore())
        listOf("a", "b").forEach { controller.unpin("a", client.botRoster.value.entries, it) }
        fun listed() = controller.sections("a", client.botRoster.value.entries).unpinned.map { it.id }
        assertEquals("Bots without their cards keep their saved places", listOf("a", "c", "d", "b", "x", "y"), listed())
        card("goat", "2026-12-01T09:00:00Z")
        card("a", "2026-12-16T09:00:00Z")
        card("b", "2026-12-14T09:00:00Z")
        card("c", "2026-12-23T09:00:00Z")
        card("d", "2026-12-24T13:34:00Z")
        card("x", null)
        // Nobody wrote to this bot yet. A new model moved its updatedAt.
        card("y", null, updated = "2026-12-24T15:00:00Z", created = "2026-12-20T09:00:00Z")
        assertEquals(listOf("d", "c", "y", "a", "b", "x"), listed())
        // Opening a chat replays its log. The rename in it is newer than the last reply, and neither moves the bot.
        card("b", "2026-12-14T09:00:00Z", updated = "2026-12-24T14:00:00Z")
        emit(
            """{"type":"thread_event_batch","threadId":"s-b","lines":[
                {"v":1,"seq":1,"at":"2026-12-14T08:59:00Z","type":"run.started","runId":"r"},
                {"v":1,"seq":2,"at":"2026-12-14T09:00:00Z","type":"run.finished","runId":"r","outcome":"completed"},
                {"v":1,"seq":3,"at":"2026-12-24T14:00:00Z","type":"thread.changed","title":"Renamed"}]}""",
        )
        assertTrue("The replay reached the card", client.workspace.value.threads.single { it.id.endsWith("s-b") }.updatedEpochMs > 1_798_119_300_000L)
        assertEquals(listOf("d", "c", "y", "a", "b", "x"), listed())
        card("b", "2026-12-24T13:40:00Z")
        assertEquals(listOf("b", "d", "c", "y", "a", "x"), listed())
        assertEquals(listOf("b", "a"), botSearchSections(controller.sections("a", client.botRoster.value.entries, showAll = true), "new bot").unpinned.map { it.id })
        val saved = BotRosterPersistence.encode(BotRosterPersistence.CachedRoster("a", "Mac", client.botRoster.value.entries, 1L))
        val restored = BotRosterPersistence.decode("a", saved)!!.entries
        assertEquals(listOf("b", "d", "c", "y", "a", "x"), controller.sections("a", restored).unpinned.map { it.id })
        val older = BotRosterPersistence.decode("a", """{"label":"Mac","savedAtMs":1,"entries":[{"id":"a","name":"A"}]}""")
        assertNull("A roster saved by an older version", older!!.entries.single().lastActivityAtMs)
        BotRosterPersistence.shared.clear("a")
    }

    @Test
    fun penUsesBoundIdentityAndRefusesForeignUrlsOrChangedSocket() = runTest {
        var socket = "s1"
        var calls = 0
        val host = PersistedPairedHost("a", "A", "node", "public", "device", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY, "ref-a")
        val http = LivePenHttp(PenChannel.DEV, { host }, { paired ->
            assertEquals("ref-a", paired.phoneKeyRef)
            PenPhoneIdentityRecord("phone", "", "", "test-only")
        }, { socket }) { request, body ->
            calls++
            assertTrue(request.getString("noiseKey") == "test-only")
            assertArrayEquals(byteArrayOf(1, 2), body)
            socket = "s2"
            JSONObject().put("status", 200)
        }
        assertTrue(runCatching { http.image("a", "https://other.example/avatar") }.isFailure)
        assertTrue(runCatching { http.post("b", "/api/bots/avatars", "image/png", byteArrayOf(1)) }.isFailure)
        assertTrue(runCatching { http.post("a", "/api/bots/avatars", "image/png", byteArrayOf(1), "retired") }.isFailure)
        assertEquals(0, calls)
        assertTrue(runCatching { http.post("a", "/api/bots/avatars", "image/png", byteArrayOf(1, 2)) }.isFailure)
        assertEquals(1, calls)
    }
}
