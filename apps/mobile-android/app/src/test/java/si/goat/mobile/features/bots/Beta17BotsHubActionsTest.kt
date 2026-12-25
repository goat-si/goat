package si.goat.mobile.features.bots

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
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
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.chat.GoatBotChatRow
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotMessageActionKind
import si.goat.mobile.features.bots.chat.GoatBotMessageActionsCopy
import si.goat.mobile.features.bots.chat.GoatBotMessageActionsResolver
import si.goat.mobile.features.bots.chat.GoatBotSessionCleared
import si.goat.mobile.features.bots.chat.GoatBotTimeline
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.tab.BotsTabState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.M4CResult
import java.time.ZoneOffset
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17BotsHubActionsTest {

    private class InMemorySecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private val mainDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(mainDispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun seedHosts(store: InMemorySecretStore, vararg hosts: Pair<String, String>) {
        val arr = JSONArray()
        for ((envId, label) in hosts) {
            arr.put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", label)
                    .put("nodeId", "pen-node-$envId")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                    .put("deviceId", "dev-$envId")
                    .put("relays", JSONArray().put("wss://relay.example.test"))
                    .put("direct", JSONArray()),
            )
        }
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, arr.toString())
    }

    private fun connectHost(
        bridge: FakeNativeClientBridge,
        envId: String,
        helloNodeId: String = envId,
        label: String = envId,
    ): String {
        val socketId = bridge.openedManagedSockets.last { it.first == envId }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = socketId,
                connected = true,
                attachmentEpoch = 1L,
                revision = 1L,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", helloNodeId)
                .put("label", label)
                .put("scopes", JSONArray().put("orchestration:operate"))
                .put("hello", JSONObject().put("nodeId", helloNodeId))
                .toString(),
        )
        return socketId
    }

    private fun emitBotReady(
        bridge: FakeNativeClientBridge,
        envId: String,
        socketId: String,
        botId: String = "goat",
        name: String = "GOAT",
        threadId: String = "thr-main",
    ) {
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "sub-ws:cards")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", botId)
                        .put("role", "main")
                        .put("name", name)
                        .put("sessionThreadId", threadId)
                        .put("face", JSONObject().put("shape", "goat").put("goat", true))
                        .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4")),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString(),
        )
    }

    // -------------------------------------------------------------------------
    // B18-BOT-01 (#6860): Hub Target for Bots (pure resolver + live roster + routing)
    // -------------------------------------------------------------------------

    @Test
    fun b18Bot01_pureResolverMatchesRn6860ContractAcrossAllPoolStates() {
        val machines = listOf(
            BotExecutionMachineCandidate("phone-home", "phone-home", "Studio", available = true, isDirectPaired = true),
            BotExecutionMachineCandidate("lab", "lab", "Lab", available = true, isDirectPaired = true),
            BotExecutionMachineCandidate("cloud", "cloud", "Cloud", available = true, isDirectPaired = false),
        )

        // 1. Standalone (empty readings)
        assertEquals(
            PoolBotCreationTarget.Standalone,
            BotsHubTargetResolver.resolvePoolBotCreationTarget("phone-home", machines, emptyMap()),
        )

        // 2. Pooled: primary is non-Hub `phone-home`, Hub `lab` is directly paired and agrees
        val pairedHub = mapOf(
            "phone-home" to BotPoolOwnerReading.Ready("lab"),
            "lab" to BotPoolOwnerReading.Ready("lab"),
        )
        assertEquals(
            PoolBotCreationTarget.Direct("lab"),
            BotsHubTargetResolver.resolvePoolBotCreationTarget("phone-home", machines, pairedHub),
        )

        // 3. Direct picker excludes Pool secondary (`phone-home`) and unpaired remote (`cloud`)
        val filtered = BotsHubTargetResolver.filterDirectBotCreationMachines(
            machines = machines,
            localNodeIdsByEnv = mapOf("phone-home" to setOf("phone-home"), "lab" to setOf("lab")),
            readings = pairedHub,
        )
        assertEquals(listOf("lab"), filtered.map { it.environmentId })

        // 4. Pooled: Hub is `cloud` (unpaired fleet peer)
        val unpairedHub = mapOf("phone-home" to BotPoolOwnerReading.Ready("cloud"))
        val unpairedTarget = BotsHubTargetResolver.resolvePoolBotCreationTarget("phone-home", machines, unpairedHub)
        assertEquals(PoolBotCreationTarget.Unpaired("Cloud"), unpairedTarget)
        assertEquals(
            "Bots on Cloud are created from a computer, or pair this phone with it.",
            BotsHubTargetResolver.blockedMessage(unpairedTarget),
        )

        // 5. Pooled: directly paired Hub `lab` is offline
        val offlineMachines = machines.map { if (it.environmentId == "lab") it.copy(available = false) else it }
        val offlineTarget = BotsHubTargetResolver.resolvePoolBotCreationTarget("phone-home", offlineMachines, pairedHub)
        assertEquals(PoolBotCreationTarget.Offline("Lab"), offlineTarget)
        assertEquals("Lab is offline.", BotsHubTargetResolver.blockedMessage(offlineTarget))

        // 6. Pooled: waiting on pool owner (or hub disagrees on owner)
        assertEquals(
            PoolBotCreationTarget.Waiting,
            BotsHubTargetResolver.resolvePoolBotCreationTarget("phone-home", machines, mapOf("phone-home" to BotPoolOwnerReading.Waiting)),
        )
        val disagreeing = mapOf(
            "phone-home" to BotPoolOwnerReading.Ready("lab"),
            "lab" to BotPoolOwnerReading.Ready("cloud"),
        )
        assertEquals(
            PoolBotCreationTarget.Waiting,
            BotsHubTargetResolver.resolvePoolBotCreationTarget("phone-home", machines, disagreeing),
        )
        assertEquals("Finding your default machine…", BotsHubTargetResolver.blockedMessage(PoolBotCreationTarget.Waiting))

        // 7. Explicit standalone primary is never hijacked by an unrelated pooled environment
        val standalonePrimary = mapOf(
            "phone-home" to BotPoolOwnerReading.Standalone,
            "lab" to BotPoolOwnerReading.Ready("cloud"),
        )
        assertEquals(
            PoolBotCreationTarget.Standalone,
            BotsHubTargetResolver.resolvePoolBotCreationTarget("phone-home", machines, standalonePrimary),
        )
    }

    @Test
    fun b18Bot01_poolSecondaryWithUnpairedHubRefusesLocalCreateBot() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, "env-sec" to "MacBook Air")
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        val secSocket = connectHost(bridge, "env-sec", helloNodeId = "node-sec", label = "MacBook Air")
        emitBotReady(bridge, "env-sec", secSocket)
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            JSONObject()
                .put("type", "fleet")
                .put(
                    "snapshot",
                    JSONObject().put(
                        "machines",
                        JSONArray().put(
                            JSONObject().put(
                                "status",
                                JSONObject()
                                    .put("machine", JSONObject().put("nodeId", "node-cloud-hub").put("name", "Cloud Hub"))
                                    .put("path", "relay")
                                    .put("state", "online"),
                            ),
                        ),
                    ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "2")
                        .put("rosterRevision", "4")
                        .put("nodeId", "node-cloud-hub")
                        .put("phase", "ready"),
                )
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "node-cloud-hub"))
                .toString(),
        )
        runCurrent()

        val availability = client.botCreationAvailability("env-sec")
        assertFalse("Pool secondary must never allow local CreateBot when Hub is unpaired", availability.canCreate)
        assertEquals(
            "Bots on Cloud Hub are created from a computer, or pair this phone with it.",
            availability.reason,
        )
        val createRes = client.createBot("env-sec", "Helper", "Help", "bean", "req-unpaired-1")
        assertTrue(createRes is CoreValueResult.Failure)
        assertTrue("No create_bot RPC should be dispatched to a Pool secondary", bridge.sentRpcs.none { it.method == "create_bot" })
    }

    @Test
    fun b18Bot01_poolSecondaryAutoTargetsDirectlyPairedFleetHubForCreateBotAndBotChat() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, "env-sec" to "MacBook Air", "env-hub" to "Mac Studio")
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        val secSocket = connectHost(bridge, "env-sec", helloNodeId = "node-sec", label = "MacBook Air")
        val hubSocket = connectHost(bridge, "env-hub", helloNodeId = "node-hub", label = "Mac Studio")
        emitBotReady(bridge, "env-sec", secSocket, botId = "goat", name = "Sec Bot", threadId = "thr-sec")
        emitBotReady(bridge, "env-hub", hubSocket, botId = "goat", name = "Hub Bot", threadId = "thr-hub")

        val poolOwner = JSONObject()
            .put("clusterId", "cls-1")
            .put("generation", "5")
            .put("rosterRevision", "9")
            .put("nodeId", "node-hub")
            .put("phase", "ready")
            .put("roster", JSONObject().put("main", "goat"))
        bridge.emitInboundFrame(
            "env-hub",
            hubSocket,
            JSONObject().put("type", "host_status").put("contractsVersion", 2).put("poolOwner", poolOwner).toString(),
        )
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put("poolOwner", poolOwner)
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "node-hub"))
                .toString(),
        )
        runCurrent()

        val availability = client.botCreationAvailability("env-sec")
        assertEquals(PoolBotCreationTarget.Direct("env-hub"), availability.poolTarget)
        assertEquals("env-hub", availability.targetEnvironmentId)
        assertEquals(setOf("env-hub"), availability.selectableDirectEnvironmentIds)
        assertNull(availability.reason)
        assertTrue(availability.canCreate)

        bridge.rpcResponder = { req ->
            when (req.method) {
                "create_bot" -> true to """{"botId":"bot-new","threadId":"thr-new"}"""
                else -> true to "{}"
            }
        }
        val created = client.createBot("env-sec", "Docs Bot", "Docs", "bean", "req-hub-1")
        assertTrue(created is CoreValueResult.Success)
        val createRpc = bridge.sentRpcs.last { it.method == "create_bot" }
        assertEquals("CreateBot on secondary MUST dispatch to paired Hub", "env-hub", createRpc.environmentId)

        // BotsTabState.openNewBot targets the Hub environment directly.
        val tabState = BotsTabState(
            client = client,
            storage = InMemoryFleetKeyValueStore(),
            scope = backgroundScope,
            onOpenPairing = {},
            onOpenBot = { _, _ -> },
            appIsActive = { true },
        )
        tabState.openNewBot(client.workspace.value, client.botRoster.value)
        assertEquals("env-hub", tabState.newBotOn)

        // Bot chat opened without explicit environmentId routes through the active Hub ("env-hub"), not "env-sec".
        val botService = client.goatBotFull(null, null)
        val snap = botService.loadSnapshot() as M4CResult.Success
        assertEquals("env-hub", snap.value.environmentId)
        assertEquals("Hub Bot", snap.value.botName)
    }

    @Test
    fun b18Bot01_waitingPoolOwnerBlocksCreateBotWithRnMessage() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, "env-sec" to "MacBook Air")
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        val secSocket = connectHost(bridge, "env-sec", helloNodeId = "node-sec", label = "MacBook Air")
        emitBotReady(bridge, "env-sec", secSocket)
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "1")
                        .put("rosterRevision", "1")
                        .put("nodeId", "node-cloud-hub")
                        .put("phase", "preparing"),
                )
                .toString(),
        )
        runCurrent()

        val availability = client.botCreationAvailability("env-sec")
        assertFalse(availability.canCreate)
        assertEquals("Finding your default machine…", availability.reason)
    }

    // -------------------------------------------------------------------------
    // B18-BOT-03: Android Bot Chat Message Actions (Copy, Select text, Share, Quote, Retry/Cancel)
    // -------------------------------------------------------------------------

    @Test
    fun b18Bot03_messageActionsResolverMatchesBotAndUserDeliveryStates() {
        // Settled bot reply -> Copy, Select text, Share, Quote reply, Report
        assertEquals(
            listOf(
                GoatBotMessageActionKind.COPY,
                GoatBotMessageActionKind.SELECT_TEXT,
                GoatBotMessageActionKind.SHARE,
                GoatBotMessageActionKind.QUOTE_REPLY,
                GoatBotMessageActionKind.REPORT,
            ),
            GoatBotMessageActionsResolver.actionsForBotMessage(
                text = "Ship it today.",
                isStreaming = false,
                canQuote = true,
            ),
        )
        // Streaming bot reply omits Quote reply; blank text has no actions
        assertEquals(
            listOf(
                GoatBotMessageActionKind.COPY,
                GoatBotMessageActionKind.SELECT_TEXT,
                GoatBotMessageActionKind.SHARE,
                GoatBotMessageActionKind.REPORT,
            ),
            GoatBotMessageActionsResolver.actionsForBotMessage(
                text = "Half a reply",
                isStreaming = true,
                canQuote = true,
            ),
        )
        assertTrue(GoatBotMessageActionsResolver.actionsForBotMessage("   ", isStreaming = false, canQuote = true).isEmpty())

        // Failed user message -> Retry, Edit, Copy, Select text, Share, Quote reply, Delete
        val failedUser = GoatBotEntry.User("u-fail", "Please retry", 1_000L, GoatBotDelivery.FAILED)
        assertEquals(
            listOf(
                GoatBotMessageActionKind.RETRY,
                GoatBotMessageActionKind.EDIT,
                GoatBotMessageActionKind.COPY,
                GoatBotMessageActionKind.SELECT_TEXT,
                GoatBotMessageActionKind.SHARE,
                GoatBotMessageActionKind.QUOTE_REPLY,
                GoatBotMessageActionKind.DISCARD_FAILED,
            ),
            GoatBotMessageActionsResolver.actionsForUserMessage(
                entry = failedUser,
                canRetry = true,
                canQuote = true,
                hasRetryHandler = true,
                hasEditHandler = true,
                hasDiscardHandler = true,
            ),
        )

        // Queued user message -> Edit, Copy, Select text, Share, Quote reply, Cancel queued (never Retry)
        val queuedUser = GoatBotEntry.User("u-queued", "Queued offline", 2_000L, GoatBotDelivery.QUEUED)
        val queuedActions = GoatBotMessageActionsResolver.actionsForUserMessage(
            entry = queuedUser,
            canRetry = true,
            canQuote = true,
            hasRetryHandler = true,
            hasEditHandler = true,
            hasDiscardHandler = true,
        )
        assertFalse(GoatBotMessageActionKind.RETRY in queuedActions)
        assertTrue(GoatBotMessageActionKind.CANCEL_QUEUED in queuedActions)
        assertTrue(GoatBotMessageActionKind.CANCEL_QUEUED.destructive)

        // Attachment-only failed user message omits text-only actions but keeps Retry/Edit/Delete
        val attachmentOnlyFailed = GoatBotEntry.User("u-att", "", 3_000L, GoatBotDelivery.FAILED)
        assertEquals(
            listOf(
                GoatBotMessageActionKind.RETRY,
                GoatBotMessageActionKind.EDIT,
                GoatBotMessageActionKind.DISCARD_FAILED,
            ),
            GoatBotMessageActionsResolver.actionsForUserMessage(
                entry = attachmentOnlyFailed,
                canRetry = true,
                canQuote = true,
                hasRetryHandler = true,
                hasEditHandler = true,
                hasDiscardHandler = true,
            ),
        )
    }

    @Test
    fun b18Bot03_quoteReplyFormattingAndViewModelMessageActionFlows() = runTest {
        assertEquals(
            "> Line one\n> Line two\n\n",
            GoatBotMessageActionsResolver.formatQuotedReply("Line one\nLine two"),
        )
        val longText = "a".repeat(GoatBotMessageActionsCopy.MAX_QUOTE_CHARS + 50)
        val quotedLong = GoatBotMessageActionsResolver.formatQuotedReply(GoatBotMessageActionsResolver.quoteExcerpt(longText))
        assertTrue(quotedLong.startsWith("> "))
        assertTrue(quotedLong.endsWith("…\n\n"))

        val failedEntry = GoatBotEntry.User("u-failed", "Failed message", 1_000L, GoatBotDelivery.FAILED)
        val queuedEntry = GoatBotEntry.User("u-queued", "Queued message", 2_000L, GoatBotDelivery.QUEUED)
        val initial = GoatBotFullFixtures.snapshot(nowMillis = 5_000L).copy(
            entries = listOf(failedEntry, queuedEntry),
        )
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(initial))
        vm.load()
        advanceUntilIdle()

        // Quote reply into empty composer, then quote again without clobbering typed draft
        vm.quoteMessage("Ship it today.")
        assertEquals("> Ship it today.\n\n", vm.uiState.value.composerText)
        vm.updateComposer("My follow-up")
        vm.quoteMessage("Bot reply")
        assertEquals("> Bot reply\n\nMy follow-up", vm.uiState.value.composerText)
        vm.updateComposer("")

        // Copy feedback & error banners
        vm.showStatusFeedback(GoatBotMessageActionsCopy.COPIED)
        assertEquals(GoatBotMessageActionsCopy.COPIED, vm.uiState.value.statusBannerMessage)
        vm.showActionError(GoatBotMessageActionsCopy.COPY_FAILED)
        assertEquals(GoatBotMessageActionsCopy.COPY_FAILED, vm.uiState.value.actionErrorMessage)

        // Cancel queued message removes it from rendered transcript rows
        vm.discardMessage("u-queued")
        assertTrue(vm.uiState.value.rows.none { it is GoatBotChatRow.Item && it.entry.id == "u-queued" })

        // Retry failed message sends it and discards the failed placeholder
        vm.retryMessage("u-failed")
        advanceUntilIdle()
        assertTrue(vm.uiState.value.rows.none { it is GoatBotChatRow.Item && it.entry.id == "u-failed" })
        assertTrue(
            vm.uiState.value.snapshot!!.entries.any {
                it is GoatBotEntry.User && it.text == "Failed message" && it.delivery == GoatBotDelivery.SENT
            },
        )
    }

    // -------------------------------------------------------------------------
    // S1-13: resetSession (`clear_session` + `SessionClearedDividerRow`)
    // -------------------------------------------------------------------------

    @Test
    fun s1_13_sessionClearedDividerLabelsAndTimelineGroupingParity() {
        assertTrue(GoatBotSessionCleared.isSessionClearedEntryId("session_cleared:bot_session_reset:5"))
        assertTrue(GoatBotSessionCleared.isSessionClearedEntryId("session_cleared:user_clear:2"))
        assertFalse(GoatBotSessionCleared.isSessionClearedEntryId("evt-1"))

        assertEquals(
            "Bot session reset",
            GoatBotSessionCleared.dividerLabel("session_cleared:bot_session_reset:5"),
        )
        assertEquals(
            "Context cleared",
            GoatBotSessionCleared.dividerLabel("session_cleared:user_clear:2"),
        )
        assertEquals(
            "session_cleared:bot_session_reset:9",
            GoatBotSessionCleared.entryId("bot_session_reset", 9L),
        )
        assertEquals(
            "session_cleared:user_clear:4",
            GoatBotSessionCleared.entryId("user_clear", 4L),
        )

        // Divider breaks message grouping between prior and subsequent bot messages
        val rows = GoatBotTimeline.build(
            entries = listOf(
                GoatBotEntry.Bot("b1", "Before reset", 1_000L),
                GoatBotEntry.Event("session_cleared:bot_session_reset:2", "Bot session reset", 2_000L),
                GoatBotEntry.Bot("b2", "After reset", 3_000L),
            ),
            zone = ZoneOffset.UTC,
            nowMillis = 4_000L,
            locale = Locale.US,
        )
        val items = rows.filterIsInstance<GoatBotChatRow.Item>()
        assertEquals(listOf("b1", "session_cleared:bot_session_reset:2", "b2"), items.map { it.entry.id })
        assertEquals(GoatBotGroupPosition.SINGLE, items[0].position)
        assertEquals(GoatBotGroupPosition.SINGLE, items[1].position)
        assertEquals(GoatBotGroupPosition.SINGLE, items[2].position)
    }

    @Test
    fun s1_13_resetSessionSendsClearSessionWithBotSessionResetReasonAndProjectsDivider() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, "env-hub" to "Mac Studio")
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        val hubSocket = connectHost(bridge, "env-hub", helloNodeId = "env-hub", label = "Mac Studio")
        emitBotReady(bridge, "env-hub", hubSocket, botId = "goat", name = "GOAT", threadId = "thr-bot-main")
        runCurrent()

        var includeResetLine = false
        bridge.rpcResponder = { req ->
            when (req.method) {
                "read_page" -> {
                    val lines = JSONArray()
                        .put(
                            JSONObject()
                                .put("seq", 1)
                                .put("type", "item.completed")
                                .put("at", "2026-12-21T10:00:00Z")
                                .put(
                                    "item",
                                    JSONObject()
                                        .put("id", "u1")
                                        .put("type", "user_message")
                                        .put("text", "Hello bot"),
                                ),
                        )
                        .put(
                            JSONObject()
                                .put("seq", 2)
                                .put("type", "session.cleared")
                                .put("reason", "user_clear")
                                .put("at", "2026-12-21T10:01:00Z"),
                        )
                    if (includeResetLine) {
                        lines.put(
                            JSONObject()
                                .put("seq", 3)
                                .put("type", "session.cleared")
                                .put("reason", "bot_session_reset")
                                .put("at", "2026-12-21T10:02:00Z"),
                        )
                    }
                    true to JSONObject().put("lines", lines).put("hasMore", false).toString()
                }
                "clear_session" -> {
                    includeResetLine = true
                    true to JSONObject()
                        .put(
                            "sessionCleared",
                            JSONObject()
                                .put("threadId", "thr-bot-main")
                                .put("seq", 3)
                                .put("reason", "bot_session_reset"),
                        )
                        .toString()
                }
                else -> true to "{}"
            }
        }

        val service = client.goatBotFull("goat", "env-hub")
        val loaded = service.loadSnapshot() as M4CResult.Success
        assertTrue(loaded.value.canResetSession)
        assertTrue(
            "read_page must project session.cleared(user_clear) line",
            loaded.value.entries.any { it is GoatBotEntry.Event && it.id == "session_cleared:user_clear:2" && it.text == "Context cleared" },
        )

        val reset = service.resetSession() as M4CResult.Success
        val clearRpc = bridge.sentRpcs.lastOrNull { it.method == "clear_session" }
        assertTrue("resetSession must send clear_session RPC (not bot_chat_tab)", clearRpc != null)
        assertTrue("resetSession must NOT call bot_chat_tab", bridge.sentRpcs.none { it.method == "bot_chat_tab" })
        val params = JSONObject(clearRpc!!.paramsJson)
        assertEquals("thr-bot-main", params.getString("threadId"))
        assertEquals("bot_session_reset", params.getString("reason"))

        // Prior transcript stays intact and new Bot session reset divider appears after it
        assertTrue(reset.value.entries.any { it is GoatBotEntry.User && it.text == "Hello bot" })
        assertTrue(
            reset.value.entries.any {
                it is GoatBotEntry.Event &&
                    it.id == "session_cleared:bot_session_reset:3" &&
                    it.text == "Bot session reset"
            },
        )
    }

    @Test
    fun s1_13_slashClearCommandInViewModelRoutesThroughResetSession() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, "env-hub" to "Mac Studio")
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        val hubSocket = connectHost(bridge, "env-hub", helloNodeId = "env-hub", label = "Mac Studio")
        emitBotReady(bridge, "env-hub", hubSocket, botId = "goat", name = "GOAT", threadId = "thr-bot-slash")
        runCurrent()

        bridge.rpcResponder = { req ->
            when (req.method) {
                "read_page" -> true to JSONObject().put("lines", JSONArray()).put("hasMore", false).toString()
                "clear_session" -> true to JSONObject()
                    .put("sessionCleared", JSONObject().put("threadId", "thr-bot-slash").put("seq", 7).put("reason", "bot_session_reset"))
                    .toString()
                else -> true to "{}"
            }
        }

        val vm = GoatBotFullViewModel(service = client.goatBotFull("goat", "env-hub"))
        vm.load()
        advanceUntilIdle()
        vm.updateComposer("/clear")
        vm.send()
        advanceUntilIdle()

        val clearRpc = bridge.sentRpcs.lastOrNull { it.method == "clear_session" }
        assertTrue("/clear must trigger clear_session RPC", clearRpc != null)
        assertEquals("bot_session_reset", JSONObject(clearRpc!!.paramsJson).getString("reason"))
        assertEquals("", vm.uiState.value.composerText)
        assertTrue(
            vm.uiState.value.snapshot!!.entries.any {
                it is GoatBotEntry.Event && it.id == "session_cleared:bot_session_reset:7"
            },
        )
    }

    @Test
    fun b18Bot01_offlinePairedHubBlocksCreateBotWithExactRnMessage() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, "env-sec" to "MacBook Air", "env-hub" to "Mac Studio")
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        val secSocket = connectHost(bridge, "env-sec", helloNodeId = "node-sec", label = "MacBook Air")
        val hubSocket = connectHost(bridge, "env-hub", helloNodeId = "node-hub", label = "Mac Studio")
        emitBotReady(bridge, "env-sec", secSocket)
        emitBotReady(bridge, "env-hub", hubSocket)
        val poolOwner = JSONObject()
            .put("clusterId", "cls-1")
            .put("generation", "5")
            .put("rosterRevision", "9")
            .put("nodeId", "node-hub")
            .put("phase", "ready")
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put("poolOwner", poolOwner)
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "node-hub"))
                .toString(),
        )
        // Take the directly paired Hub offline.
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-hub",
                socketId = hubSocket,
                connected = false,
                attachmentEpoch = 1L,
                revision = 2L,
            ),
        )
        runCurrent()

        val availability = client.botCreationAvailability("env-sec")
        assertFalse(availability.canCreate)
        assertEquals(PoolBotCreationTarget.Offline("Mac Studio"), availability.poolTarget)
        assertEquals("Mac Studio is offline.", availability.reason)
        val createRes = client.createBot("env-sec", "Docs Bot", "Docs", "bean", "req-offline-hub")
        assertTrue(createRes is CoreValueResult.Failure)
        assertTrue(bridge.sentRpcs.none { it.method == "create_bot" })
    }

    @Test
    fun s1_13_remoteHubDisablesResetSessionAndRefusesClearSessionRpc() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, "env-sec" to "MacBook Air")
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        val secSocket = connectHost(bridge, "env-sec", helloNodeId = "node-sec", label = "MacBook Air")
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "3")
                        .put("rosterRevision", "7")
                        .put("nodeId", "node-remote-hub")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("main", "goat")),
                )
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "node-remote-hub"))
                .toString(),
        )
        runCurrent()

        val service = client.goatBotFull("goat", "env-sec")
        val loaded = service.loadSnapshot() as M4CResult.Success
        assertFalse("Remote Hub route must disable canResetSession", loaded.value.canResetSession)
        val reset = service.resetSession()
        assertTrue("Remote Hub resetSession must fail cleanly", reset is M4CResult.Failure)
        assertTrue("No clear_session RPC on remote Hub", bridge.sentRpcs.none { it.method == "clear_session" })
    }

    @Test
    fun b18Bot01_p1Regressions_secondaryMissingPoolMainAndHubGenerationMismatchAndRemoteSheetOpen() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, "env-sec" to "MacBook Air", "env-hub" to "Mac Studio")
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        val secSocket = connectHost(bridge, "env-sec", helloNodeId = "node-sec", label = "MacBook Air")
        val hubSocket = connectHost(bridge, "env-hub", helloNodeId = "node-hub", label = "Mac Studio")
        emitBotReady(bridge, "env-sec", secSocket, botId = "goat", name = "Sec Bot", threadId = "thr-sec")
        emitBotReady(bridge, "env-hub", hubSocket, botId = "goat", name = "Hub Bot", threadId = "thr-hub")

        // P1-2: Pool secondary with ready poolOwner but MISSING poolMain must resolve to Waiting (not Ready).
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "5")
                        .put("rosterRevision", "9")
                        .put("nodeId", "node-hub")
                        .put("phase", "ready"),
                )
                .toString(),
        )
        runCurrent()

        val missingMainAvail = client.botCreationAvailability("env-sec")
        assertFalse(missingMainAvail.canCreate)
        assertEquals(PoolBotCreationTarget.Waiting, missingMainAvail.poolTarget)
        assertEquals("Finding your default machine…", missingMainAvail.reason)

        // P1-2: Pool secondary with mismatched poolMain.nodeId must also resolve to Waiting.
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "5")
                        .put("rosterRevision", "9")
                        .put("nodeId", "node-hub")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("main", "goat")),
                )
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "node-other"))
                .toString(),
        )
        runCurrent()
        assertEquals(PoolBotCreationTarget.Waiting, client.botCreationAvailability("env-sec").poolTarget)

        // P1-4: Direct Hub with mismatched generation must NOT be treated as agreeing for direct route!
        bridge.emitInboundFrame(
            "env-sec",
            secSocket,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "5")
                        .put("rosterRevision", "9")
                        .put("nodeId", "node-hub")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("main", "goat")),
                )
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "node-hub"))
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-hub",
            hubSocket,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "4")
                        .put("rosterRevision", "9")
                        .put("nodeId", "node-hub")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("main", "goat")),
                )
                .toString(),
        )
        runCurrent()
        val staleHubRoute = LiveGoatBotFullSupport.resolveRoute("goat", "env-sec", client.runtime)
        assertTrue(
            "Mismatched generation between secondary and direct Hub must not bypass agreement",
            staleHubRoute.isRemoteHub,
        )

        // P1-3: Opening New Bot on a remote/unpaired Hub opens the sheet with the Hub message
        // (instead of a false permission alert) and createProfile navigates to the resolved Hub env.
        bridge.emitInboundFrame(
            "env-hub",
            hubSocket,
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "5")
                        .put("rosterRevision", "9")
                        .put("nodeId", "node-hub")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("main", "goat")),
                )
                .toString(),
        )
        runCurrent()
        val openedBots = mutableListOf<Pair<String?, String?>>()
        val openedThreads = mutableListOf<Pair<String, String>>()
        val tabState = BotsTabState(
            client = client,
            storage = InMemoryFleetKeyValueStore(),
            scope = backgroundScope,
            onOpenPairing = {},
            onOpenBot = { botId, envId -> openedBots.add(botId to envId) },
            appIsActive = { true },
            onOpenThread = { envId, tid -> openedThreads.add(envId to tid) },
            canOpenThread = { true },
        )
        tabState.updateVisibility(true)
        val blockedRoster = client.botRoster.value.copy(
            environmentId = "env-sec",
            phase = BotRosterPhase.READY,
            connected = true,
            canCreate = false,
        )
        tabState.openNewBot(client.workspace.value, blockedRoster)
        assertNull("Pool target must open sheet instead of false permission alert", tabState.alert)
        assertEquals("env-hub", tabState.newBotOn)
    }
}
