package si.goat.mobile

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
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
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeShellCardRecord
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.bots.RustWave2BotSessionAdapter
import si.goat.mobile.features.bots.tab.BotsRecoveryKind
import si.goat.mobile.features.bots.tab.resolveBotsRecoveryKind
import si.goat.mobile.features.library.memory.LibraryMachineSelection
import si.goat.mobile.features.library.memory.orderedLibraryMachines
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.navigation.AccountMenuRow
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.openAccountMenuRow
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Beta .12 red-first regression suite covering:
 * 1. `client_ws.zstd/1` (+ pinned dict) compression offer on machine socket `onOpen` (non-speech,
 *    before `subscribe_cards`, `includeSchemaBinary = false`, zero new reflection).
 * 2. Fast 5,000-card burst batching (`card_changed` -> `cards_changed` <= 256 cards/batch) +
 *    unblocked `bot_changed` while preserving `cards_reset` ordering + skipping non-bot cards in
 *    `RustWave2BotSessionAdapter.ingestHostFrameJson`.
 * 3. `cards_caught_up` cursor (`after`) persistence across reconnects & cold restarts (without
 *    `projectPage`), and clean reset on `cards_reset`.
 * 4. Threads Tab bot-thread visibility (`botSession`, `botWorkKind`, `launchedBy`, child lineage,
 *    prefixes, known bot `sessionThreadId`) excluded from Priority/Threads/Settled + collapsible
 *    `> Bots · N running` section above Priority.
 * 5. Bots `Try again` in-place refresh + Library online primary machine default +
 *    `Library -> Avatar Drawer -> Devices -> Back` navigation back stack.
 * 6. Korean i18n parity across Threads, Bots, Inbox, Library, and Settings checklist/headers.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko")
class Beta12FastSyncAndParityTest {

    private class InMemorySecretStore : SecureSecretStore {
        private val map = java.util.concurrent.ConcurrentHashMap<String, String>()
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
        ApplicationProvider.getApplicationContext<Context>()
            .getSharedPreferences("goat2_cards_cursors_v1", Context.MODE_PRIVATE)
            .edit()
            .clear()
            .commit()
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun locateAppSrcDir(): File {
        val candidates = listOf(
            File("src"),
            File("app/src"),
            File("apps/mobile-android/app/src"),
        )
        return candidates.firstOrNull { File(it, "main/java/si/goat/mobile").isDirectory }
            ?: error("Could not locate apps/mobile-android/app/src from ${File(".").absolutePath}")
    }

    private fun seedHost(store: InMemorySecretStore, envId: String, label: String) {
        val arr = JSONArray().put(
            JSONObject()
                .put("environmentId", envId)
                .put("label", label)
                .put("nodeId", "pen-node-$envId")
                .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                .put("deviceId", "dev-$envId")
                .put("relays", JSONArray().put("wss://relay.example.test"))
                .put("direct", JSONArray()),
        )
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, arr.toString())
    }

    /** What a computer says first on every connection. The phone asks for cards after it. */
    private fun FakeNativeClientBridge.sayHello(envId: String, socketId: String) =
        emitInboundFrame(envId, socketId, """{"type":"phone_hello","environmentId":"$envId","hello":{"capabilities":[]}}""")

    private fun cardChangedFrame(idx: Int, subId: String = "sub-cards-1"): String =
        JSONObject()
            .put("type", "card_changed")
            .put("subId", subId)
            .put(
                "card",
                JSONObject()
                    .put("id", "thr-burst-$idx")
                    .put("title", "Thread $idx")
                    .put("status", "idle")
                    .put("updatedAt", "2026-12-21T00:00:00Z"),
            )
            .toString()

    // ---- 1. client_ws.zstd/1 Compression on Machine Socket onOpen ----

    @Test
    fun directAndStubAdaptersExportZeroReflectionOfferClientWsZstd() {
        val srcDir = locateAppSrcDir()
        val directSrc = File(srcDir, "uniffiDirect/java/si/goat/mobile/core/ffi/DirectNativeClientListenersUniFfi.kt").readText()
        val stubSrc = File(srcDir, "uniffiStub/java/si/goat/mobile/core/ffi/DirectNativeClientListenersUniFfi.kt").readText()
        val bridgeSrc = File(srcDir, "main/java/si/goat/mobile/core/ffi/UniFFINativeClientBridge.kt").readText()

        assertTrue("uniffiDirect must wire PenTransportManager.offerClientWsZstd", directSrc.contains("offerClientWsZstd"))
        assertTrue("uniffiStub must declare matching offerClientWsZstd stub", stubSrc.contains("offerClientWsZstd"))
        assertTrue("UniFFINativeClientBridge must wire offerClientWsZstd on non-speech sockets", bridgeSrc.contains("offerClientWsZstd"))
        assertFalse("DirectNativeClientListenersUniFfi must remain zero-reflection", directSrc.contains("java.lang.reflect"))
    }

    @Test
    fun machineSocketOffersClientWsZstdBeforeSubscribeCardsAndSkipsSpeechRoutes() = runTest {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val store = InMemorySecretStore()
        seedHost(store, "env-zstd", "jun's MacBook Pro")
        val bridge = FakeNativeClientBridge()

        LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = mainDispatcher,
            applicationContext = ctx,
            clockMs = { 10_000L },
        )
        runCurrent()
        val sockId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-zstd",
                socketId = sockId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        runCurrent()
        bridge.sayHello("env-zstd", sockId)
        runCurrent()

        assertEquals(1, bridge.offeredZstdSockets.size)
        val (offeredSock, reqId, includeSchemaBinary) = bridge.offeredZstdSockets.first()
        assertEquals(sockId, offeredSock)
        assertTrue(reqId.startsWith("transport-"))
        assertFalse("includeSchemaBinary must be false until SchemaBinary outbound encoding is wired", includeSchemaBinary)

        val zstdIndex = bridge.wireEventLog.indexOfFirst { it.startsWith("offer_zstd:") }
        val cardsSubIndex = bridge.wireEventLog.indexOfFirst { it == "subscribe:${LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS}" }
        assertTrue("offer_zstd must precede initial subscribe_cards (log=${bridge.wireEventLog})", zstdIndex in 0 until cardsSubIndex)

        // Verify Dispatcher.onOpen invokes onOfferZstd right after attach and skips when onOfferZstd == null (speech route).
        val order = CopyOnWriteArrayList<String>()
        val directExecutor = java.util.concurrent.Executor { it.run() }
        val machineDispatcher = UniFFIPenSocketProxy.Dispatcher(
            environmentId = "env-zstd",
            callbackExecutor = directExecutor,
            onAttach = { _, _ -> order.add("attach"); 7L },
            onIngest = { _, _, _, _ -> },
            onSendRaw = { _, _ -> },
            onClosed = { _, _, _, _, _, _ -> },
            onInboundFrame = { _, _ -> },
            onOpenPath = { _, _ -> order.add("open_path") },
            onOfferZstd = { sid -> order.add("offer_zstd:$sid") },
        )
        machineDispatcher.onOpen("sock-m1", "DIRECT")
        assertEquals(listOf("attach", "offer_zstd:sock-m1", "open_path"), order.toList())
    }

    // ---- 2. Fast 5,000-Card Burst Batching + Unblocked bot_changed + Reset Ordering ----

    @Test
    fun burstOf5000CardChangedFramesCoalescesIntoBatchesAndUnblocksBotChangedAfterReset() {
        val workerPool = Executors.newFixedThreadPool(2)
        try {
            val serialExecutor = UniFFIPenSocketProxy.PerKeySerializingExecutor(workerPool)
            val ingestedFrames = CopyOnWriteArrayList<String>()
            val inboundFrames = CopyOnWriteArrayList<String>()
            val orderLog = CopyOnWriteArrayList<String>()
            val caughtUpLatch = CountDownLatch(1)
            val botArrivedAtIngestIndex = AtomicInteger(-1)

            val totalCards = 5_000
            val prebuiltFrames = Array(totalCards) { i -> cardChangedFrame(i, subId = "sub-1") }
            val releaseBurstLatch = CountDownLatch(1)
            val resetStartedLatch = CountDownLatch(1)

            val dispatcher = UniFFIPenSocketProxy.Dispatcher(
                environmentId = "env-mbp",
                callbackExecutor = serialExecutor,
                onAttach = { _, _ -> 1L },
                onIngest = { _, _, text, _ ->
                    val type = UniFFIPenSocketProxy.extractTopLevelFrameType(text)
                    if (type == "cards_reset") {
                        resetStartedLatch.countDown()
                        releaseBurstLatch.await(5, TimeUnit.SECONDS)
                    }
                    val idx = ingestedFrames.size
                    ingestedFrames.add(text)
                    if (type == "cards_reset" || type == "bot_changed" || type == "cards_caught_up") {
                        orderLog.add(type)
                    }
                    if (type == "bot_changed") {
                        botArrivedAtIngestIndex.compareAndSet(-1, idx)
                    }
                },
                onSendRaw = { _, _ -> },
                onClosed = { _, _, _, _, _, _ -> },
                onInboundFrame = { _, text ->
                    inboundFrames.add(text)
                    if (UniFFIPenSocketProxy.extractTopLevelFrameType(text) == "cards_caught_up") {
                        caughtUpLatch.countDown()
                    }
                },
            )

            dispatcher.onOpen("sock-mbp-1", "DIRECT")
            dispatcher.onTextFrame("sock-mbp-1", """{"type":"cards_reset","subId":"sub-1"}""")
            assertTrue(resetStartedLatch.await(5, TimeUnit.SECONDS))
            for (frame in prebuiltFrames) {
                dispatcher.onTextFrame("sock-mbp-1", frame)
            }
            dispatcher.onTextFrame(
                "sock-mbp-1",
                """{"type":"bot_changed","subId":"sub-1","bot":{"botId":"main","role":"main","name":"GOAT","sessionThreadId":"thr_bot_main"}}""",
            )
            dispatcher.onTextFrame(
                "sock-mbp-1",
                """{"type":"cards_caught_up","subId":"sub-1","cursor":{"local":{"seq":5000}}}""",
            )
            releaseBurstLatch.countDown()

            assertTrue("5,000-card burst + bot_changed + caught_up should finish promptly", caughtUpLatch.await(15, TimeUnit.SECONDS))

            // 5,000 card_changed frames MUST coalesce into ~20 cards_changed batches (<= 256 cards each),
            // NOT 5,000 individual ingestRawFrame calls!
            assertTrue(
                "Expected <= 100 total ingest calls for 5,000 coalesced cards (got ${ingestedFrames.size})",
                ingestedFrames.size <= 100,
            )

            var decodedCards = 0
            var maxBatchSize = 0
            for (frame in ingestedFrames) {
                val obj = JSONObject(frame)
                if (obj.optString("type") == "cards_changed") {
                    val len = obj.optJSONArray("cards")?.length() ?: 0
                    decodedCards += len
                    if (len > maxBatchSize) maxBatchSize = len
                } else if (obj.optString("type") == "card_changed") {
                    decodedCards += 1
                }
            }
            assertEquals("All 5,000 cards must survive coalescing without loss", totalCards, decodedCards)
            assertTrue("Each coalesced cards_changed batch must be <= 256 cards (got $maxBatchSize)", maxBatchSize in 2..256)

            // cards_reset MUST precede bot_changed, and bot_changed MUST precede cards_caught_up.
            assertEquals(listOf("cards_reset", "bot_changed", "cards_caught_up"), orderLog.toList())
            assertTrue(
                "bot_changed must NOT be starved behind all card batches (arrived at index ${botArrivedAtIngestIndex.get()} / ${ingestedFrames.size})",
                botArrivedAtIngestIndex.get() in 1 until (ingestedFrames.size - 1),
            )
        } finally {
            workerPool.shutdownNow()
        }
    }

    @Test
    fun botSessionAdapterSkipsNonBotCodingThreadCardChangedWithoutWork() {
        val adapter = RustWave2BotSessionAdapter.create()
        val codingCard = JSONObject()
            .put("type", "card_changed")
            .put("subId", "sub-1")
            .put(
                "card",
                JSONObject()
                    .put("id", "thr_regular_coding_123")
                    .put("title", "Regular Coding Thread")
                    .put("status", "running"),
            )
            .toString()
        val env = adapter.ingestHostFrameJson("env-1", codingCard, 1_000L)
        val payload = JSONObject(env.payloadJson)
        assertTrue(
            "Non-bot coding card_changed should be skipped cleanly by bot session adapter",
            payload.optBoolean("skipped", false),
        )
    }

    // ---- 3. Cursor `after` Persistence Across Reconnects & Cold Restarts + Reset ----

    @Test
    fun cardsCaughtUpCursorPersistsAcrossColdRestartWithoutProjectPageAndResetsOnCardsReset() = runTest {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val store = InMemorySecretStore()
        seedHost(store, "env-mbp", "jun's MacBook Pro")

        // Session 1: initial connect -> no cursor yet -> projectPage sent -> receives full wire cards
        // (including a UUID botSession=true card) -> cards_caught_up persists lossless baseline + cursor.
        val bridge1 = FakeNativeClientBridge()
        val client1 = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge1,
            secretStore = store,
            ioDispatcher = mainDispatcher,
            applicationContext = ctx,
            clockMs = { 10_000L },
        )
        runCurrent()
        val sock1 = bridge1.openedManagedSockets.last().second.socketId
        bridge1.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-mbp",
                socketId = sock1,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        runCurrent()
        bridge1.sayHello("env-mbp", sock1)
        runCurrent()

        val initialSub = bridge1.sentSubscriptions.first { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS }
        assertNull("Cold install with no baseline must not send after cursor", initialSub.cursor)
        assertTrue("Initial subscribe_cards must include projectPage", initialSub.paramsJson.orEmpty().contains("projectPage"))

        bridge1.emitInboundFrame(
            "env-mbp",
            sock1,
            """{"type":"card_changed","subId":"sub-1","card":{"id":"thr-existing-1","title":"Existing Thread","status":"idle","settledAt":"2026-12-21T00:00:00Z","updatedAt":"2026-12-21T00:00:00Z"}}""",
        )
        bridge1.emitInboundFrame(
            "env-mbp",
            sock1,
            """{"type":"card_changed","subId":"sub-1","card":{"id":"thr-uuid-bot","title":"UUID Bot","botSession":true,"status":"needs_you","updatedAt":"2026-12-21T00:01:00Z"}}""",
        )
        val savedCursorJson = """{"local":{"seq":9598}}"""
        bridge1.emitInboundFrame(
            "env-mbp",
            sock1,
            """{"type":"cards_caught_up","subId":"sub-1","cursor":$savedCursorJson}""",
        )
        runCurrent()

        // Session 2 (cold restart): MUST restore lossless baseline (including botSession & settled metadata!)
        // and send persisted `after` WITHOUT `projectPage`!
        val bridge2 = FakeNativeClientBridge()
        val client2 = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge2,
            secretStore = store,
            ioDispatcher = mainDispatcher,
            applicationContext = ctx,
            clockMs = { 20_000L },
        )
        runCurrent()
        val sock2 = bridge2.openedManagedSockets.last().second.socketId
        bridge2.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-mbp",
                socketId = sock2,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        runCurrent()
        bridge2.sayHello("env-mbp", sock2)
        runCurrent()

        val resumedSub = bridge2.sentSubscriptions.first { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS }
        assertNotNull("Cold restart with matched lossless baseline must send persisted after cursor", resumedSub.cursor)
        assertEquals(9598, JSONObject(resumedSub.cursor!!).getJSONObject("local").getInt("seq"))
        assertFalse(
            "subscribe_cards with after cursor MUST NOT include projectPage",
            resumedSub.paramsJson.orEmpty().contains("projectPage"),
        )
        val restoredBotMeta = client2.threadsListMetadata.value["env-mbp::thr-uuid-bot"]
        assertTrue("Cold restart baseline must preserve botSession metadata losslessly", restoredBotMeta?.isBotSession == true)
        val restoredSettledMeta = client2.threadsListMetadata.value["env-mbp::thr-existing-1"]
        assertTrue("Cold restart baseline must preserve settled metadata losslessly", restoredSettledMeta?.isSettled == true)

        // Partial projectPage (`remaining > 0`) MUST suppress cursor persistence and remain
        // monotonically sticky even after the final browse page arrives (`remaining == 0`)
        // until a full local `cards_reset`, so no truncated baseline can ever overwrite disk.
        bridge2.emitInboundFrame(
            "env-mbp",
            sock2,
            """{"type":"card_page","subId":"sub-2","pages":[{"projectId":"p1","before":"c-1","totalCount":500,"remaining":480}]}""",
        )
        bridge2.emitInboundFrame(
            "env-mbp",
            sock2,
            """{"type":"cards_caught_up","subId":"sub-2","cursor":{"local":{"seq":9600}}}""",
        )
        runCurrent()
        assertNull("Partial page snapshot must clear resumable cursor", client2.runtime.frames.cardsCursorFor("env-mbp"))

        bridge2.emitInboundFrame(
            "env-mbp",
            sock2,
            """{"type":"card_page","subId":"sub-2","pages":[{"projectId":"p1","before":null,"totalCount":500,"remaining":0}]}""",
        )
        bridge2.emitInboundFrame(
            "env-mbp",
            sock2,
            """{"type":"card_changed","subId":"sub-2","card":{"id":"thr-live-after-partial","title":"Live Only","status":"idle","updatedAt":"2026-12-21T00:04:00Z"}}""",
        )
        bridge2.emitInboundFrame(
            "env-mbp",
            sock2,
            """{"type":"cards_caught_up","subId":"sub-2","cursor":{"local":{"seq":9650}}}""",
        )
        runCurrent()
        assertNull(
            "Partial boot must stay cursorless even after final card_page(remaining=0)",
            client2.runtime.frames.cardsCursorFor("env-mbp"),
        )
        assertNull(
            "Partial boot must never persist a truncated baseline",
            client2.runtime.frames.persistableCardsBaselineJson("env-mbp"),
        )

        // Restore non-partial cursor then verify local cards_reset clears persisted baseline cleanly.
        bridge2.emitInboundFrame("env-mbp", sock2, """{"type":"cards_reset","subId":"sub-3"}""")
        bridge2.emitInboundFrame(
            "env-mbp",
            sock2,
            """{"type":"card_changed","subId":"sub-3","card":{"id":"thr-post-reset","title":"Post Reset","status":"idle","updatedAt":"2026-12-21T00:05:00Z"}}""",
        )
        bridge2.emitInboundFrame(
            "env-mbp",
            sock2,
            """{"type":"cards_caught_up","subId":"sub-3","cursor":{"local":{"seq":9700}}}""",
        )
        runCurrent()
        bridge2.emitInboundFrame("env-mbp", sock2, """{"type":"cards_reset","subId":"sub-4"}""")
        runCurrent()

        val bridge3 = FakeNativeClientBridge()
        LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge3,
            secretStore = store,
            ioDispatcher = mainDispatcher,
            applicationContext = ctx,
            clockMs = { 30_000L },
        )
        runCurrent()
        val sock3 = bridge3.openedManagedSockets.last().second.socketId
        bridge3.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-mbp",
                socketId = sock3,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        runCurrent()
        bridge3.sayHello("env-mbp", sock3)
        runCurrent()
        val afterResetSub = bridge3.sentSubscriptions.first { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS }
        assertNull("cards_reset must clear persisted cursor", afterResetSub.cursor)
        assertTrue("Fresh subscribe_cards after cards_reset must restore projectPage", afterResetSub.paramsJson.orEmpty().contains("projectPage"))
        assertNotNull(client1)
        assertNotNull(client2)
    }

    @Test
    fun midBurstLocalCardsResetDropsStaleBulkBarriersAndNeverWipesPostResetCards() {
        val workerPool = Executors.newFixedThreadPool(2)
        try {
            val serialExecutor = UniFFIPenSocketProxy.PerKeySerializingExecutor(workerPool)
            val ingestedFrames = CopyOnWriteArrayList<String>()
            val firstCardStarted = CountDownLatch(1)
            val allowContinue = CountDownLatch(1)
            val postCaughtUp = CountDownLatch(1)

            val dispatcher = UniFFIPenSocketProxy.Dispatcher(
                environmentId = "env-reset",
                callbackExecutor = serialExecutor,
                onAttach = { _, _ -> 1L },
                onIngest = { _, _, text, _ ->
                    if (text.contains("thr-stale-0")) {
                        firstCardStarted.countDown()
                        allowContinue.await(5, TimeUnit.SECONDS)
                    }
                    ingestedFrames.add(text)
                    if (text.contains("\"seq\":200")) {
                        postCaughtUp.countDown()
                    }
                },
                onSendRaw = { _, _ -> },
                onClosed = { _, _, _, _, _, _ -> },
                onInboundFrame = { _, _ -> },
            )

            dispatcher.onOpen("sock-r1", "DIRECT")
            // Stale pre-reset card starts draining on worker; queue stale bulk barriers + local cards_reset + post-reset frames.
            dispatcher.onTextFrame("sock-r1", """{"type":"card_changed","subId":"s1","card":{"id":"thr-stale-0","title":"Stale0"}}""")
            assertTrue(firstCardStarted.await(5, TimeUnit.SECONDS))
            dispatcher.onTextFrame("sock-r1", """{"type":"card_changed","subId":"s1","card":{"id":"thr-stale-1","title":"Stale1"}}""")
            dispatcher.onTextFrame("sock-r1", """{"type":"card_removed","subId":"s1","threadId":"thr-post-1"}""")
            dispatcher.onTextFrame("sock-r1", """{"type":"cards_caught_up","subId":"s1","cursor":{"local":{"seq":100}}}""")
            // Local cards_reset arrives, followed by post-reset card and post-reset caught_up:
            dispatcher.onTextFrame("sock-r1", """{"type":"cards_reset","subId":"s2"}""")
            dispatcher.onTextFrame("sock-r1", """{"type":"card_changed","subId":"s2","card":{"id":"thr-post-1","title":"Post1"}}""")
            dispatcher.onTextFrame("sock-r1", """{"type":"cards_caught_up","subId":"s2","cursor":{"local":{"seq":200}}}""")
            allowContinue.countDown()

            assertTrue("Post-reset cards_caught_up must complete", postCaughtUp.await(10, TimeUnit.SECONDS))

            val resetIdx = ingestedFrames.indexOfFirst { it.contains("\"cards_reset\"") }
            val postCardIdx = ingestedFrames.indexOfFirst { it.contains("thr-post-1") && !it.contains("card_removed") }
            val staleRemovedIdx = ingestedFrames.indexOfFirst { it.contains("card_removed") }
            val staleCaughtUpIdx = ingestedFrames.indexOfFirst { it.contains("\"seq\":100") }

            assertTrue("Local cards_reset must run", resetIdx >= 0)
            assertTrue("Post-reset card must run strictly AFTER cards_reset (reset=$resetIdx, post=$postCardIdx)", postCardIdx > resetIdx)
            assertEquals("Stale pre-reset card_removed must be dropped after local cards_reset", -1, staleRemovedIdx)
            assertEquals("Stale pre-reset cards_caught_up must be dropped after local cards_reset", -1, staleCaughtUpIdx)
        } finally {
            workerPool.shutdownNow()
        }
    }

    @Test
    fun retryBotRosterInPlaceOnConnectedHostAcceptsBotChangedUnderNewSubIdWithoutCardsReset() = runTest {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val store = InMemorySecretStore()
        seedHost(store, "env-mbp", "jun's MacBook Pro")
        val bridge = FakeNativeClientBridge()

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = mainDispatcher,
            applicationContext = ctx,
            clockMs = { 10_000L },
        )
        runCurrent()
        val sock = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-mbp",
                socketId = sock,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        runCurrent()

        // First sub binds botRoster to sub-old and fails/errors.
        bridge.emitInboundFrame("env-mbp", sock, """{"type":"cards_reset","subId":"sub-old"}""")
        bridge.emitInboundFrame("env-mbp", sock, """{"type":"error","subId":"sub-old","code":"timeout","message":"slow"}""")
        runCurrent()
        assertEquals(BotRosterPhase.FAILED, client.botRoster.value.phase)

        val topicsBeforeRetry = bridge.sentSubscriptions.count { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROJECTS }
        val result = client.retryBotRoster()
        runCurrent()
        assertEquals(si.goat.mobile.core.auth.CoreActionResult.Accepted, result)
        assertEquals(
            "In-place retry must NOT replay unrelated host topics like subscribe_projects",
            topicsBeforeRetry,
            bridge.sentSubscriptions.count { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROJECTS },
        )

        // Host responds on a new subId WITHOUT cards_reset (valid after cursor / delta path):
        bridge.emitInboundFrame(
            "env-mbp",
            sock,
            """{"type":"bot_changed","subId":"sub-new","bot":{"botId":"main","role":"main","name":"GOAT","sessionThreadId":"thr_main"}}""",
        )
        bridge.emitInboundFrame("env-mbp", sock, """{"type":"cards_caught_up","subId":"sub-new","cursor":{"local":{"seq":42}}}""")
        runCurrent()
        assertEquals(BotRosterPhase.READY, client.botRoster.value.phase)
        assertEquals(1, client.botRoster.value.entries.size)
        assertEquals("GOAT", client.botRoster.value.entries.single().name)
    }

    @Test
    fun botSessionFrameFilterPreservesApprovalsThreadEventsErrorsAndCardRemoved() {
        assertTrue(RustWave2BotSessionAdapter.shouldForwardFrameToBotSession("""{"type":"list_bots_result","bots":[]}"""))
        assertTrue(RustWave2BotSessionAdapter.shouldForwardFrameToBotSession("""{"type":"thread_event","threadId":"thr_1"}"""))
        assertTrue(RustWave2BotSessionAdapter.shouldForwardFrameToBotSession("""{"type":"request.opened","requestId":"r1"}"""))
        assertTrue(RustWave2BotSessionAdapter.shouldForwardFrameToBotSession("""{"type":"error","subId":"s1"}"""))
        assertTrue(RustWave2BotSessionAdapter.shouldForwardFrameToBotSession("""{"type":"card_removed","subId":"s1","threadId":"thr_uuid"}"""))
        assertTrue(RustWave2BotSessionAdapter.shouldForwardFrameToBotSession("""{"type":"card_changed","card":{"id":"t1","botSession": true}}"""))
        assertTrue(RustWave2BotSessionAdapter.shouldForwardFrameToBotSession("""{"type":"card_changed","card":{"id":"t1","bot_id":"b1"}}"""))
        assertFalse(RustWave2BotSessionAdapter.shouldForwardFrameToBotSession("""{"type":"card_changed","card":{"id":"thr_user","title":"Regular"}}"""))
    }

    // ---- 4. Threads Tab Bot-Thread Exclusion & Collapsible `> Bots · N running` Fold ----

    @Test
    fun botThreadsAreExcludedFromPriorityThreadsSettledAndRunningCodingBotWorkFoldsAbovePriority() {
        val nowMs = 1_766_300_000_000L
        fun parseCard(rawJson: String): Pair<ThreadSummary, si.goat.mobile.features.threads.ThreadListItemMetadata> {
            val obj = JSONObject(rawJson)
            val parsed = LiveThreadCardParser.parseThreadCard("env-1", "MBP", emptyMap(), obj, nowMs)!!
            val meta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
                transportEnvironmentId = "env-1",
                scopedId = parsed.first.id,
                cardEnvId = parsed.first.environmentId,
                projectNames = emptyMap(),
                projectRootsById = emptyMap(),
                obj = obj,
                nowMs = nowMs,
            )
            return parsed.first to meta
        }

        val (regularPriority, regularPriorityMeta) = parseCard(
            """{"id":"thr_user_priority","title":"User Priority","status":"needs_you","needsYou":{"kind":"approval"},"updatedAt":"2026-12-21T00:10:00Z"}""",
        )
        val (regularActive, regularActiveMeta) = parseCard(
            """{"id":"thr_user_active","title":"User Active","status":"idle","settledOverride":"active","updatedAt":"2026-12-21T00:09:00Z"}""",
        )
        val (botPrefixSession, botPrefixMeta) = parseCard(
            """{"id":"goat-bot-session:conv-1","title":"GOAT Bot","status":"running","activeRunId":"run-1","needsYou":{"kind":"approval"},"updatedAt":"2026-12-21T00:11:00Z"}""",
        )
        val (channelBot, channelBotMeta) = parseCard(
            """{"id":"channel-bot:main","title":"Channel Main","status":"needs_you","updatedAt":"2026-12-21T00:11:00Z"}""",
        )
        val (memberBot, memberBotMeta) = parseCard(
            """{"id":"channel-member-bot:writer","title":"Writer Bot","status":"idle","settledAt":"2026-12-21T00:01:00Z","updatedAt":"2026-12-21T00:01:00Z"}""",
        )
        val (uuidBotSession, uuidBotSessionMeta) = parseCard(
            """{"id":"thr_uuid_bot_session_1","title":"UUID Bot Session","botSession":true,"status":"needs_you","needsYou":{"kind":"question"},"updatedAt":"2026-12-21T00:12:00Z"}""",
        )
        val (botCodingRunning, botCodingRunningMeta) = parseCard(
            """{"id":"thr_bot_coding_1","title":"Bot Refactor PR","botWorkKind":"coding","botId":"bot-1","status":"running","activeRunId":"run-code-1","updatedAt":"2026-12-21T00:13:00Z"}""",
        )
        val (botCodingChild, botCodingChildMeta) = parseCard(
            """{"id":"thr_bot_coding_child","title":"Subagent child","status":"needs_you","launchedBy":{"kind":"launch","threadId":"thr_bot_coding_1","via":"launch"},"updatedAt":"2026-12-21T00:13:30Z"}""",
        )
        val (botGeneralWork, botGeneralMeta) = parseCard(
            """{"id":"thr_bot_general_1","title":"Bot General Check","botWorkKind":"general","status":"needs_you","updatedAt":"2026-12-21T00:14:00Z"}""",
        )
        val (knownRosterSession, knownRosterSessionMeta) = parseCard(
            """{"id":"thr_known_roster_session","title":"Roster Session UUID","status":"needs_you","updatedAt":"2026-12-21T00:15:00Z"}""",
        )
        val (promotedCoding, promotedCodingMeta) = parseCard(
            """{"id":"thr_promoted_coding","title":"Promoted Bot Task","botWorkKind":"coding","status":"running","activeRunId":"run-prom","launchedBy":{"kind":"promotion","threadId":"thr_bot_coding_1"},"updatedAt":"2026-12-21T00:16:00Z"}""",
        )

        val allPairs = listOf(
            regularPriority to regularPriorityMeta,
            regularActive to regularActiveMeta,
            botPrefixSession to botPrefixMeta,
            channelBot to channelBotMeta,
            memberBot to memberBotMeta,
            uuidBotSession to uuidBotSessionMeta,
            botCodingRunning to botCodingRunningMeta,
            botCodingChild to botCodingChildMeta,
            botGeneralWork to botGeneralMeta,
            knownRosterSession to knownRosterSessionMeta,
            promotedCoding to promotedCodingMeta,
        )

        val partition = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = allPairs.map { it.first },
                metadataByThreadId = allPairs.associate { it.first.id to it.second },
                nowEpochMs = nowMs,
                bots = listOf(
                    BotSummary(
                        id = "bot-1",
                        name = "CoderBot",
                        environmentName = "MBP",
                        status = BotRunStatus.ONLINE,
                        statusDetail = "",
                        activeThreadCount = 1,
                        rosterEnvironmentId = "env-1",
                        sessionThreadId = "thr_known_roster_session",
                    ),
                ),
            ),
        )

        val regularRowIds = partition.entries
            .filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .map { it.thread.id }
            .toSet()

        assertTrue("User Priority thread must stay visible", regularPriority.id in regularRowIds)
        assertTrue("User Active thread must stay visible", regularActive.id in regularRowIds)
        assertTrue("Promoted coding-bot thread stays in main list (never duplicated in Bots fold)", promotedCoding.id in regularRowIds)
        assertFalse("goat-bot-session must NEVER appear in Priority/Threads", botPrefixSession.id in regularRowIds)
        assertFalse("channel-bot must NEVER appear in Priority/Threads", channelBot.id in regularRowIds)
        assertFalse("channel-member-bot must NEVER appear in Settled/Threads", memberBot.id in regularRowIds)
        assertFalse("UUID thread with botSession=true must NEVER appear in Priority/Threads", uuidBotSession.id in regularRowIds)
        assertFalse("botWorkKind=coding thread must NEVER appear in Priority/Threads", botCodingRunning.id in regularRowIds)
        assertFalse("Child of bot thread must NEVER leak into Priority/Threads", botCodingChild.id in regularRowIds)
        assertFalse("botWorkKind=general thread must NEVER leak into Priority/Threads", botGeneralWork.id in regularRowIds)
        assertFalse("Known roster sessionThreadId must NEVER appear in Priority/Threads", knownRosterSession.id in regularRowIds)
        assertEquals("Settled count must exclude channel-member-bot", 0, partition.settledTotalCount)

        // Verify collapsible `> Bots · 1 running` header appears ABOVE Priority (collapsed by default),
        // and expands cleanly to show the running bot coding row!
        val firstEntry = partition.entries.firstOrNull() as? ThreadListV2Entry.BotsFoldHeader
        assertNotNull("Collapsible BotsFoldHeader must appear above Priority", firstEntry)
        assertEquals(1, firstEntry!!.count)
        assertFalse("BotsFoldHeader defaults to collapsed", firstEntry.expanded)
        val priorityIndex = partition.entries.indexOfFirst { it is ThreadListV2Entry.PriorityHeader }
        assertEquals("PriorityHeader must come right after collapsed BotsFoldHeader", 1, priorityIndex)

        val expandedPartition = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = allPairs.map { it.first },
                metadataByThreadId = allPairs.associate { it.first.id to it.second },
                nowEpochMs = nowMs,
                botsFoldExpanded = true,
                bots = listOf(
                    BotSummary(
                        id = "bot-1",
                        name = "CoderBot",
                        environmentName = "MBP",
                        status = BotRunStatus.ONLINE,
                        statusDetail = "",
                        activeThreadCount = 1,
                        rosterEnvironmentId = "env-1",
                        sessionThreadId = "thr_known_roster_session",
                    ),
                ),
            ),
        )
        val foldRows = expandedPartition.entries.filterIsInstance<ThreadListV2Entry.BotsFoldRow>()
        assertEquals(1, foldRows.size)
        assertEquals(botCodingRunning.id, foldRows.first().thread.id)
        assertEquals("CoderBot", foldRows.first().botName)
    }

    // ---- 5. Bots Try again In-Place + Library Default Online Machine + Nav Back Stack ----

    @Test
    fun botsSyncingTryAgainRefreshesInPlaceInsteadOfPushingManageMachines() {
        val syncingRoster = BotRosterSnapshot(
            environmentId = "env-mbp",
            computerLabel = "jun's MacBook Pro",
            phase = BotRosterPhase.PENDING,
            connected = true,
            reading = true,
            canRetry = true,
        )
        assertEquals(
            "Bots syncing state MUST use in-place RETRY (never push Manage Machines/Settings)",
            BotsRecoveryKind.RETRY,
            resolveBotsRecoveryKind(syncingRoster, waiting = true, resolvedFailure = null),
        )
        val revokedRoster = syncingRoster.copy(phase = BotRosterPhase.REFUSED, refusedBy = "jun's MacBook Pro", canRetry = false)
        assertEquals(
            BotsRecoveryKind.MANAGE_MACHINES,
            resolveBotsRecoveryKind(revokedRoster, waiting = false, resolvedFailure = "Refused"),
        )
    }

    @Test
    fun libraryDefaultsToConnectedOnlinePrimaryMachineInsteadOfOfflinePeerCc01() {
        val machines = listOf(
            FleetMachine(id = "cc-01", label = "cc-01", status = FleetStatus.OFFLINE),
            FleetMachine(id = "studio-1", label = "Mac Studio", status = FleetStatus.ONLINE),
            FleetMachine(id = "mbp-hub", label = "jun's MacBook Pro", status = FleetStatus.ONLINE),
        )
        val ordered = orderedLibraryMachines(machines, activity = emptyMap(), activeHostId = "mbp-hub")
        assertEquals("Active online primary machine must sort first ahead of offline cc-01", "mbp-hub", ordered.first().id)

        // Even if stale SharedPreferences saved offline "cc-01", Library must prefer online primary when online hosts exist.
        val selection = LibraryMachineSelection(lastBrowsableId = "cc-01")
        val resolved = selection.resolve(
            sharedId = null,
            sharedRevision = 1L,
            browsableIds = ordered.map { it.id },
            remoteIds = emptySet(),
            onlineIds = setOf("mbp-hub", "studio-1"),
            preferredActiveId = "mbp-hub",
        )
        assertEquals("Library must default to connected primary mbp-hub, never offline cc-01", "mbp-hub", resolved)
    }

    @Test
    fun libraryAvatarDrawerDevicesBackReturnsCleanlyToLibraryNeverSettings() {
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.Settings) {}
            register(GoatRouteName.SettingsEnvironments) {}
            register(GoatRouteName.SettingsAccount) {}
        }
        val state = GoatNavigationState()
        val navigator = GoatNavigator(state, registry)
        navigator.selectTab(WorkspaceTab.LIBRARY)

        assertEquals(WorkspaceTab.LIBRARY, navigator.selectedTab)
        assertTrue(navigator.stack.isEmpty())

        // Library -> Avatar Drawer -> Devices -> Back MUST return cleanly to Library (never Settings!)
        openAccountMenuRow(navigator, AccountMenuRow.PAIRED_HOSTS, mediaTarget = null)
        assertEquals(listOf(GoatRouteName.SettingsEnvironments), navigator.stack.map { it.route.name })
        assertTrue(navigator.goBack())
        assertTrue("Back from Devices opened via Avatar Drawer must pop straight to Library", navigator.stack.isEmpty())
        assertEquals(WorkspaceTab.LIBRARY, navigator.selectedTab)
    }

    // ---- 6. Korean i18n Parity ----

    @Test
    fun koreanStringsAreWiredAndLocalizedForBeta12ParityGaps() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        fun assertKo(resId: Int, englishForbidden: String) {
            val value = ctx.getString(resId)
            assertTrue(
                "Expected Korean translation (not '$englishForbidden'), got '$value'",
                value.isNotBlank() && !value.equals(englishForbidden, ignoreCase = true),
            )
            assertTrue(
                "Expected Hangul characters in Korean string '$value'",
                value.any { it in '\uAC00'..'\uD7A3' },
            )
        }

        assertKo(R.string.threads_all_projects, "All projects")
        assertKo(R.string.fleet_all_machines, "All machines")
        assertKo(R.string.threads_terminals, "Terminals")
        assertKo(R.string.bot_roster_sync, "Syncing your bots and recent activity.")
        assertKo(R.string.bot_roster_retry, "Try again")
        assertKo(R.string.inbox_queue_grouped, "Grouped")
        assertKo(R.string.inbox_queue_focus, "Focus")
        assertKo(R.string.inbox_queue_questions, "Questions")
        assertKo(R.string.library_rn_817047065121ef0c, "Artifacts")
        assertKo(R.string.settings_suite_checklist_header, "Setup checklist")
        assertKo(R.string.settings_suite_checklist_hide, "Hide checklist")
        assertKo(R.string.settings_suite_change_machine, "Change machine")
        assertKo(R.string.bot_roster_bots, "Bots")
        assertKo(R.string.inbox_queue_history, "Decision history")
        assertKo(R.string.settings_suite_done, "Done")
        assertKo(R.string.threads_section_priority, "Priority")
        assertKo(R.string.threads_section_settled, "Settled")
        assertKo(R.string.settings_suite_checklist_step_pair_title, "Pair a computer")
        assertKo(R.string.settings_suite_checklist_step_verify_title, "Verify live connection")
        assertKo(R.string.settings_suite_checklist_step_notifications_title, "Enable notifications")
        assertKo(R.string.settings_suite_checklist_status_pending, "Not set up")
        assertTrue(ctx.getString(R.string.settings_suite_checklist_progress, 1, 3).any { it in '\uAC00'..'\uD7A3' })
        assertTrue(ctx.getString(R.string.threads_bots_running, 2).any { it in '\uAC00'..'\uD7A3' })
        assertTrue(ctx.getString(R.string.inbox_queue_need_you, 3).contains("3"))

        // Verify Compose files no longer hardcode English for Priority, Settled, Checklist steps, or All machines.
        val srcDir = locateAppSrcDir()
        val threadsSectionSrc = File(srcDir, "main/java/si/goat/mobile/features/threads/list/ThreadsSectionComponents.kt").readText()
        val threadsScreenSrc = File(srcDir, "main/java/si/goat/mobile/features/threads/list/ThreadsScreen.kt").readText()
        val settingsHubSrc = File(srcDir, "main/java/si/goat/mobile/features/settings/machines/SettingsHubScreen.kt").readText()
        val homeChromeSrc = File(srcDir, "main/java/si/goat/mobile/navigation/HomeChromeParts.kt").readText()

        assertFalse("ThreadsSectionComponents must localize Priority header", threadsSectionSrc.contains("\"Priority (\${entry.count})\""))
        assertFalse("ThreadsScreen must localize Threads divider", threadsScreenSrc.contains("label = \"Threads\""))
        assertFalse("SettingsHubScreen must localize checklist progress", settingsHubSrc.contains("SettingsChecklist.progress(doneCount, total)"))
        assertFalse("HomeChromeParts must localize All machines", homeChromeSrc.contains("text = \"All machines\""))
    }
}
