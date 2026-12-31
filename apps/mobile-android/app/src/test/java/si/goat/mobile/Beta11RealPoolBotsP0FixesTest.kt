package si.goat.mobile

import si.goat.mobile.testsupport.InMemorySecretStore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.test.StandardTestDispatcher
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
import si.goat.mobile.core.auth.CloudAuthHttpTransport
import si.goat.mobile.core.auth.CloudHttpResponse
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RpcScopeIdCompactor
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.bots.BotTapAction
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.botTapAction
import si.goat.mobile.features.bots.chat.GoatBotAvailability
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotLoadState
import si.goat.mobile.features.bots.chat.UnconfiguredGoatBotFullService
import si.goat.mobile.features.bots.tab.BotsTabState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import java.net.URI
import java.net.URLDecoder
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicInteger

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta11RealPoolBotsP0FixesTest {


    private val mainDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(mainDispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private class InMemoryFleetStore : FleetKeyValueStore {
        private val map = LinkedHashMap<String, String>()
        override fun get(key: String): String? = map[key]
        override fun put(key: String, value: String) {
            map[key] = value
        }
    }

    private fun seedHosts(
        store: InMemorySecretStore,
        vararg hosts: Triple<String, String, List<String>>,
    ) {
        val arr = JSONArray()
        for ((envId, label, direct) in hosts) {
            arr.put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", label)
                    .put("nodeId", "pen-node-$envId")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                    .put("deviceId", "dev-$envId")
                    .put("relays", JSONArray().put("wss://relay.example.test"))
                    .put("direct", JSONArray(direct)),
            )
        }
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, arr.toString())
    }

    private fun botFrame(
        botId: String,
        name: String,
        role: String = "main",
        sessionThreadId: String = "thr-$botId",
        subId: String = "sub-ws:cards",
    ): String = JSONObject()
        .put("type", "bot_changed")
        .put("subId", subId)
        .put(
            "bot",
            JSONObject()
                .put("botId", botId)
                .put("role", role)
                .put("name", name)
                .put("purpose", "Assistant")
                .put("sessionThreadId", sessionThreadId)
                .put("face", JSONObject().put("shape", if (role == "main") "goat" else "cat").put("color", "#64748B").put("goat", role == "main"))
                .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4")),
        )
        .toString()

    private fun connectHost(
        bridge: FakeNativeClientBridge,
        envId: String,
        socketId: String,
        epoch: Long = 1L,
        helloNodeId: String = envId,
        label: String = envId,
    ) {
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = socketId,
                connected = true,
                attachmentEpoch = epoch,
                revision = epoch,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", helloNodeId)
                .put("label", label)
                .put("hello", JSONObject().put("nodeId", helloNodeId))
                .toString(),
        )
    }

    // -------------------------------------------------------------------------
    // P0-1: Scoped Bot Identity on Chat Open
    // -------------------------------------------------------------------------

    @Test
    fun p0_1_botTapActionAndBotsTabAlwaysCarryCanonicalOwningEnvironmentForMainAndMemberBots() = runTest {
        val mainBot = BotRosterEntry(id = "goat", name = "GOAT", isMain = true, hasSession = true)
        val memberBot = BotRosterEntry(id = "bot-reviewer", name = "Reviewer", isMain = false, hasSession = true)

        assertEquals(
            "Main bot tap MUST carry canonical botId and owning environmentId",
            BotTapAction.Open("goat", "env-studio-hub"),
            botTapAction(mainBot, null, "env-studio-hub"),
        )
        assertEquals(
            "Member bot with session MUST still carry owning environmentId",
            BotTapAction.Open("bot-reviewer", "env-studio-hub"),
            botTapAction(memberBot, null, "env-studio-hub"),
        )

        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, Triple("env-studio-hub", "Mac Studio", emptyList()))
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        val opened = mutableListOf<Pair<String?, String?>>()
        val tabState = BotsTabState(
            client = client,
            storage = InMemoryFleetStore(),
            scope = backgroundScope,
            onOpenPairing = {},
            onOpenBot = { botId, envId -> opened.add(botId to envId) },
            appIsActive = { true },
        )
        val roster = BotRosterSnapshot(
            entries = listOf(mainBot, memberBot),
            phase = BotRosterPhase.READY,
            environmentId = "env-studio-hub",
            computerLabel = "Mac Studio",
            connected = true,
        )

        tabState.openBot(mainBot, roster)
        tabState.openBot(memberBot, roster)
        assertEquals(listOf("goat" to "env-studio-hub", "bot-reviewer" to "env-studio-hub"), opened)
    }

    @Test
    fun p0_1_resolveRouteMatchesPhysicalBotIdsAndLocalPoolHubNodeId() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(
            store,
            Triple("env-hub", "Mac Studio", emptyList()),
            Triple("env-sec", "MacBook Air", emptyList()),
        )
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        connectHost(bridge, "env-hub", "pen-env-hub-1", helloNodeId = "node-hub-uuid", label = "Mac Studio")
        connectHost(bridge, "env-sec", "pen-env-sec-2", helloNodeId = "node-sec-uuid", label = "MacBook Air")
        runCurrent()

        // Hub emits host_status with poolOwner.nodeId == helloNodeId ("node-hub-uuid") and poolMain omitted (null).
        bridge.emitInboundFrame(
            "env-hub",
            "pen-env-hub-1",
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "5")
                        .put("rosterRevision", "11")
                        .put("nodeId", "node-hub-uuid")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("studio/reviewer", "bot-rev-1")),
                )
                .toString(),
        )
        runCurrent()

        // Directly paired Pool Hub whose envId != helloNodeId MUST resolve locally (NOT as a remote relay!).
        val hubRoute = LiveGoatBotFullSupport.resolveRoute("goat", "env-hub", client.runtime)
        assertFalse("Directly-paired Pool Hub must not route as remote", hubRoute.isRemoteHub)
        assertEquals("env-hub", hubRoute.transportEnvId)
        assertEquals("env-hub", hubRoute.targetNodeId)

        // Secondary host pointing at remote/hub poolOwner with physical bot id in roster.values must route to Pool Hub.
        bridge.emitInboundFrame(
            "env-sec",
            "pen-env-sec-2",
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-1")
                        .put("generation", "5")
                        .put("rosterRevision", "11")
                        .put("nodeId", "remote-hub-99")
                        .put("phase", "ready")
                        .put("roster", JSONObject().put("studio/reviewer", "bot-rev-1")),
                )
                .toString(),
        )
        runCurrent()

        val memberRoute = LiveGoatBotFullSupport.resolveRoute("bot-rev-1", "env-sec", client.runtime)
        assertTrue("Secondary must route physical bot id listed in poolOwner.roster values to Pool Hub", memberRoute.isRemoteHub)
        assertEquals("remote-hub-99", memberRoute.targetNodeId)
    }

    // -------------------------------------------------------------------------
    // P0-2: Raft Pool Secondary Skip & Scoped Dedup
    // -------------------------------------------------------------------------

    @Test
    fun p0_2_poolSecondaryNeverPollutesWorkspaceBotsOrOverwritesPoolHubGoat() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(
            store,
            Triple("env-hub", "Mac Studio Hub", emptyList()),
            Triple("env-sec", "MacBook Air Secondary", emptyList()),
        )
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        connectHost(bridge, "env-hub", "pen-env-hub-1", helloNodeId = "node-hub", label = "Mac Studio Hub")
        connectHost(bridge, "env-sec", "pen-env-sec-2", helloNodeId = "node-sec", label = "MacBook Air Secondary")
        runCurrent()

        // Hub is Pool Owner (poolMain omitted on owner); Secondary points to node-hub.
        bridge.emitInboundFrame(
            "env-hub",
            "pen-env-hub-1",
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-pool")
                        .put("generation", "2")
                        .put("rosterRevision", "4")
                        .put("nodeId", "node-hub")
                        .put("phase", "ready"),
                )
                .toString(),
        )
        // Secondary emits a stale local "goat" BEFORE its host_status arrives, then host_status marks it secondary!
        bridge.emitInboundFrame("env-sec", "pen-env-sec-2", botFrame("goat", "Stale Secondary GOAT", sessionThreadId = "thr-sec-stale"))
        bridge.emitInboundFrame("env-sec", "pen-env-sec-2", JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString())
        bridge.emitInboundFrame("env-hub", "pen-env-hub-1", botFrame("goat", "Real Pool Hub GOAT", sessionThreadId = "thr-hub-main"))
        bridge.emitInboundFrame("env-hub", "pen-env-hub-1", JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString())
        runCurrent()

        bridge.emitInboundFrame(
            "env-sec",
            "pen-env-sec-2",
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-pool")
                        .put("generation", "2")
                        .put("rosterRevision", "4")
                        .put("nodeId", "node-hub")
                        .put("phase", "ready"),
                )
                .put("poolMain", JSONObject().put("botId", "goat").put("nodeId", "node-hub"))
                .toString(),
        )
        // Even a subsequent bot_changed on the secondary MUST be skipped from workspace.bots!
        bridge.emitInboundFrame("env-sec", "pen-env-sec-2", botFrame("goat", "Secondary Hijack GOAT", sessionThreadId = "thr-sec-hijack"))
        runCurrent()

        val bots = client.workspace.value.bots
        assertEquals("Pool Secondary must be skipped; only Pool Hub GOAT should remain", 1, bots.size)
        assertEquals("Real Pool Hub GOAT", bots.single().name)
        assertEquals("env-hub", bots.single().rosterEnvironmentId)
        assertEquals("thr-hub-main", bots.single().sessionThreadId)

        // Independent non-secondary host with its own "goat" MUST coexist via scoped (envId, botId) dedup!
        connectHost(bridge, "env-solo", "pen-env-solo-3", helloNodeId = "node-solo", label = "Solo Mac")
        bridge.emitInboundFrame("env-solo", "pen-env-solo-3", botFrame("goat", "Solo Mac GOAT", sessionThreadId = "thr-solo-main"))
        bridge.emitInboundFrame("env-solo", "pen-env-solo-3", JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString())
        runCurrent()
        val scopedBots = client.workspace.value.bots
        assertEquals("Scoped (envId, botId) dedup must preserve both non-secondary GOAT bots", 2, scopedBots.size)
        assertTrue(scopedBots.any { it.rosterEnvironmentId == "env-hub" && it.name == "Real Pool Hub GOAT" })
        assertTrue(scopedBots.any { it.rosterEnvironmentId == "env-solo" && it.name == "Solo Mac GOAT" })
    }

    // -------------------------------------------------------------------------
    // P0-3: 20-Host Fleet goatBotHome Non-Blocking & Bot Chat Auto-Recovery
    // -------------------------------------------------------------------------

    @Test
    fun p0_3_twentyHostFleetWithOneLaggingPeerNeverBlocksBotRosterOrTrapsBotChat() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val twentyHosts = (1..20).map { i ->
            Triple("env-host-$i", "Host $i", emptyList<String>())
        }.toTypedArray()
        seedHosts(store, *twentyHosts)
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        // Connect all 20 hosts; host-1 is active & lagging (NO settings, NO bot_changed, NO cards_caught_up).
        // Hosts 2..20 deliver their bots (and only some deliver settings).
        for (i in 1..20) {
            val envId = "env-host-$i"
            val sockId = "pen-$envId-$i"
            connectHost(bridge, envId, sockId, label = "Host $i")
            if (i >= 2) {
                bridge.emitInboundFrame(envId, sockId, botFrame("goat", "GOAT on Host $i", sessionThreadId = "thr-goat-$i"))
                bridge.emitInboundFrame(envId, sockId, JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString())
            }
        }
        runCurrent()

        assertTrue("19 ready hosts must populate workspace.bots even when host-1 lags without settings", client.workspace.value.bots.size == 19)
        val rosterSnap = client.botRoster.value
        assertEquals("Bots tab must not trap on lagging host-1 when 19 peers have bots ready", BotRosterPhase.READY, rosterSnap.phase)
        assertTrue("Bots tab must surface live bots from a ready peer", rosterSnap.entries.isNotEmpty())
        assertFalse("1 lagging peer out of 20 must NOT leave ready roster reading=true", rosterSnap.reading)
        assertFalse("1 lagging peer out of 20 must NOT block workspace-wide syncing", client.runtime.frames.botRoster.isBotsSyncing(null))

        // GoatBotFullViewModel opened while host/bot is initially unavailable MUST auto-recover when updates arrive!
        val updates = MutableSharedFlow<Unit>(extraBufferCapacity = 4)
        val loadCalls = AtomicInteger(0)
        var recovered = false
        val fakeService = object : GoatBotFullService by UnconfiguredGoatBotFullService() {
            override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> {
                loadCalls.incrementAndGet()
                return if (!recovered) {
                    M4CResult.Failure(M4CServiceError.Offline("This bot isn't available."))
                } else {
                    M4CResult.Success(
                        GoatBotFullSnapshot(
                            botName = "GOAT",
                            machineName = "Host 2",
                            isOnline = true,
                            entries = listOf(GoatBotEntry.Bot("m1", "Hello from Host 2", 1_000L)),
                            routines = emptyList(),
                            availability = GoatBotAvailability.READY,
                            environmentId = "env-host-2",
                            activeThreadId = "thr-goat-2",
                        ),
                    )
                }
            }

            override suspend fun refreshFromLocalState(): M4CResult<GoatBotFullSnapshot> = loadSnapshot()
            override fun observeUpdates() = updates
        }

        val vm = GoatBotFullViewModel(service = fakeService)
        vm.load()
        runCurrent()
        assertTrue("Initial load fails while host is unavailable", vm.uiState.value.loadState is GoatBotLoadState.Failed)

        recovered = true
        updates.tryEmit(Unit)
        runCurrent()
        assertTrue("Bot chat MUST auto-retry and recover when live updates arrive instead of staying trapped", vm.uiState.value.loadState is GoatBotLoadState.Loaded)
        assertEquals("GOAT", vm.uiState.value.snapshot?.botName)
        assertTrue("Expected retry load after live update", loadCalls.get() >= 2)
    }

    // -------------------------------------------------------------------------
    // P0-4: poolMain == null on Pool Owner + Remote Pool Hub list_bots Timeout/Retry & Syncing Guard
    // -------------------------------------------------------------------------

    @Test
    fun p0_4_poolOwnerWithNullPoolMainParsesAndRemotePoolHubListBotsHydratesWithWanTimeoutAndRetry() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, Triple("env-sec", "MacBook Air", emptyList()))

        val listBotsAttempts = AtomicInteger(0)
        bridge.rpcResponder = { rpc ->
            if (rpc.method == "list_bots") {
                val attempt = listBotsAttempts.incrementAndGet()
                if (attempt == 1) {
                    false to JSONObject().put("error", "transient WAN timeout").toString()
                } else {
                    true to JSONObject().put(
                        "bots",
                        JSONArray().put(
                            JSONObject()
                                .put("botId", "goat")
                                .put("role", "main")
                                .put("name", "Remote Pool Hub GOAT")
                                .put("purpose", "Pooled brain")
                                .put("sessionThreadId", "thr-remote-hub-main")
                                .put("face", JSONObject().put("shape", "goat").put("color", "#64748B").put("goat", true))
                                .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus-4")),
                        ),
                    ).toString()
                }
            } else {
                true to JSONObject().put("ok", true).toString()
            }
        }

        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()

        connectHost(bridge, "env-sec", "pen-env-sec-1", helloNodeId = "node-sec", label = "MacBook Air")
        runCurrent()

        // 1) Verify poolOwner parses cleanly when poolMain is omitted/null (per bot.rs:697 on Pool Owner).
        bridge.emitInboundFrame(
            "env-sec",
            "pen-env-sec-1",
            JSONObject()
                .put("type", "host_status")
                .put("contractsVersion", 2)
                .put(
                    "poolOwner",
                    JSONObject()
                        .put("clusterId", "cls-wan")
                        .put("generation", "8")
                        .put("rosterRevision", "15")
                        .put("nodeId", "hub-remote-studio")
                        .put("phase", "ready"),
                )
                .toString(),
        )
        // Secondary also sends empty cards_caught_up while remote Pool Hub list_bots is still retrying!
        bridge.emitInboundFrame(
            "env-sec",
            "pen-env-sec-1",
            JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString(),
        )
        runCurrent()

        val status = client.runtime.frames.fleetState.hostStatus("env-sec")
        assertNotNull("poolOwner MUST parse cleanly even when poolMain == null", status?.poolOwner)
        assertEquals("hub-remote-studio", status?.poolOwner?.nodeId)
        assertEquals(null, status?.poolMain)

        // Immediately triggered remote Pool Hub list_bots with >= 10s WAN timeout!
        val firstListBots = bridge.sentRpcs.firstOrNull { it.method == "list_bots" }
        assertNotNull("host_status with remote poolOwner MUST immediately trigger list_bots { machine }", firstListBots)
        assertTrue(
            "Remote Pool Hub list_bots MUST use >= 10s WAN timeout (got ${firstListBots?.timeoutMs})",
            (firstListBots?.timeoutMs ?: 0L) >= 10_000L,
        )
        assertEquals("hub-remote-studio", JSONObject(firstListBots!!.paramsJson).getJSONObject("machine").getString("nodeId"))

        // While retrying after attempt 1 failure, isBotsSyncing MUST remain true & roster stays PENDING!
        assertTrue(
            "Must keep isBotsSyncing = true while remote Pool Hub list_bots is retrying",
            client.runtime.frames.botRoster.isBotsSyncing("hub-remote-studio"),
        )
        assertEquals(
            "Bots tab must stay PENDING (not empty READY) until remote Pool Hub resolves",
            BotRosterPhase.PENDING,
            client.botRoster.value.phase,
        )

        // Advance past retry backoff -> attempt 2 succeeds and publishes real remote Pool Hub bots!
        advanceTimeBy(3_500L)
        runCurrent()

        assertTrue("Expected bounded retry on transient list_bots failure", listBotsAttempts.get() >= 2)
        assertFalse("Syncing clears once remote Pool Hub resolves", client.runtime.frames.botRoster.isBotsSyncing("hub-remote-studio"))
        val hydrated = client.botRoster.value
        assertEquals(BotRosterPhase.READY, hydrated.phase)
        assertEquals("hub-remote-studio", hydrated.environmentId)
        assertEquals("Remote Pool Hub GOAT", hydrated.entries.single().name)
    }

    // -------------------------------------------------------------------------
    // P0-5: Reconnect Epoch Race + Compact scopeId < 256B + Sub Error Handling + Cloud Re-Login
    // -------------------------------------------------------------------------

    @Test
    fun p0_5_reconnectEpochNeverDispatchesStaleEpochOneAndCompactsLongScopeIdsUnder128Bytes() = runTest {
        // Part A: UniFFINativeClientBridge onOpen -> attachSocket -> recordAttachmentEpoch ordering.
        val recordedSubCalls = mutableListOf<Triple<String, String, Long>>()
        val currentAttachEpoch = AtomicInteger(0)
        val fakeSession = object : si.goat.mobile.core.ffi.NativeClientFfiSession {
            override fun attachSocket(environmentId: String, socketId: String, nowMs: Long): Long =
                currentAttachEpoch.incrementAndGet().toLong()

            override fun subscribeStream(
                compactScopeId: String,
                environmentId: String,
                socketId: String,
                attachmentEpoch: Long,
                topic: String,
                paramsJson: String?,
                cursor: String?,
                sendViaPen: Boolean,
            ): si.goat.mobile.core.ffi.NativeRpcOutboundFrame {
                recordedSubCalls.add(Triple(compactScopeId, socketId, attachmentEpoch))
                return si.goat.mobile.core.ffi.NativeRpcOutboundFrame(
                    environmentId = environmentId,
                    socketId = socketId,
                    attachmentEpoch = attachmentEpoch,
                    requestId = null,
                    clientRequestId = null,
                    subscriptionId = "sub-$compactScopeId",
                    payloadJson = """{"type":"subscribe_cards"}""",
                )
            }

            override fun subscribeWake(callbackExecutor: Executor, onWake: (Long, Long) -> Unit): Long = 0L
            override fun unsubscribeWake(subscriptionId: Long): Boolean = false
            override fun drainChanges(byteBudget: Long): si.goat.mobile.core.ffi.NativeChangeBatch =
                si.goat.mobile.core.ffi.NativeChangeBatch(0L, emptyList(), false, 0L)
            override fun setActiveSurface(surface: si.goat.mobile.core.ffi.NativeClientSurface, nowMs: Long) = Unit
            override fun activeMarkdownText(): String? = null
            override fun activeMarkdownTextForThread(environmentId: String, threadId: String): String? = null
            override fun shellSummary(): si.goat.mobile.core.ffi.NativeShellSummaryRecord? = null
            override fun openPenSocket(environmentId: String, options: si.goat.mobile.core.ffi.PenOpenSocketRequest, dispatcher: UniFFIPenSocketProxy.Dispatcher, nowMs: Long) = Unit
            override fun onSocketClosed(environmentId: String, socketId: String, attachmentEpoch: Long, closeCode: Int?, reason: String, nowMs: Long) = Unit
            override fun closePenSocket(socketId: String, code: Int, reason: String) = Unit
            override fun sendRpcRequest(environmentId: String, method: String, paramsJson: String, socketId: String, attachmentEpoch: Long, clientRequestId: String?, timeoutMs: Long?, sendViaPen: Boolean, nowMs: Long): si.goat.mobile.core.ffi.NativeRpcOutboundFrame = error("unused")
            override fun cancelRpcRequest(requestId: String): Boolean = false
            override fun unsubscribeStream(socketId: String, subscriptionId: String, sendViaPen: Boolean): si.goat.mobile.core.ffi.NativeRpcOutboundFrame? = null
            override fun sendRawTextFrame(socketId: String, payloadJson: String) = Unit
            override fun ingestRawFrame(environmentId: String, socketId: String, attachmentEpoch: Long, rawJson: String, nowMs: Long) = Unit
            override fun compiledRelays(): List<String> = emptyList()
            override fun newPenIdentity(): si.goat.mobile.core.ffi.PenPhoneIdentityRecord = error("unused")
            override fun identityFromNoiseKey(noiseKeyB64: String): si.goat.mobile.core.ffi.PenPhoneIdentityRecord = error("unused")
            override fun pairOpen(dial: si.goat.mobile.core.ffi.PenPairingDialRequest, inviteSecretB64: String): si.goat.mobile.core.ffi.PenPairingOpenedRecord = error("unused")
            override fun pairRequest(pairingId: String, method: String, path: String, body: String, timeoutMs: Long): si.goat.mobile.core.ffi.PenPairingHttpResponse = error("unused")
            override fun pairClose(pairingId: String) = Unit
            override fun startDeviceLogin(noiseKeyB64: String, loginUrl: String, provider: String, deviceName: String, timeoutMs: Long): String = error("unused")
            override fun pollDeviceToken(noiseKeyB64: String, loginUrl: String, deviceCode: String, timeoutMs: Long): String = error("unused")
            override fun requestAccountPhoneAdmit(dial: si.goat.mobile.core.ffi.PenPairingDialRequest, assertionJson: String, deviceName: String, platform: String): String = error("unused")
            override fun registerPushDevice(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, platform: String, pushToken: String, environment: String, entitlement: String, timeoutMs: Long): Boolean = true
            override fun unregisterPushDevice(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, entitlement: String, timeoutMs: Long) = Unit
            override fun enqueueOutboxMessage(entryId: String, clientRequestId: String, environmentId: String, threadId: String, payloadJson: String, nowMs: Long, kind: si.goat.mobile.core.ffi.NativeOutboxKind): Boolean = true
            override fun takeReadyOutboxEntries(environmentId: String, socketGeneration: Long, nowMs: Long, maxEntries: Int): List<si.goat.mobile.core.ffi.NativeOutboxEntryRecord> = emptyList()
            override fun onOutboxSocketReconnected(environmentId: String, newSocketGeneration: Long, nowMs: Long): List<si.goat.mobile.core.ffi.NativeOutboxEntryRecord> = emptyList()
            override fun ackOutboxDelivered(clientRequestId: String, nowMs: Long) = Unit
            override fun recordOutboxFailure(clientRequestId: String, socketGeneration: Long, error: String, permanent: Boolean, nowMs: Long) = Unit
            override fun retryOutboxEntry(entryId: String, nowMs: Long): Boolean = false
            override fun cancelOutboxEntry(entryId: String, nowMs: Long): Boolean = false
            override fun listOutboxEntries(environmentId: String?): List<si.goat.mobile.core.ffi.NativeOutboxEntryRecord> = emptyList()
            override fun queryShellCards(environmentId: String?, limit: Int): List<si.goat.mobile.core.ffi.NativeShellCardRecord> = emptyList()
            override fun listActivityItems(nowMs: Long): List<si.goat.mobile.core.ffi.NativeActivityItemRecord> = emptyList()
            override fun clearVolatileCache() = Unit
            override fun willResignActive(nowMs: Long): si.goat.mobile.core.ffi.NativeLifecycleReport = si.goat.mobile.core.ffi.NativeLifecycleReport(1L)
            override fun quiesceAndClose(deadlineMs: Long, nowMs: Long): si.goat.mobile.core.ffi.NativeQuiesceReport = si.goat.mobile.core.ffi.NativeQuiesceReport(0, 0, true)
            override fun didEnterBackground(nowMs: Long): si.goat.mobile.core.ffi.NativeQuiesceReport = si.goat.mobile.core.ffi.NativeQuiesceReport(0, 0, true)
            override fun backgroundTimeExpiring(nowMs: Long): si.goat.mobile.core.ffi.NativeQuiesceReport = si.goat.mobile.core.ffi.NativeQuiesceReport(0, 0, true)
            override fun resumeWrites(nowMs: Long): si.goat.mobile.core.ffi.NativeLifecycleReport = si.goat.mobile.core.ffi.NativeLifecycleReport(1L)
            override fun trimMemory(keepActiveSurface: Boolean): si.goat.mobile.core.ffi.NativeTrimReport = si.goat.mobile.core.ffi.NativeTrimReport(0L, 0, 0, true)
            override fun shutdown(nowMs: Long): si.goat.mobile.core.ffi.NativeQuiesceReport = si.goat.mobile.core.ffi.NativeQuiesceReport(0, 0, true)
            override fun ffiMetrics(): si.goat.mobile.core.ffi.FfiBoundaryMetricsSnapshot = si.goat.mobile.core.ffi.FfiBoundaryMetricsSnapshot()
        }
        val directExec = Executor { it.run() }
        val uBridge = UniFFINativeClientBridge.createForTest(session = fakeSession)
        val dispatcherProxy = UniFFIPenSocketProxy.Dispatcher(
            environmentId = "env-1",
            callbackExecutor = directExec,
            onAttach = { sockId, ts -> uBridge.attachSocket("env-1", sockId, ts) },
            onIngest = { _, _, _, _ -> },
            onSendRaw = { _, _ -> },
            onClosed = { _, _, _, _, _, _ -> },
            onInboundFrame = { _, _ -> },
        )
        dispatcherProxy.onOpen("pen-env-1-1", "DIRECT")
        dispatcherProxy.onOpen("pen-env-1-2", "DIRECT")
        assertEquals(2, currentAttachEpoch.get())
        assertEquals(2L, uBridge.recordedAttachmentEpoch("env-1", "pen-env-1-2"))

        // Part B: LiveGoatCoreClientRuntimeSocketLifecycle reconnect + compact scopeId <= 128B + error handling.
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val fakeBridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, Triple("env-1", "Mac Studio", emptyList()))
        val client = LiveGoatCoreClient(PenChannel.DEV, fakeBridge, store, dispatcher)
        runCurrent()

        // Socket 1 connects at epoch 1, then closes.
        connectHost(fakeBridge, "env-1", "pen-env-1-1", epoch = 1L, label = "Mac Studio")
        runCurrent()
        fakeBridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-1",
                socketId = "pen-env-1-1",
                connected = false,
                attachmentEpoch = 1L,
                closeCode = 1006,
                revision = 2L,
            ),
        )
        runCurrent()
        fakeBridge.sentSubscriptions.clear()

        // Socket 2 reconnects via openManagedSocket: bridge records epoch 2, then phone_hello races BEFORE SOCKET_STATE_CHANGED!
        assertEquals(CoreActionResult.Accepted, client.reconnectActiveHost())
        val socket2Id = fakeBridge.openedManagedSockets.last().second.socketId
        fakeBridge.recordedEpochs["env-1" to socket2Id] = 2L
        fakeBridge.emitInboundFrame(
            "env-1",
            socket2Id,
            JSONObject().put("type", "phone_hello").put("environmentId", "env-1").put("label", "Mac Studio").toString(),
        )
        runCurrent()

        assertTrue("Expected initial subscriptions on reconnect", fakeBridge.sentSubscriptions.isNotEmpty())
        assertTrue(
            "Reconnect MUST NEVER dispatch initial subscriptions with stale epoch 1: ${fakeBridge.sentSubscriptions.map { it.attachmentEpoch }}",
            fakeBridge.sentSubscriptions.all { it.attachmentEpoch >= 2L },
        )

        // Long remote subscribe_thread scopeId (> 256 bytes) + multibyte Korean UTF-8 MUST compact deterministically to <= 128 bytes!
        val longThreadId = "goat2-remote:very-long-machine-node-id-${"a".repeat(120)}:thread-${"b".repeat(160)}"
        val scopedLong = HostScopedThreadId("env-1", longThreadId)
        fakeBridge.sentSubscriptions.clear()
        client.runtime.ensureThreadSubscribed(scopedLong, loadInitialPage = false)
        val threadSub = fakeBridge.sentSubscriptions.single { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD }
        val wireScopeBytes = threadSub.scopeId.toByteArray(Charsets.UTF_8).size
        assertTrue("Wire scopeId must be strictly <= 128 UTF-8 bytes (got $wireScopeBytes)", wireScopeBytes <= 128)
        assertTrue("Compacted thread scopeId must retain thread: prefix", threadSub.scopeId.startsWith("thread:"))
        val koreanScope = "thread:한글머신-${"가".repeat(60)}"
        val compactedKorean = RpcScopeIdCompactor.compact(koreanScope)
        assertTrue("Multibyte UTF-8 scopeId must compact to <= 128 bytes", compactedKorean.toByteArray(Charsets.UTF_8).size <= 128)
        assertEquals("Compaction must be deterministic", compactedKorean, RpcScopeIdCompactor.compact(koreanScope))
        assertEquals("Short scopeId <= 128B stays unchanged", "ws:cards:env-1", RpcScopeIdCompactor.compact("ws:cards:env-1"))

        // Subscription error MUST NOT falsely return true from subscribeOnHost!
        fakeBridge.subscribeError = IllegalStateException("InvalidIdentifier")
        val ok = client.runtime.subscribeOnHost("ws:test:err", "env-1", "subscribe_settings", null)
        assertFalse("subscribeOnHost MUST return false when bridge.subscribeStream throws", ok)
    }

    @Test
    fun p0_5_cloudAccountReLoginAndQrToCloudSameNodeIdPreservesKnownDirectEndpoints() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        // Pre-seed a QR-paired host with known direct Tailscale + LAN endpoints on nodeId "pen-node-env-studio".
        seedHosts(store, Triple("env-studio", "Mac Studio QR", listOf("100.64.0.10:47022", "192.168.1.50:47022")))

        var loginRound = 0
        bridge.deviceLoginStartHandler = { _, _, provider, _ ->
            loginRound += 1
            JSONObject()
                .put("provider", provider)
                .put("deviceCode", "dev-code-$loginRound")
                .put("userCode", "CODE-$loginRound")
                .put("verificationUri", "https://auth.trygoat.ai/verify")
                .put("expiresInSec", 600)
                .put("intervalSec", 5)
                .toString()
        }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            JSONObject()
                .put("pending", false)
                .put("accountId", "acct-relogin")
                .put("email", "jun@trygoat.ai")
                .put("provider", "google")
                .put("assertionJson", """{"body":"b-$loginRound","sig":"s-$loginRound"}""")
                .put("entitlement", "ent-$loginRound")
                .put("meshId", "mesh-1")
                .put(
                    "members",
                    JSONArray().put(
                        JSONObject()
                            .put("nodeId", "pen-node-env-studio")
                            .put("name", "Mac Studio Cloud")
                            .put("noisePub", "REREREREREREREREREREREREREREREREREREREREREQ=")
                            .put("relays", JSONArray().put("wss://cloud-relay.example.test"))
                            .put("direct", JSONArray()) // Cloud omits LAN/Tailscale direct endpoints!
                            .put("online", true),
                    ),
                )
                .toString()
        }
        bridge.accountPhoneAdmitHandler = { _, _, _, _ ->
            JSONObject()
                .put("admitted", true)
                .put("environmentId", "env-studio")
                .put("deviceId", "dev-cloud-1")
                .put("label", "Mac Studio Cloud")
                .toString()
        }
        val openedUrls = mutableListOf<String>()
        val fakeHttp = object : CloudAuthHttpTransport {
            override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?) =
                CloudHttpResponse(200, """{"ok":true}""")
            override suspend fun getJson(url: String, bearerToken: String?) = CloudHttpResponse(404, "{}")
        }

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            cloudHttpTransport = fakeHttp,
            browserLauncher = { url -> openedUrls.add(url); true },
        )
        runCurrent()

        suspend fun completeLoginCycle() {
            assertEquals(CoreActionResult.Accepted, client.pairingHost.beginAccountSignIn())
            val authUri = URI(openedUrls.last())
            val q = authUri.rawQuery.split('&').associate {
                val i = it.indexOf('=')
                URLDecoder.decode(it.substring(0, i), "UTF-8") to URLDecoder.decode(it.substring(i + 1), "UTF-8")
            }
            val cb = "${q["callback"]}?state=${q["state"]}&handoff=h-$loginRound"
            val res = client.handleOAuthCallback(cb)
            assertTrue("Cloud login round $loginRound must succeed", res is CoreValueResult.Success)
        }

        // First Cloud login + clean re-login on the same account/machine!
        completeLoginCycle()
        completeLoginCycle()
        runCurrent()

        // Existing QR-paired host on same nodeId MUST be updated with Cloud relay while PRESERVING known direct endpoints!
        val persistedAfterLogin = LiveGoatCoreClientPairing(
            bridge = bridge,
            penChannel = PenChannel.RELEASE,
            secretStore = store,
            onPairingState = {},
            onHostPaired = {},
            onOpenManagedSocket = { _, _ -> },
        ).loadPersistedHosts()
        assertEquals("Same nodeId must NOT duplicate paired hosts", 1, persistedAfterLogin.size)
        val studio = persistedAfterLogin.single()
        assertEquals("Mac Studio Cloud", studio.label)
        assertTrue("Known Tailscale direct endpoint MUST be preserved", "100.64.0.10:47022" in studio.direct)
        assertTrue("Known LAN direct endpoint MUST be preserved", "192.168.1.50:47022" in studio.direct)
        assertTrue("Updated Cloud relay MUST be applied", "wss://cloud-relay.example.test" in studio.relays)
        assertEquals(ConnectionRouteKind.TAILSCALE, studio.routeKind)
    }

    // -------------------------------------------------------------------------
    // C-Gate R1 Regressions: Fleet-visible remote Hub routing, 20-host tick budget,
    // fast reconnect cooldown bypass, and scoped ws.bots isolation
    // -------------------------------------------------------------------------

    @Test
    fun cgateR1_fleetVisibleRemotePoolHubRoutesViaAttachedSecondaryAndFastReconnectRehydrates() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        var nowMs = 1_770_000_000_000L
        seedHosts(store, Triple("env-sec", "MacBook Air", emptyList()))

        val listBotsCalls = AtomicInteger(0)
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "list_bots" -> {
                    listBotsCalls.incrementAndGet()
                    true to hubRoster
                }
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                "send_input" -> true to JSONObject().put("inputId", "inp-1").toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }

        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher, clockMs = { nowMs })
        runCurrent()

        connectHost(bridge, "env-sec", "pen-env-sec-1", epoch = 1L, helloNodeId = "node-sec", label = "MacBook Air")
        val peer = JSONObject().put("nodeId", "hub-remote").put("name", "Mac Studio Hub").put("state", "online").put("path", "relay")
        val fleet = JSONObject().put("type", "fleet_summary").put("machines", JSONArray().put(peer))
        bridge.emitInboundFrame("env-sec", "pen-env-sec-1", fleet.toString())
        bridge.emitInboundFrame("env-sec", "pen-env-sec-1", hubStatus.toString())
        runCurrent()

        // P0-1 C-Gate: Opening LiveGoatBotFullService("goat", "hub-remote") MUST route via attached env-sec!
        val svc = client.goatBotFull("goat", "hub-remote")
        val loaded = svc.loadSnapshot() as M4CResult.Success
        assertEquals("Studio Pool GOAT", loaded.value.botName)
        assertEquals("thr-hub-pool", loaded.value.activeThreadId)
        assertTrue("send_input on fleet-visible remote hub must succeed via env-sec", svc.sendMessage("hi pool") is M4CResult.Success)
        val sendRpc = bridge.sentRpcs.last { it.method == "send_input" }
        assertEquals("env-sec", sendRpc.environmentId)
        assertEquals("hub-remote", JSONObject(sendRpc.paramsJson).getJSONObject("machine").getString("nodeId"))

        // P1-2 C-Gate: Fast disconnect & reconnect within 5s (< 15s cooldown) MUST re-hydrate list_bots!
        val callsBeforeDisconnect = listBotsCalls.get()
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-sec", socketId = "pen-env-sec-1",
                connected = false, attachmentEpoch = 1L, closeCode = 1006, revision = 2L,
            ),
        )
        runCurrent()
        nowMs += 5_000L
        assertEquals(CoreActionResult.Accepted, client.reconnectActiveHost())
        val sock2 = bridge.openedManagedSockets.last().second.socketId
        connectHost(bridge, "env-sec", sock2, epoch = 2L, helloNodeId = "node-sec", label = "MacBook Air")
        bridge.emitInboundFrame("env-sec", sock2, hubStatus.toString())
        runCurrent()
        assertTrue("Fast reconnect within 15s cooldown MUST re-fetch list_bots", listBotsCalls.get() > callsBeforeDisconnect)
        assertEquals(BotRosterPhase.READY, client.botRoster.value.phase)
    }

    private val hubRoster: String get() {
        val bot = JSONObject(botFrame("goat", "Studio Pool GOAT", sessionThreadId = "thr-hub-pool")).getJSONObject("bot")
        return JSONObject().put("bots", JSONArray().put(bot.put("purpose", "Pooled brain"))).toString()
    }
    private val owner = JSONObject().put("clusterId", "cls-r1").put("generation", "3")
        .put("rosterRevision", "6").put("nodeId", "hub-remote").put("phase", "ready")
    private val hubStatus = JSONObject().put("type", "host_status").put("contractsVersion", 2).put("poolOwner", owner)

    @Test
    fun aFileQueuedForAPairedHubKeepsTheOwnerSeenThroughTheRelay() = runTest {
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, Triple("env-sec", "MacBook Air", emptyList()), Triple("hub-remote", "Mac Studio Hub", emptyList()))
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "list_bots") hubRoster else "{}" }
        val app = si.goat.mobile.testsupport.foregroundApplication()
        val client = LiveGoatCoreClient(
            PenChannel.DEV, bridge, store, UnconfinedTestDispatcher(testScheduler), openAttachmentStream = app.contentResolver::openInputStream,
        )
        runCurrent()
        client.runtime.frames.handleInboundFrame("hub-remote", "old-socket", """{"type":"host_status","contractsVersion":2}""")
        connectHost(bridge, "env-sec", "pen-env-sec-1")
        bridge.emitInboundFrame("env-sec", "pen-env-sec-1", hubStatus.toString())
        val svc = client.goatBotFull("goat", "hub-remote")
        val loaded = svc.loadSnapshot() as M4CResult.Success
        assertEquals("thr-hub-pool", loaded.value.activeThreadId)
        assertTrue(loaded.value.attachmentsSupported)
        val file = java.io.File.createTempFile("plan", ".txt", app.filesDir)
        try {
            file.writeText("plan")
            val files = listOf(GoatBotDraftAttachment("a", "plan.txt", "text/plain", 4, android.net.Uri.fromFile(file).toString()))
            client.disconnectHost("env-sec")
            assertTrue(svc.uploadAttachments(files) is M4CResult.Success)
            assertTrue(svc.sendMessageWithAttachments("", files) is M4CResult.Success)
            val queued = bridge.outbox.single()
            assertEquals("hub-remote", queued.environmentId)
            val payload = JSONObject(queued.payloadJson)
            assertEquals("plan.txt", payload.getJSONArray("pendingAttachments").getJSONObject(0).getString("name"))
            val params = payload.getJSONObject("params")
            assertFalse(params.has("machine"))
            val expected = params.getJSONObject("expectedPoolOwner")
            for (key in listOf("clusterId", "generation", "rosterRevision", "nodeId")) {
                assertEquals(owner.getString(key), expected.getString(key))
            }
            assertTrue(bridge.cancelOutboxEntry(queued.entryId, nowMs = 0))
            assertTrue(svc.uploadAttachments(files) is M4CResult.Success)
            val socket = bridge.openedManagedSockets.lastOrNull { it.first == "hub-remote" }?.second?.socketId ?: "pen-hub-remote-1"
            connectHost(bridge, "hub-remote", socket)
            runCurrent()
            assertTrue(client.runtime.isDirectlyConnected("hub-remote"))
            assertTrue((svc.refreshFromLocalState() as M4CResult.Success).value.attachmentRelayUnavailable)
            assertTrue(svc.sendMessageWithAttachments("", files) is M4CResult.Failure)
            assertTrue(bridge.outbox.isEmpty())
            assertTrue(bridge.sentRpcs.none { it.method == "send_input" || it.method == "create_attachment_upload_url" })
            bridge.emitInboundFrame("hub-remote", socket, hubStatus.toString())
            assertTrue((svc.refreshFromLocalState() as M4CResult.Success).value.attachmentsSupported)
        } finally {
            file.delete()
        }
    }

    @Test
    fun cgateR1_unrelatedFleetTicksNeverExhaustRecoveryBudgetAndScopedBotsNeverLeakAcrossMachines() = runTest {
        // P1-1 C-Gate: 10 unrelated ticks while target host is still offline must NOT exhaust recovery budget!
        val updates = MutableSharedFlow<Unit>(extraBufferCapacity = 32)
        val loadCalls = AtomicInteger(0)
        var targetOnline = false
        val svc = object : GoatBotFullService by UnconfiguredGoatBotFullService() {
            private fun snap() = GoatBotFullSnapshot(
                botName = "GOAT",
                machineName = "Target Mac",
                isOnline = targetOnline,
                entries = if (targetOnline) listOf(GoatBotEntry.Bot("b1", "Ready!", 1_000L)) else emptyList(),
                routines = emptyList(),
                availability = if (targetOnline) GoatBotAvailability.READY else GoatBotAvailability.OFFLINE,
                environmentId = "env-target",
                activeThreadId = if (targetOnline) "thr-target-main" else null,
            )

            override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> {
                loadCalls.incrementAndGet()
                return M4CResult.Success(snap())
            }

            override suspend fun refreshFromLocalState(): M4CResult<GoatBotFullSnapshot> = M4CResult.Success(snap())
            override fun observeUpdates() = updates
        }
        val vm = GoatBotFullViewModel(service = svc)
        vm.load()
        runCurrent()
        assertEquals(1, loadCalls.get())
        // 10 unrelated fleet ticks arrive while target host is still offline.
        repeat(10) { updates.tryEmit(Unit) }
        runCurrent()
        assertEquals("Unrelated ticks while offline must NOT trigger wasted load() retries", 1, loadCalls.get())
        // Now target host comes online -> recovery load() fires immediately!
        targetOnline = true
        updates.tryEmit(Unit)
        runCurrent()
        assertEquals("Recovery load() MUST fire once target host becomes online", 2, loadCalls.get())
        assertEquals("thr-target-main", vm.uiState.value.snapshot?.activeThreadId)

        // P1-3 C-Gate: Opening env-mini's "goat" before env-mini publishes MUST NOT leak env-studio's sessionThreadId!
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, Triple("env-studio", "Mac Studio", emptyList()), Triple("env-mini", "Mac mini", emptyList()))
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, store, dispatcher)
        runCurrent()
        connectHost(bridge, "env-studio", "pen-env-studio-1", label = "Mac Studio")
        connectHost(bridge, "env-mini", "pen-env-mini-2", label = "Mac mini")
        bridge.emitInboundFrame("env-studio", "pen-env-studio-1", botFrame("goat", "Studio GOAT", sessionThreadId = "thr-studio-secret"))
        bridge.emitInboundFrame("env-studio", "pen-env-studio-1", JSONObject().put("type", "cards_caught_up").put("subId", "sub-ws:cards").toString())
        runCurrent()

        val miniSvc = client.goatBotFull("goat", "env-mini")
        val miniSnap = (miniSvc.loadSnapshot() as M4CResult.Success).value
        assertEquals("env-mini must NOT borrow env-studio's sessionThreadId", null, miniSnap.activeThreadId)
        assertFalse("env-mini must NOT send read_page for env-studio's thread", bridge.sentRpcs.any {
            it.environmentId == "env-mini" && it.paramsJson.contains("thr-studio-secret")
        })
    }
}
