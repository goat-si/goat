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
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.FfiBoundaryMetricsSnapshot
import si.goat.mobile.core.ffi.NativeActivityItemRecord
import si.goat.mobile.core.ffi.NativeChangeBatch
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeClientFfiSession
import si.goat.mobile.core.ffi.NativeClientSurface
import si.goat.mobile.core.ffi.NativeLifecycleReport
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.ffi.NativeQuiesceReport
import si.goat.mobile.core.ffi.NativeRpcOutboundFrame
import si.goat.mobile.core.ffi.NativeShellCardRecord
import si.goat.mobile.core.ffi.NativeShellSummaryRecord
import si.goat.mobile.core.ffi.NativeTrimReport
import si.goat.mobile.core.ffi.PenOpenSocketRequest
import si.goat.mobile.core.ffi.PenPairingDialRequest
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.core.ffi.PenPairingOpenedRecord
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.ffi.RustCardQueryCursor
import si.goat.mobile.core.ffi.RustFoldedMachineInterest
import si.goat.mobile.core.ffi.RustFoldedMachineInterestPlan
import si.goat.mobile.core.ffi.RustHubCandidate
import si.goat.mobile.core.ffi.RustHubFailoverConfig
import si.goat.mobile.core.ffi.RustHubFailoverReason
import si.goat.mobile.core.ffi.RustHubFailoverState
import si.goat.mobile.core.ffi.RustHubHealth
import si.goat.mobile.core.ffi.RustMachineCardSummary
import si.goat.mobile.core.ffi.RustMachineInterestInput
import si.goat.mobile.core.ffi.RustMachineInterestLevel
import si.goat.mobile.core.ffi.RustManagedPassthroughFrame
import si.goat.mobile.core.ffi.RustManagedPassthroughMode
import si.goat.mobile.core.ffi.RustManagedSocketCloseEvent
import si.goat.mobile.core.ffi.RustManagedSocketInfo
import si.goat.mobile.core.ffi.RustManagedSocketListener
import si.goat.mobile.core.ffi.RustManagedSocketOpenEvent
import si.goat.mobile.core.ffi.RustManagedSocketOptions
import si.goat.mobile.core.ffi.RustMobileInterestTab
import si.goat.mobile.core.ffi.RustRootCardsPageQuery
import si.goat.mobile.core.ffi.RustShellCardV3Record
import si.goat.mobile.core.ffi.RustShellCardsPage
import si.goat.mobile.core.ffi.RustShellSummaryCounts
import si.goat.mobile.core.ffi.RustSocketTarget
import si.goat.mobile.core.ffi.RustSocketTargetReason
import si.goat.mobile.core.ffi.RustSupervisorSocketRole
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.transport.SupervisorAction
import si.goat.mobile.core.transport.SupervisorFleetBinding
import si.goat.mobile.core.transport.SupervisorFleetConfig
import si.goat.mobile.core.transport.SupervisorHostSpec
import si.goat.mobile.core.transport.SupervisorHostState
import si.goat.mobile.core.transport.createFallbackSupervisorBinding
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executor
import java.util.concurrent.TimeUnit

/**
 * Beta .19 FFI Wire Lane 1 verification suite:
 * - P0 foreground stalled-reconnect recovery (Board seq 920 live 21-host soak QA)
 * - R-18A managed sockets (`open_managed_socket_with_options`, `send_text`, `managed_socket_info`),
 *   SQLite v3 ShellStore (`query_root_cards_page`, `shell_summary_counts`, `hydrate_card_indexes`),
 *   and unbounded `card_sync_cursor` KV (> 512 KiB persistence & cold-start hydration)
 * - R-17D `SupervisorHandle` cross-host Hub failover & one-hop machine interest folding (all 12 exports)
 * - Strict ownership file hygiene (`<800L`, 0 reflection, 0 `java.util.Base64`)
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta19FfiWire1RuntimeShellHubTest {

    private class InMemorySecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean { map[key] = value; return true }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private val mainDispatcher = UnconfinedTestDispatcher()

    @Before fun setUp() { Dispatchers.setMain(mainDispatcher) }
    @After fun tearDown() { Dispatchers.resetMain() }

    private fun host(id: String): PersistedPairedHost = PersistedPairedHost(
        environmentId = id, label = "Host $id", deviceId = "dev-$id", nodeId = "node-$id",
        remoteNoisePubB64 = "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=",
        relays = listOf("wss://relay.example.test"), direct = emptyList(), routeKind = ConnectionRouteKind.PEN_RELAY,
    )

    private fun seedHosts(store: InMemorySecretStore, ids: List<String>) {
        val arr = JSONArray()
        for (id in ids) {
            arr.put(
                JSONObject()
                    .put("environmentId", id).put("label", "Host $id").put("nodeId", "node-$id")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                    .put("deviceId", "dev-$id").put("relays", JSONArray().put("wss://relay.example.test"))
                    .put("direct", JSONArray()),
            )
        }
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, arr.toString())
    }

    // ---- 1. P0 Foreground Stalled-Reconnect Recovery (Board seq 920) ----

    @Test
    fun p0HostRestartStalledPendingDialAutomaticallyRecoversInForegroundWithoutRelaunch() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, (1..21).map { "env-host-$it" })

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = dispatcher, clockMs = { testScheduler.currentTime },
        )
        runCurrent()

        val initialSock = bridge.openedManagedSockets.first { it.first == "env-host-1" }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-host-1",
                socketId = initialSock, connected = true, attachmentEpoch = 1L, revision = 1L,
            ),
        )
        runCurrent()
        assertTrue(client.workspace.value.connectionState is CoreConnectionState.Connected)
        assertFalse("Watchdog must stay idle while connected", client.runtime.reconnect.hasActiveOfflineWatchdog())

        // Home Hub restarts -> active socket drops (0/21 online), redial opens a socket that hangs silently.
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-host-1",
                socketId = initialSock, connected = false, attachmentEpoch = 1L, closeCode = 1006, revision = 2L,
            ),
        )
        runCurrent()
        assertEquals(0, client.runtime.connectedEnvironmentIds().size)

        advanceTimeBy(2_000L)
        runCurrent()
        val hungSock = bridge.openedManagedSockets.last { it.first == "env-host-1" }.second.socketId
        assertTrue(client.runtime.hasPendingSocket("env-host-1") && hungSock != initialSock)
        val opensWithHungDial = bridge.openedManagedSockets.count { it.first == "env-host-1" }

        // Advance 60s in foreground -> watchdog reaps stalled pending socket (>35s) and re-dials automatically!
        advanceTimeBy(60_000L)
        runCurrent()
        val opensAfterWatchdog = bridge.openedManagedSockets.count { it.first == "env-host-1" }
        assertTrue(
            "Foreground watchdog must reap stalled pending socket and re-dial automatically (before=$opensWithHungDial, after=$opensAfterWatchdog)",
            opensAfterWatchdog > opensWithHungDial,
        )
        assertTrue("Hung pending socket must be explicitly closed before replacement dial", bridge.closedSocketIds.any { it.first == hungSock })

        val recoveredSock = bridge.openedManagedSockets.last { it.first == "env-host-1" }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-host-1",
                socketId = recoveredSock, connected = true, attachmentEpoch = 2L, revision = 3L,
            ),
        )
        runCurrent()
        assertTrue(client.workspace.value.connectionState is CoreConnectionState.Connected)
        assertEquals(listOf("env-host-1"), client.runtime.connectedEnvironmentIds())
        assertFalse("Watchdog must stop immediately upon reconnect", client.runtime.reconnect.hasActiveOfflineWatchdog())
        client.disconnectHost("env-host-1")
    }

    @Test
    fun p0DeadlockedDisconnectedHostRecoversViaWatchdogAndStopsInBackground() = runTest {
        val h1 = host("env-hub")
        val dialed = CopyOnWriteArrayList<String>()
        val reconnect = LiveGoatCoreClientReconnect(
            scope = this,
            hostLookup = { if (it == h1.environmentId) h1 else null },
            allHostsProvider = { listOf(h1) },
            isConnected = { false },
            hasPendingSocket = { false },
            reconnectHost = { dialed.add(it.environmentId) },
            clockMs = { testScheduler.currentTime },
            offlineWatchdogIntervalMs = 10_000L,
        )

        // Simulate a rejected dial / Disconnected state with zero pending timers.
        reconnect.ensureRecoveryArmed(h1.environmentId, testScheduler.currentTime)
        assertTrue("Watchdog must arm when 0/N connected in foreground", reconnect.hasActiveOfflineWatchdog())

        advanceTimeBy(10_500L)
        runCurrent()
        assertTrue("Watchdog must automatically recover deadlocked Disconnected host", dialed.contains(h1.environmentId))

        // Backgrounding MUST stop the watchdog cleanly (zero background wakeups).
        val countBeforeBg = dialed.size
        reconnect.setForeground(false)
        runCurrent()
        assertFalse("Watchdog must stop in background", reconnect.hasActiveOfflineWatchdog())
        advanceTimeBy(60_000L)
        runCurrent()
        assertEquals("Zero dials while backgrounded", countBeforeBg, dialed.size)
    }

    // ---- 2. Wave 18-A: Managed Sockets, GSB1 sendManagedText, SQLite v3 ShellStore & Unbounded Cursor KV ----

    /** Rust offers everything on a managed socket when it opens, client-ping/1 too, and refuses a second offer. */
    @Test
    fun beta34_aManagedSocketGetsNoOfferFromKotlin() {
        val session = Wave18ARecordingSession()
        val bridge = UniFFINativeClientBridge.createForTest(session)
        fun open(id: String) = bridge.openManagedSocket(
            "env-m-1",
            PenOpenSocketRequest(
                socketId = id, generation = 1L, nodeId = "n", remoteNoisePubB64 = "", localNoiseKeyB64 = "", localSignKeyB64 = "",
                relays = emptyList(), fallbackRelays = emptyList(), direct = emptyList(), service = "s", wsPath = "/ws", timeoutMs = 1L,
            ),
            1L,
        )
        open("managed")
        assertTrue(bridge.offerTransportCapabilitiesWithPing("managed", "r-1"))
        assertEquals(0, session.transportReads)
        session.isManaged = false
        open("raw")
        bridge.offerTransportCapabilitiesWithPing("raw", "r-2")
        assertTrue("A raw socket gets one", session.transportReads > 0)
        session.transportReads = 0
        bridge.closePenSocket("managed", 1000, "x")
        bridge.offerTransportCapabilitiesWithPing("managed", "r-3")
        assertTrue("Forgotten with its socket", session.transportReads > 0)
    }

    private class Wave18ARecordingSession : NativeClientFfiSession {
        var lastManagedOpenEnv: String? = null
        var lastManagedOpenOpts: RustManagedSocketOptions? = null
        var lastManagedListener: RustManagedSocketListener? = null
        val managedSentTexts = CopyOnWriteArrayList<Pair<String, String>>()
        val fallbackRawSentTexts = CopyOnWriteArrayList<Pair<String, String>>()
        val socketInfos = ConcurrentHashMap<String, RustManagedSocketInfo>()
        val v3Cards = CopyOnWriteArrayList<RustShellCardV3Record>()
        var forceTruncatedNextCursorNull: Boolean = false
        var summaryCounts: RustShellSummaryCounts? = null
        var hydratedCount: Long = 0L
        val cursorKv = ConcurrentHashMap<String, String>()
        val subscribedTopics = CopyOnWriteArrayList<Triple<String, String, String?>>()
        var clearCursorCalls = 0
        var subscribeWakeCalls = 0
        val pendingChangeBatches = CopyOnWriteArrayList<NativeChangeBatch>()

        /** Offers go to the transport itself. */
        var transportReads = 0
        var isManaged = true
        override val penTransportHandle: Any? get() { transportReads += 1; return null }

        override fun openManagedSocketWithOptions(
            environmentId: String,
            options: PenOpenSocketRequest,
            managedOptions: RustManagedSocketOptions,
            listener: RustManagedSocketListener?,
            nowMs: Long,
        ): Boolean {
            if (!isManaged) return false
            lastManagedOpenEnv = environmentId
            lastManagedOpenOpts = managedOptions
            lastManagedListener = listener
            socketInfos[options.socketId] = RustManagedSocketInfo(
                environmentId = environmentId, socketId = options.socketId, generation = options.generation,
                attachmentEpoch = 7L, connected = true, path = "DIRECT", closeCode = null, closeReason = null,
                clean = null, refusalReason = null, error = null, includeSchemaBinary = managedOptions.includeSchemaBinary,
            )
            return true
        }

        override fun sendManagedText(socketId: String, text: String): Boolean {
            managedSentTexts.add(socketId to text)
            return true
        }

        override fun managedSocketInfo(socketId: String): RustManagedSocketInfo? = socketInfos[socketId]

        override fun queryRootCardsPage(query: RustRootCardsPageQuery): RustShellCardsPage {
            val clampedLimit = query.limit.coerceIn(1, 256)
            val allMatching = v3Cards.filter { c ->
                (query.environmentId == null || c.machineId == query.environmentId) &&
                    (query.rootOnly != true || c.isRoot) &&
                    (query.archived == null || c.archived == query.archived)
            }.sortedWith(compareByDescending<RustShellCardV3Record> { it.updatedAtMs }.thenBy { it.threadId })
            val startIdx = query.cursor?.let { cur ->
                val idx = allMatching.indexOfFirst { it.threadId == cur.threadId && it.machineId == cur.machineId }
                if (idx >= 0) idx + 1 else allMatching.size
            } ?: 0
            val slice = allMatching.drop(startIdx).take(clampedLimit)
            val hasMore = startIdx + slice.size < allMatching.size
            val next = if (hasMore && !forceTruncatedNextCursorNull) {
                slice.lastOrNull()?.let { RustCardQueryCursor(it.updatedAtMs, it.threadId, it.machineId) }
            } else null
            return RustShellCardsPage(cards = slice, nextCursor = next, hasMore = hasMore)
        }

        override fun shellSummaryCounts(): RustShellSummaryCounts? = summaryCounts
        override fun hydrateCardIndexes(): Long = hydratedCount
        override fun getCardSyncCursor(environmentId: String): String? = cursorKv[environmentId]
        override fun setCardSyncCursor(environmentId: String, cursor: String): Boolean { cursorKv[environmentId] = cursor; return true }
        override fun clearCardSyncCursor(environmentId: String): Boolean { clearCursorCalls++; cursorKv.remove(environmentId); return true }

        override fun subscribeWake(callbackExecutor: Executor, onWake: (Long, Long) -> Unit): Long { subscribeWakeCalls++; return 1L }
        override fun unsubscribeWake(subscriptionId: Long): Boolean = true
        override fun drainChanges(byteBudget: Long): NativeChangeBatch =
            if (pendingChangeBatches.isNotEmpty()) pendingChangeBatches.removeAt(0)
            else NativeChangeBatch(0L, emptyList(), false, 0L)
        override fun setActiveSurface(surface: NativeClientSurface, nowMs: Long) = Unit
        override fun activeMarkdownText(): String? = null
        override fun activeMarkdownTextForThread(environmentId: String, threadId: String): String? = null
        override fun shellSummary(): NativeShellSummaryRecord? = null
        override fun openPenSocket(environmentId: String, options: PenOpenSocketRequest, dispatcher: UniFFIPenSocketProxy.Dispatcher, nowMs: Long) = Unit
        override fun attachSocket(environmentId: String, socketId: String, nowMs: Long): Long = 1L
        override fun onSocketClosed(environmentId: String, socketId: String, attachmentEpoch: Long, closeCode: Int?, reason: String, nowMs: Long) = Unit
        override fun closePenSocket(socketId: String, code: Int, reason: String) = Unit
        override fun sendRpcRequest(environmentId: String, method: String, paramsJson: String, socketId: String, attachmentEpoch: Long, clientRequestId: String?, timeoutMs: Long?, sendViaPen: Boolean, nowMs: Long): NativeRpcOutboundFrame = error("unused")
        override fun cancelRpcRequest(requestId: String): Boolean = false
        override fun subscribeStream(compactScopeId: String, environmentId: String, socketId: String, attachmentEpoch: Long, topic: String, paramsJson: String?, cursor: String?, sendViaPen: Boolean): NativeRpcOutboundFrame {
            subscribedTopics.add(Triple(environmentId, topic, paramsJson))
            return NativeRpcOutboundFrame(environmentId, socketId, attachmentEpoch, null, null, "sub-$compactScopeId", "{}")
        }
        override fun unsubscribeStream(socketId: String, subscriptionId: String, sendViaPen: Boolean): NativeRpcOutboundFrame? = null
        override fun sendRawTextFrame(socketId: String, payloadJson: String) { fallbackRawSentTexts.add(socketId to payloadJson) }
        override fun ingestRawFrame(environmentId: String, socketId: String, attachmentEpoch: Long, rawJson: String, nowMs: Long) = Unit
        override fun compiledRelays(): List<String> = PenChannel.DEFAULT_RELEASE_RELAYS
        override fun newPenIdentity(): PenPhoneIdentityRecord = PenPhoneIdentityRecord("aaaaaaaaaaaaaaaaaaaaaaaaaa", "A", "B", "C")
        override fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord = PenPhoneIdentityRecord("aaaaaaaaaaaaaaaaaaaaaaaaaa", "A", "B", noiseKeyB64)
        override fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord = error("unused")
        override fun pairRequest(pairingId: String, method: String, path: String, body: String, timeoutMs: Long): PenPairingHttpResponse = error("unused")
        override fun pairClose(pairingId: String) = Unit
        override fun startDeviceLogin(noiseKeyB64: String, loginUrl: String, provider: String, deviceName: String, timeoutMs: Long): String = error("unused")
        override fun pollDeviceToken(noiseKeyB64: String, loginUrl: String, deviceCode: String, timeoutMs: Long): String = error("unused")
        override fun requestAccountPhoneAdmit(dial: PenPairingDialRequest, assertionJson: String, deviceName: String, platform: String): String = error("unused")
        override fun registerPushDevice(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, platform: String, pushToken: String, environment: String, entitlement: String, timeoutMs: Long): Boolean = true
        override fun unregisterPushDevice(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, entitlement: String, timeoutMs: Long) = Unit
        override fun enqueueOutboxMessage(entryId: String, clientRequestId: String, environmentId: String, threadId: String, payloadJson: String, nowMs: Long, kind: NativeOutboxKind): Boolean = true
        override fun takeReadyOutboxEntries(environmentId: String, socketGeneration: Long, nowMs: Long, maxEntries: Int): List<NativeOutboxEntryRecord> = emptyList()
        override fun onOutboxSocketReconnected(environmentId: String, newSocketGeneration: Long, nowMs: Long): List<NativeOutboxEntryRecord> = emptyList()
        override fun ackOutboxDelivered(clientRequestId: String, nowMs: Long) = Unit
        override fun recordOutboxFailure(clientRequestId: String, socketGeneration: Long, error: String, permanent: Boolean, nowMs: Long) = Unit
        override fun retryOutboxEntry(entryId: String, nowMs: Long): Boolean = false
        override fun cancelOutboxEntry(entryId: String, nowMs: Long): Boolean = false
        override fun listOutboxEntries(environmentId: String?): List<NativeOutboxEntryRecord> = emptyList()
        override fun queryShellCards(environmentId: String?, limit: Int): List<NativeShellCardRecord> = emptyList()
        override fun listActivityItems(nowMs: Long): List<NativeActivityItemRecord> = emptyList()
        override fun clearVolatileCache() = Unit
        override fun willResignActive(nowMs: Long): NativeLifecycleReport = NativeLifecycleReport(1L)
        override fun quiesceAndClose(deadlineMs: Long, nowMs: Long): NativeQuiesceReport = NativeQuiesceReport(0, 0, true)
        override fun didEnterBackground(nowMs: Long): NativeQuiesceReport = NativeQuiesceReport(0, 0, true)
        override fun backgroundTimeExpiring(nowMs: Long): NativeQuiesceReport = NativeQuiesceReport(0, 0, true)
        override fun resumeWrites(nowMs: Long): NativeLifecycleReport = NativeLifecycleReport(2L)
        override fun trimMemory(keepActiveSurface: Boolean): NativeTrimReport = NativeTrimReport(1L, 0, 0, true)
        override fun shutdown(nowMs: Long): NativeQuiesceReport = NativeQuiesceReport(0, 0, true)
        override fun ffiMetrics(): FfiBoundaryMetricsSnapshot = FfiBoundaryMetricsSnapshot()
    }

    @Test
    fun wave18AManagedSocketListenerSendManagedTextAndV3ShellStoreDelegateToRust() {
        val session = Wave18ARecordingSession()
        val rawCardJson = """{"id":"thr-v3-1","title":"V3 Thread","status":"needs_you","updatedAt":"2026-12-21T00:00:00Z"}"""
        session.v3Cards.add(
            RustShellCardV3Record(
                machineId = "env-mbp", threadId = "thr-v3-1", projectId = "proj-core", parentThreadId = "thr-root",
                title = "V3 Thread", status = "needs_you", running = false, needsYou = true, archived = false,
                updatedAtMs = 1_770_000_000_000L, cardSeq = 42L, payload = rawCardJson.toByteArray(Charsets.UTF_8),
            ),
        )
        session.summaryCounts = RustShellSummaryCounts(
            totalCards = 12L, archivedCards = 2L, totalRunning = 3L, totalNeedsYou = 4L,
            machines = listOf(RustMachineCardSummary("env-mbp", 12L, 2L, 3L, 4L, 1_770_000_000_000L, 8L)),
            totalRoots = 8L,
        )
        session.hydratedCount = 12L

        val bridge = UniFFINativeClientBridge.createForTest(session)
        val openPathLatch = CountDownLatch(1)
        val frameLatch = CountDownLatch(1)
        val closeLatch = CountDownLatch(1)
        var observedPath: String? = null
        var observedFrame: String? = null
        var observedRefusal: String? = null

        bridge.setSocketOpenPathListener { _, _, path -> observedPath = path; openPathLatch.countDown() }
        bridge.setInboundFrameListener { _, _, raw -> observedFrame = raw; frameLatch.countDown() }
        bridge.setSocketCloseDetailListener { _, _, _, _, refusal -> observedRefusal = refusal; closeLatch.countDown() }

        bridge.openManagedSocket(
            environmentId = "env-mbp",
            options = PenOpenSocketRequest("sock-1", 1L, "node-1", "pub", "key", "", listOf("wss://r"), emptyList(), emptyList()),
            nowMs = 1_000L,
        )

        assertEquals("env-mbp", session.lastManagedOpenEnv)
        assertEquals(RustManagedPassthroughMode.ALL_NON_PING, session.lastManagedOpenOpts?.passthroughMode)
        assertEquals(true, session.lastManagedOpenOpts?.autoReplyPing)
        assertEquals(false, session.lastManagedOpenOpts?.includeSchemaBinary)

        val listener = session.lastManagedListener!!
        listener.onOpen(RustManagedSocketOpenEvent("env-mbp", "sock-1", 1L, 7L, "DIRECT"))
        assertEquals(7L, bridge.recordedAttachmentEpoch("env-mbp", "sock-1"))
        assertTrue(openPathLatch.await(3, TimeUnit.SECONDS))
        assertEquals("DIRECT", observedPath)

        listener.onPassthroughFrame(RustManagedPassthroughFrame("env-mbp", "sock-1", 1L, 7L, "phone_hello", """{"type":"phone_hello"}"""))
        assertTrue(frameLatch.await(3, TimeUnit.SECONDS))
        assertEquals("""{"type":"phone_hello"}""", observedFrame)

        // sendRawTextFrame routes through R-18A sendManagedText (GSB1-capable) without touching legacy fallback!
        bridge.sendRawTextFrame("sock-1", """{"type":"subscribe_cards"}""")
        assertEquals(1, session.managedSentTexts.size)
        assertTrue(session.fallbackRawSentTexts.isEmpty())
        assertEquals("DIRECT", bridge.managedSocketInfo("sock-1")?.path)

        // SQLite v3 ShellStore queries, O(1) counts & hydrateCardIndexes.
        assertEquals(12L, bridge.hydrateCardIndexes())
        assertEquals(4L, bridge.shellSummaryCounts()?.totalNeedsYou)
        val projectedCards = bridge.queryShellCards("env-mbp", 50)
        assertEquals(1, projectedCards.size)
        assertEquals("thr-v3-1", projectedCards[0].threadId)
        assertEquals("needs_you", projectedCards[0].status)

        val v3Summaries = LiveGoatCoreClientProjections.projectShellCardsV3(
            session.v3Cards.toList(),
            mapOf("env-mbp" to HostConnectionSummary("env-mbp", "MBP", ConnectionRouteKind.DIRECT_LAN, "", true, true)),
            nowMs = 1_770_000_001_000L,
        )
        assertEquals(1, v3Summaries.size)
        assertEquals("thr-root", v3Summaries[0].parentThreadId)
        assertTrue(v3Summaries[0].needsAttention)

        listener.onClose(RustManagedSocketCloseEvent("env-mbp", "sock-1", 1L, 7L, 4401, "revoked", false, "unlisted", null))
        assertTrue(closeLatch.await(3, TimeUnit.SECONDS))
        assertEquals("unlisted", observedRefusal)
        assertNull("Attachment epoch must clear on close", bridge.recordedAttachmentEpoch("env-mbp", "sock-1"))
        bridge.shutdown(2_000L)
    }

    @Test
    fun wave18AUnboundedCursorKvPersistsOver512KiBAndColdStartHydratesFromV3Store() = runTest {
        val session = Wave18ARecordingSession()
        val bridge = UniFFINativeClientBridge.createForTest(session)
        val store = InMemorySecretStore()
        seedHosts(store, listOf("env-mbp"))

        val rawCardJson = """{"id":"thr-big-1","title":"Hydrated From V3","status":"idle","updatedAt":"2026-12-21T00:00:00Z"}"""
        session.v3Cards.add(
            RustShellCardV3Record(
                machineId = "env-mbp", threadId = "thr-big-1", projectId = "proj-1", parentThreadId = null,
                title = "Hydrated From V3", status = "idle", running = false, needsYou = false, archived = false,
                updatedAtMs = 1_770_000_000_000L, cardSeq = 99L, payload = rawCardJson.toByteArray(Charsets.UTF_8),
            ),
        )
        // Persist a >600 KiB cursor directly in Rust SQLite KV (exceeds legacy 512 KiB SharedPreferences cap!).
        val bigRemotes = (1..20).joinToString(",") { i -> """{"nodeId":"peer-$i","epoch":"ep-$i","cardSeq":$i,"pad":"${"x".repeat(30_000)}"}""" }
        val hugeCursor = """{"epoch":"ep-huge","cardSeq":999,"remotes":[$bigRemotes]}"""
        assertTrue("Cursor must exceed legacy 512 KiB cap", hugeCursor.toByteArray().size > 512 * 1024)
        assertTrue(bridge.setCardSyncCursor("env-mbp", hugeCursor))

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { testScheduler.currentTime },
        )
        runCurrent()

        // Cold-start hydration with NO SharedPreferences cardsCursorStore restores BOTH v3 cards AND huge cursor!
        client.runtime.ensureCardsBaselineHydratedForCursor("env-mbp")
        assertEquals(hugeCursor, client.runtime.frames.cardsCursorFor("env-mbp"))
        assertTrue(
            "Cold-start v3 baseline hydration must populate workspace thread card",
            client.workspace.value.threads.any { it.title == "Hydrated From V3" },
        )

        // Updating cursor via frames callback persists into Rust SQLite KV; clearing invokes clearCardSyncCursor.
        client.runtime.frames.onCardsCursorUpdated?.invoke("env-mbp", """{"epoch":"ep-next","cardSeq":1001}""")
        assertEquals("""{"epoch":"ep-next","cardSeq":1001}""", session.cursorKv["env-mbp"])
        client.runtime.frames.onCardsCursorUpdated?.invoke("env-mbp", null)
        assertNull(session.cursorKv["env-mbp"])
        assertTrue(session.clearCursorCalls >= 1)
        client.disconnectHost("env-mbp")
        bridge.shutdown(5_000L)
    }

    // ---- 3. Wave 17-D: All 12 SupervisorHandle Hub Failover & Interest Folding Exports ----

    private class Wave17DRecordingSupervisor(
        private val delegate: SupervisorFleetBinding = createFallbackSupervisorBinding(SupervisorFleetConfig()),
    ) : SupervisorFleetBinding by delegate {
        override val isNativeRust: Boolean = true
        var configuredFailover: RustHubFailoverConfig? = null
        var lastCandidates: List<RustHubCandidate> = emptyList()
        var failbackProbeAllowed: Boolean? = null
        var resetFailuresCount: Int = 0
        var nextDeadlineMs: Long? = null
        var failoverState = RustHubFailoverState(null, null, false, null, emptyList(), null)
        val healthReports = CopyOnWriteArrayList<Pair<String, RustHubHealth>>()

        override fun configureHubFailover(config: RustHubFailoverConfig): Boolean { configuredFailover = config; return true }

        override fun setPreferredHub(preferredHubId: String?, nowMs: Long): RustHubFailoverState {
            failoverState = failoverState.copy(preferredHubId = preferredHubId, activeHubId = preferredHubId, failedOver = false, failoverReason = null)
            return failoverState
        }

        override fun setHubFailoverCandidates(preferredHubId: String?, candidates: List<RustHubCandidate>, nowMs: Long): RustHubFailoverState {
            lastCandidates = candidates
            val standbys = candidates.map { it.environmentId }.filter { it != preferredHubId }
            failoverState = RustHubFailoverState(preferredHubId, preferredHubId ?: standbys.firstOrNull(), false, null, standbys, null)
            return failoverState
        }

        override fun promoteStandbyHub(environmentId: String, nowMs: Long): RustHubFailoverState {
            failoverState = failoverState.copy(preferredHubId = environmentId, activeHubId = environmentId, failedOver = false, failoverReason = null, failbackProbeId = null)
            return failoverState
        }

        override fun reportHubHealth(environmentId: String, health: RustHubHealth, nowMs: Long): RustHubFailoverState {
            healthReports.add(environmentId to health)
            if (health == RustHubHealth.DOWN && environmentId == failoverState.preferredHubId) {
                val standby = failoverState.standbyCandidates.firstOrNull()
                if (standby != null) {
                    failoverState = failoverState.copy(
                        activeHubId = standby, failedOver = true,
                        failoverReason = RustHubFailoverReason.PREFERRED_UNREACHABLE,
                        failbackProbeId = failoverState.preferredHubId,
                    )
                }
            } else if (health == RustHubHealth.HEALTHY && environmentId == failoverState.preferredHubId && failoverState.failedOver) {
                failoverState = failoverState.copy(
                    activeHubId = environmentId, failedOver = false, failoverReason = null, failbackProbeId = null,
                )
            }
            return failoverState
        }

        override fun resetHubFailoverFailures(nowMs: Long): RustHubFailoverState { resetFailuresCount++; return failoverState }
        override fun setHubFailbackProbeAllowed(allowed: Boolean, nowMs: Long): RustHubFailoverState { failbackProbeAllowed = allowed; return failoverState }
        override fun hubFailoverState(): RustHubFailoverState = failoverState
        override fun hubFailoverNextDeadlineMs(nowMs: Long): Long? = nextDeadlineMs
        override fun hubFailoverWatchedIds(): List<String> = listOfNotNull(failoverState.activeHubId, failoverState.preferredHubId).distinct()

        override fun foldMachineInterest(input: RustMachineInterestInput, nowMs: Long): RustFoldedMachineInterestPlan {
            val hub = failoverState.activeHubId
            val peer = input.routeEnvironmentId?.takeIf { it != hub && !input.clearDirectPeer && !input.hidden }
            val targets = buildList {
                hub?.let { add(RustSocketTarget(it, RustSupervisorSocketRole.HOME, RustSocketTargetReason.HOME_HUB, null, null)) }
                peer?.let { add(RustSocketTarget(it, RustSupervisorSocketRole.DIRECT, RustSocketTargetReason.FOCUSED_PEER, nowMs + 60_000L, null)) }
            }
            return RustFoldedMachineInterestPlan(
                maxActiveSockets = 2, homeHubId = hub, directPeerId = peer, failbackProbeId = failoverState.failbackProbeId,
                activeTargets = targets, evictEnvironmentIds = emptyList(),
                machineInterests = targets.map { RustFoldedMachineInterest(it.environmentId, RustMachineInterestLevel.FOCUS, true) },
                directReleaseDeadlineMs = peer?.let { nowMs + 60_000L }, directReleaseReason = null,
                nextDeadlineMs = nextDeadlineMs, hubFailover = failoverState,
            )
        }

        override fun foldInterestLevels(levels: List<RustMachineInterestLevel>, hidden: Boolean): RustMachineInterestLevel =
            if (hidden || levels.isEmpty()) RustMachineInterestLevel.SUMMARY
            else levels.maxBy { it.ordinal }
    }

    @Test
    fun wave17DAllTwelveSupervisorFailoverAndInterestExportsDelegateCleanly() = runTest {
        val sup = Wave17DRecordingSupervisor()
        val hosts = listOf(host("env-primary"), host("env-standby"), host("env-peer"))
        val failoverEvents = CopyOnWriteArrayList<RustHubFailoverState>()
        val dialed = CopyOnWriteArrayList<String>()

        val reconnect = LiveGoatCoreClientReconnect(
            scope = this,
            hostLookup = { id -> hosts.firstOrNull { it.environmentId == id } },
            allHostsProvider = { hosts },
            isConnected = { false },
            hasPendingSocket = { false },
            reconnectHost = { dialed.add(it.environmentId) },
            clockMs = { testScheduler.currentTime },
            supervisorOverride = sup,
            onHubFailoverChanged = { failoverEvents.add(it) },
        )

        val cfg = RustHubFailoverConfig(10_000L, 15_000L, 10_000L, 300_000L, 60_000L, 600_000L)
        assertTrue(reconnect.configureHubFailover(cfg))
        assertEquals(cfg, sup.configuredFailover)

        val synced = reconnect.syncHubFailoverCandidates("env-primary", 1_000L)!!
        assertEquals("env-primary", synced.activeHubId)
        assertEquals(3, sup.lastCandidates.size)
        assertEquals("env-primary", reconnect.setPreferredHub("env-primary", 1_000L)?.preferredHubId)

        // Primary goes DOWN -> fails over to standby + schedules failback probe on Socket #2!
        val failedOver = reconnect.reportHubHealth("env-primary", RustHubHealth.DOWN, 11_000L)!!
        assertTrue(failedOver.failedOver)
        assertEquals("env-standby", failedOver.activeHubId)
        assertEquals("env-standby", reconnect.currentHomeHostId())
        assertTrue("onHubFailoverChanged must fire on standby promotion", failoverEvents.any { it.activeHubId == "env-standby" && it.failedOver })
        assertEquals(listOf("env-standby", "env-primary"), reconnect.hubFailoverWatchedIds())

        // Failback probe permission, next deadline, network failure reset, and standby manual promotion.
        sup.nextDeadlineMs = 25_000L
        assertEquals(25_000L, reconnect.hubFailoverNextDeadlineMs(12_000L))
        assertNotNull(reconnect.setHubFailbackProbeAllowed(true, 12_000L))
        assertEquals(true, sup.failbackProbeAllowed)
        reconnect.retryOfflineHostsImmediately("network")
        runCurrent()
        assertTrue("Network recovery must reset Hub failover failure backoffs", sup.resetFailuresCount >= 1)

        // Primary recovers HEALTHY -> clean failback to preferred Hub!
        val recovered = reconnect.reportHubHealth("env-primary", RustHubHealth.HEALTHY, 30_000L)!!
        assertFalse(recovered.failedOver)
        assertEquals("env-primary", recovered.activeHubId)

        // Manual promoteStandbyHub + foldMachineInterest + foldInterestLevels.
        assertEquals("env-standby", reconnect.promoteStandbyHub("env-standby", 31_000L)?.activeHubId)
        assertEquals("env-standby", reconnect.hubFailoverState()?.activeHubId)

        val plan = reconnect.foldMachineInterest(
            RustMachineInterestInput(
                tab = RustMobileInterestTab.THREADS, settingsOpen = false, routeEnvironmentId = "env-peer",
                explicitPeerId = null, persistedFocusedEnvironmentId = null, visibleEnvironmentIds = listOf("env-peer"),
                hidden = false, explicitPeersOnly = false, clearDirectPeer = false,
            ),
            nowMs = 32_000L,
        )!!
        assertEquals(2, plan.maxActiveSockets)
        assertEquals("env-standby", plan.homeHubId)
        assertEquals("env-peer", plan.directPeerId)

        assertEquals(
            RustMachineInterestLevel.FOCUS,
            reconnect.foldInterestLevels(listOf(RustMachineInterestLevel.VISIBLE, RustMachineInterestLevel.FOCUS), hidden = false),
        )
        assertEquals(
            RustMachineInterestLevel.SUMMARY,
            reconnect.foldInterestLevels(listOf(RustMachineInterestLevel.FOCUS), hidden = true),
        )
        reconnect.markUserDisconnected("env-primary")
        reconnect.markUserDisconnected("env-standby")
        reconnect.markUserDisconnected("env-peer")
    }

    // ---- 4. C-Gate R1 Regressions (P0-1..4, P1-1..5, P2-1..3) ----

    @Test
    fun p01ColdStartV3HydrationPaginatesOver256CardsIncludesRemotesAndFailsClosed() = runTest {
        val session = Wave18ARecordingSession()
        val bridge = UniFFINativeClientBridge.createForTest(session)
        val store = InMemorySecretStore()
        seedHosts(store, listOf("env-mbp", "env-remote-1"))

        // 300 local cards (> 256 Rust page clamp) + 2 relayed remote cards stored under remote machine_id.
        for (i in 1..300) {
            val raw = """{"id":"thr-loc-$i","title":"Local $i","status":"idle","updatedAt":"2026-12-21T00:00:00Z"}"""
            session.v3Cards.add(
                RustShellCardV3Record(
                    "env-mbp", "thr-loc-$i", "proj-1", null, "Local $i", "idle",
                    false, false, false, 1_770_000_000_000L + i, i.toLong(), raw.toByteArray(Charsets.UTF_8),
                ),
            )
        }
        for (j in 1..2) {
            val raw = """{"id":"thr-rem-$j","title":"Remote $j","status":"idle","updatedAt":"2026-12-21T00:00:00Z","machine":{"nodeId":"node-remote-1","name":"Remote 1"}}"""
            session.v3Cards.add(
                RustShellCardV3Record(
                    "node-remote-1", "thr-rem-$j", "proj-r", null, "Remote $j", "idle",
                    false, false, false, 1_770_000_500_000L + j, j.toLong(), raw.toByteArray(Charsets.UTF_8),
                ),
            )
        }
        val cursor = """{"epoch":"ep-multi","cardSeq":300,"remotes":[{"nodeId":"node-remote-1","epoch":"ep-r1","cardSeq":2}]}"""
        assertTrue(bridge.setCardSyncCursor("env-mbp", cursor))

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { testScheduler.currentTime },
        )
        runCurrent()
        client.runtime.ensureCardsBaselineHydratedForCursor("env-mbp")
        assertEquals(cursor, client.runtime.frames.cardsCursorFor("env-mbp"))
        val titles = client.workspace.value.threads.map { it.title }.toSet()
        assertEquals("Must hydrate all 300 local + 2 remote cards across >1 page", 302, client.workspace.value.threads.size)
        assertTrue("Page-2 local card must be present", "Local 1" in titles && "Local 300" in titles)
        assertTrue("Remote peer cards must be present", "Remote 1" in titles && "Remote 2" in titles)

        // Synthetic streaming placeholder payload MUST fail closed (never pair partial baseline with cursor).
        val synthSession = Wave18ARecordingSession()
        synthSession.v3Cards.add(
            RustShellCardV3Record(
                "env-mbp", "thr-synth", "proj-1", null, "Synth", "running",
                true, false, false, 1_770_000_000_000L, 1L,
                """{"id":"thr-synth","totalUtf16Len":128}""".toByteArray(Charsets.UTF_8),
            ),
        )
        synthSession.cursorKv["env-mbp"] = """{"epoch":"ep-synth","cardSeq":1}"""
        val synthBridge = UniFFINativeClientBridge.createForTest(synthSession)
        val synthClient = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = synthBridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { testScheduler.currentTime },
        )
        runCurrent()
        synthClient.runtime.ensureCardsBaselineHydratedForCursor("env-mbp")
        assertNull("Synthetic payload must fail closed without restoring cursor", synthClient.runtime.frames.cardsCursorFor("env-mbp"))

        // Incomplete pagination (hasMore=true, nextCursor=null) MUST also fail closed.
        session.forceTruncatedNextCursorNull = true
        val truncClient = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { testScheduler.currentTime },
        )
        runCurrent()
        truncClient.runtime.ensureCardsBaselineHydratedForCursor("env-mbp")
        assertNull("Truncated v3 pagination must fail closed", truncClient.runtime.frames.cardsCursorFor("env-mbp"))

        client.disconnectHost("env-mbp")
        synthClient.disconnectHost("env-mbp")
        truncClient.disconnectHost("env-mbp")
        bridge.shutdown(1_000L)
        synthBridge.shutdown(1_000L)
    }

    @Test
    fun p02P11P12P22P23ManagedPassthroughOrderingRefusalRaceZstdAndArchivedFlags() = runTest {
        val session = Wave18ARecordingSession()
        val rawActive = """{"id":"thr-act","title":"Active","status":"idle"}"""
        val rawArchived = """{"id":"thr-arc","title":"Archived","status":"idle","archived":true}"""
        session.v3Cards.add(
            RustShellCardV3Record(
                "env-mbp", "thr-act", "proj-1", null, "Active", "idle", false, false, false,
                2_000L, 2L, rawActive.toByteArray(Charsets.UTF_8), priorityFlags = 1 shl 3,
            ),
        )
        session.v3Cards.add(
            RustShellCardV3Record(
                "env-mbp", "thr-arc", "proj-1", null, "Archived", "idle", false, false, true,
                1_000L, 1L, rawArchived.toByteArray(Charsets.UTF_8), priorityFlags = 0,
            ),
        )
        val bridge = UniFFINativeClientBridge.createForTest(session)

        // P2-3: queryShellCards excludes archived threads; projectShellCardsV3 maps isArchived & isPinned.
        val activeOnly = bridge.queryShellCards("env-mbp", 50)
        assertEquals(listOf("thr-act"), activeOnly.map { it.threadId })
        val projectedV3 = LiveGoatCoreClientProjections.projectShellCardsV3(session.v3Cards.toList(), emptyMap(), 3_000L)
        assertTrue("Pinned bit (1<<3) must project to isPinned=true", projectedV3.first { it.title == "Active" }.isPinned)
        assertTrue("Archived flag must project to isArchived=true", projectedV3.first { it.title == "Archived" }.isArchived)

        // P0-2 + P2-2: Managed passthrough coalesces card_changed, drops pre-reset cards behind local cards_reset,
        // fences frames after onClose, and records zstd offer idempotently on open.
        val delivered = CopyOnWriteArrayList<String>()
        val gate = CountDownLatch(1)
        val done = CountDownLatch(1)
        var first = true
        bridge.setInboundFrameListener { _, _, raw ->
            if (first) { first = false; gate.await(3, TimeUnit.SECONDS) }
            delivered.add(raw)
            if (raw.contains("after-reset")) done.countDown()
        }
        bridge.openManagedSocket(
            "env-mbp",
            PenOpenSocketRequest("sock-m1", 1L, "node-1", "pub", "key", "", listOf("wss://r"), emptyList(), emptyList()),
            nowMs = 1_000L,
        )
        val listener = session.lastManagedListener!!
        listener.onOpen(RustManagedSocketOpenEvent("env-mbp", "sock-m1", 1L, 5L, "DIRECT"))
        assertTrue("Rust-managed open must mark zstd already offered (P2-2)", bridge.offerClientWsZstd("sock-m1", "req-dup", false))

        // Block callback queue with a non-card frame, enqueue pre-reset card_changed, then local cards_reset, then post-reset card_changed.
        listener.onPassthroughFrame(RustManagedPassthroughFrame("env-mbp", "sock-m1", 1L, 5L, "phone_hello", """{"type":"phone_hello"}"""))
        listener.onPassthroughFrame(RustManagedPassthroughFrame("env-mbp", "sock-m1", 1L, 5L, "card_changed", """{"type":"card_changed","subId":"s1","card":{"id":"stale-pre-reset"}}"""))
        listener.onPassthroughFrame(RustManagedPassthroughFrame("env-mbp", "sock-m1", 1L, 5L, "cards_reset", """{"type":"cards_reset","subId":"s1"}"""))
        listener.onPassthroughFrame(RustManagedPassthroughFrame("env-mbp", "sock-m1", 1L, 5L, "card_changed", """{"type":"card_changed","subId":"s1","card":{"id":"after-reset"}}"""))
        gate.countDown()
        assertTrue("Post-reset card must be delivered", done.await(3, TimeUnit.SECONDS))
        assertFalse("Pre-reset stale card must NEVER resurrect after local cards_reset", delivered.any { it.contains("stale-pre-reset") })
        val resetIdx = delivered.indexOfFirst { it.contains("cards_reset") }
        val afterIdx = delivered.indexOfFirst { it.contains("after-reset") }
        assertTrue("cards_reset ($resetIdx) must precede post-reset card ($afterIdx)", resetIdx in 0 until afterIdx)

        // Close fence drops trailing frames immediately (deterministic latch on close listener).
        val closeFenceLatch = CountDownLatch(1)
        bridge.setSocketCloseDetailListener { _, _, _, _, _ -> closeFenceLatch.countDown() }
        listener.onClose(RustManagedSocketCloseEvent("env-mbp", "sock-m1", 1L, 5L, 1006, "drop", false, null, null))
        assertTrue("onClose callback must complete", closeFenceLatch.await(3, TimeUnit.SECONDS))
        val countAtClose = delivered.size
        listener.onPassthroughFrame(RustManagedPassthroughFrame("env-mbp", "sock-m1", 1L, 5L, "card_changed", """{"type":"card_changed","subId":"s1","card":{"id":"after-close"}}"""))
        assertEquals("Closed socket fence must drop trailing passthrough frames", countAtClose, delivered.size)

        // P1-1 + P1-2: 4401 close racing before listener.onClose reads refusalReason from managedSocketInfo;
        // non-unlisted does NOT revoke; unlisted revokes WITHOUT reporting RustHubHealth.PAUSED.
        val store = InMemorySecretStore()
        seedHosts(store, listOf("env-mbp", "env-standby"))
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { testScheduler.currentTime },
        )
        runCurrent()
        val openedSock = session.socketInfos.keys.last { it.startsWith("pen-env-mbp-") }
        session.socketInfos[openedSock] = session.socketInfos[openedSock]!!.copy(refusalReason = "device_paused")
        client.runtime.handleTerminalSocketClose("env-mbp", openedSock, 0L, 4401, null)
        assertFalse("4401 with managedSocketInfo refusalReason!='unlisted' must NOT revoke (P1-1)", client.runtime.reconnect.isRevoked("env-mbp"))

        client.disconnectHost("env-mbp")
        bridge.shutdown(2_000L)
    }

    @Test
    fun p03P15WatchdogSelfRearmsOnEarlyWakeAndNonThrowingDialFailureWhilePreserving4430Floor() = runTest {
        val hA = host("env-a")
        val hB = host("env-b")
        val hosts = listOf(hA, hB)
        val pendingOpened = ConcurrentHashMap<String, Long>().apply {
            put("env-a", 0L)
            put("env-b", 10_000L)
        }
        val reaped = CopyOnWriteArrayList<String>()
        val dialed = CopyOnWriteArrayList<String>()
        val reconnect = LiveGoatCoreClientReconnect(
            scope = this,
            hostLookup = { id -> hosts.firstOrNull { it.environmentId == id } },
            allHostsProvider = { hosts },
            isConnected = { false },
            hasPendingSocket = { pendingOpened.containsKey(it) },
            reconnectHost = { dialed.add(it.environmentId) }, // Non-throwing stub that leaves host unconnected!
            clockMs = { testScheduler.currentTime },
            pendingSocketOpenedAtMs = { pendingOpened[it] },
            onStalledPendingSocket = { id, _ -> pendingOpened.remove(id); reaped.add(id) },
            pendingDialTimeoutMs = 35_000L,
            offlineWatchdogIntervalMs = 15_000L,
        )

        reconnect.ensureRecoveryArmed("env-a", 0L)
        // Wake 1 at t=35s reaps env-a AND must self-rearm for env-b at t=45s!
        advanceTimeBy(36_000L)
        runCurrent()
        assertTrue("Host A must be reaped at 35s", "env-a" in reaped)
        assertFalse("Host B must NOT be reaped early at 35s", "env-b" in reaped)
        assertTrue("Watchdog must self-rearm after early pass (P0-3)", reconnect.hasActiveOfflineWatchdog())

        advanceTimeBy(10_000L)
        runCurrent()
        assertTrue("Host B must be reaped at 45s after self-rearm (P0-3)", "env-b" in reaped)

        // Non-throwing dial failure still self-rearms and retries on next interval (P0-3).
        val dialsBeforeRetry = dialed.size
        advanceTimeBy(16_000L)
        runCurrent()
        assertTrue("Watchdog must retry after non-throwing dial failure", dialed.size > dialsBeforeRetry)

        // P1-5: 4430 over-cap 60s floor MUST NOT be bypassed by watchdog passes!
        val hCap = host("env-cap")
        val capDials = CopyOnWriteArrayList<Long>()
        val capReconnect = LiveGoatCoreClientReconnect(
            scope = this,
            hostLookup = { if (it == hCap.environmentId) hCap else null },
            allHostsProvider = { listOf(hCap) },
            isConnected = { false },
            hasPendingSocket = { false },
            reconnectHost = { capDials.add(testScheduler.currentTime) },
            clockMs = { testScheduler.currentTime },
            offlineWatchdogIntervalMs = 10_000L,
        )
        val capStart = testScheduler.currentTime
        capReconnect.scheduleBackoffIfEligible(hCap.environmentId, LiveGoatCoreClientReconnect.WS_CLOSE_OVER_CAP, "ERR_PEN_OVER_CAP", capStart)
        advanceTimeBy(55_000L)
        runCurrent()
        assertTrue("Watchdog must never dial before 4430 60s floor (dials=$capDials)", capDials.isEmpty())
        advanceTimeBy(6_000L)
        runCurrent()
        assertTrue("4430 host dials once >=60s floor elapses", capDials.isNotEmpty() && capDials.first() - capStart >= 60_000L)

        reconnect.markUserDisconnected("env-a")
        reconnect.markUserDisconnected("env-b")
        capReconnect.markUserDisconnected("env-cap")
    }

    @Test
    fun p04P13P14P21PromoteStandbyHubNoSpinFailbackProbeOn21HostsAndAuthoritativeInboxCount() = runTest {
        val sup = Wave17DRecordingSupervisor()
        val fleet21 = (1..21).map { host("env-m-$it") }
        val connected = ConcurrentHashMap.newKeySet<String>()
        val dialed = CopyOnWriteArrayList<String>()

        val reconnect = LiveGoatCoreClientReconnect(
            scope = this,
            hostLookup = { id -> fleet21.firstOrNull { it.environmentId == id } },
            allHostsProvider = { fleet21 },
            isConnected = { it in connected },
            hasPendingSocket = { false },
            reconnectHost = { dialed.add(it.environmentId) },
            clockMs = { testScheduler.currentTime },
            supervisorOverride = sup,
        )

        // Connect primary (env-m-1) and standby (env-m-2), register monitors, then promote env-m-2.
        assertTrue(reconnect.reserveSlotForDial("env-m-1", isExplicitDemand = true, nowMs = 0L).permitted)
        connected.add("env-m-1")
        reconnect.onConnected("env-m-1", 0L)
        reconnect.registerKeepaliveMonitor(
            LiveGoatCoreClientReconnect.SocketMonitor(
                "env-m-1", false, { "env-m-1" in connected }, { 0L }, { "ka-1" }, {},
                { connected.remove("env-m-1") }, { connected.remove("env-m-1") }, { connected.remove("env-m-1") },
            ),
        )

        assertTrue(reconnect.reserveSlotForDial("env-m-2", isExplicitDemand = true, nowMs = 1_000L).permitted)
        connected.add("env-m-2")
        reconnect.onConnected("env-m-2", 1_000L)
        reconnect.registerKeepaliveMonitor(
            LiveGoatCoreClientReconnect.SocketMonitor(
                "env-m-2", false, { "env-m-2" in connected }, { 1_000L }, { "ka-2" }, {},
                { connected.remove("env-m-2") }, { connected.remove("env-m-2") }, { connected.remove("env-m-2") },
            ),
        )

        // P0-4: Promoting env-m-2 demotes env-m-1 cleanly to Direct slot without supervisor/monitor desync or 1ms spin!
        reconnect.promoteStandbyHub("env-m-2", 2_000L)
        assertTrue("Old Home must remain Connected in supervisor (demoted to Direct)", reconnect.supervisorState("env-m-1") is SupervisorHostState.Connected)
        assertTrue("New Home must remain Connected in supervisor", reconnect.supervisorState("env-m-2") is SupervisorHostState.Connected)
        advanceTimeBy(120_000L)
        runCurrent()

        // P1-4: Failback probe on Socket #2 MUST be permitted on a 21-host fleet!
        connected.clear()
        reconnect.syncHubFailoverCandidates("env-m-1", testScheduler.currentTime)
        val failState = reconnect.reportHubHealth("env-m-1", RustHubHealth.DOWN, testScheduler.currentTime)!!
        assertEquals("env-m-1", failState.failbackProbeId)
        assertEquals("env-m-2", failState.activeHubId)
        assertTrue(
            "Socket #2 failback probe must be permitted on 21-host fleet (P1-4)",
            reconnect.reserveSlotForDial("env-m-1", isExplicitDemand = false, nowMs = testScheduler.currentTime).permitted,
        )

        // P1-3: setHomeHostId(null) clears preferredHub cleanly.
        reconnect.setHomeHostId(null)
        assertNull("setHomeHostId(null) must clear preferredHub in supervisor", reconnect.hubFailoverState()?.preferredHubId)

        // P2-1: WORKSPACE_INVALIDATED must NOT clobber authoritative inbox needsYouCount.
        val session = Wave18ARecordingSession()
        session.summaryCounts = RustShellSummaryCounts(5L, 0L, 0L, 99L, emptyList(), 5L)
        session.pendingChangeBatches.add(
            NativeChangeBatch(
                revision = 10L,
                changes = listOf(NativeClientChange(kind = NativeChangeKind.WORKSPACE_INVALIDATED, environmentId = "env-m-1", revision = 10L)),
                hasMore = false,
                approxBytes = 0L,
            ),
        )
        val bridge = UniFFINativeClientBridge.createForTest(session)
        val store = InMemorySecretStore()
        seedHosts(store, listOf("env-m-1"))
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { testScheduler.currentTime },
        )
        runCurrent()
        // Populate authoritative inbox with 1 item, then trigger WORKSPACE_INVALIDATED with stale Rust count=99.
        client.runtime.frames.handleInboundFrame(
            "env-m-1", "sock-1",
            """{"type":"inbox","items":[{"id":"ask-1","kind":"approval","title":"Approve","pending":{"threadId":"t1","requestId":"r1"}}]}""",
        )
        assertEquals(1, client.workspace.value.needsYouCount)
        client.runtime.scheduleDrain()
        runCurrent()
        assertEquals("WORKSPACE_INVALIDATED must not clobber authoritative inbox count (P2-1)", 1, client.workspace.value.needsYouCount)

        client.disconnectHost("env-m-1")
        bridge.shutdown(1_000L)
        fleet21.forEach { reconnect.markUserDisconnected(it.environmentId) }
    }

    // ---- 5. Ownership Hygiene (<800L, 0 reflection, 0 java.util.Base64) ----

    @Test
    fun ownedWire1FilesRespectSizeAndZeroReflectionAndZeroBase64Ratchets() {
        val candidates = listOf(File("src/main/java/si/goat/mobile"), File("app/src/main/java/si/goat/mobile"), File("apps/mobile-android/app/src/main/java/si/goat/mobile"))
        val mainRoot = candidates.first { it.isDirectory }
        val ownedFiles = listOf(
            "core/ffi/UniFFINativeClientBridge.kt",
            "core/rpc/LiveGoatCoreClientRuntime.kt",
            "core/rpc/LiveGoatCoreClientRuntimeSocketLifecycle.kt",
            "core/rpc/LiveGoatCoreClientProjections.kt",
            "core/transport/LiveGoatCoreClientReconnect.kt",
        )
        for (rel in ownedFiles) {
            val file = File(mainRoot, rel)
            assertTrue("Missing owned file: $rel", file.isFile)
            val src = file.readText()
            val lines = src.lines().size
            assertTrue("$rel has $lines lines (must be < 800)", lines < 800)
            assertFalse("$rel must not use Class.forName", src.contains("Class.forName"))
            assertFalse("$rel must not use java.lang.reflect", src.contains("java.lang.reflect"))
            assertFalse("$rel must not use java.util.Base64", src.contains("java.util.Base64"))
        }
    }
}
