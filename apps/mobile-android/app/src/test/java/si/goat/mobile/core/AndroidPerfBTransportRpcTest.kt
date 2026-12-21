package si.goat.mobile.core

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.flow.launchIn
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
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
import si.goat.mobile.FakeNativeClientBridge
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.LiveGoatCoreClientOutboxSync
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeRpcOutboundFrame
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.core.models.WorkspaceSnapshot

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AndroidPerfBTransportRpcTest {

    data class FakePenTransportConfig(
        val channel: String,
        val pqMode: String,
        val enforceSocketCap: Boolean,
        val maxActiveSockets: Int,
        val maxPendingOpens: Int,
        val allowLoopbackDirect: Boolean,
        val enforceRelayAllowlist: Boolean,
    )

    data class FakeNativeClientConfig(
        val conversationsDbPath: String,
        val shellStorePath: String?,
        val engine: String,
        val conversationCache: String,
        val shellCache: String,
        val penTransport: FakePenTransportConfig,
    )

    @Suppress("unused")
    class ReflectionSampleRecord(
        val label: String,
        val count: Long,
        val flag: Boolean = true,
    ) {
        fun computeScore(delta: Int): Long = count + delta

        companion object {
            @JvmStatic
            fun staticCombine(a: String, b: Int): String = "$a:$b"
        }
    }

    enum class ReflectionSampleEnum { ALPHA, BETA }

    @Test
    fun penSocketCapRaisedAtLeast32For21MachineFleets() {
        val base = FakeNativeClientConfig(
            conversationsDbPath = "/tmp/c.db",
            shellStorePath = "/tmp/s.db",
            engine = "eng",
            conversationCache = "cc",
            shellCache = "sc",
            penTransport = FakePenTransportConfig(
                channel = "RELEASE",
                pqMode = "PREFER",
                enforceSocketCap = true,
                maxActiveSockets = 16,
                maxPendingOpens = 16,
                allowLoopbackDirect = false,
                enforceRelayAllowlist = true,
            ),
        )
        val overridden = UniFFINativeClientBridge.applyConfigOverrides(base, null, "RELEASE") as FakeNativeClientConfig
        assertTrue(
            "maxActiveSockets must be raised >= 32 (got ${overridden.penTransport.maxActiveSockets})",
            overridden.penTransport.maxActiveSockets >= 32,
        )
        assertTrue(
            "maxPendingOpens must be raised >= 32 (got ${overridden.penTransport.maxPendingOpens})",
            overridden.penTransport.maxPendingOpens >= 32,
        )
    }

    @Test
    fun reconnectStaggers21HostsIntoWavesAndAppliesBackoffJitter() = runTest {
        val hosts = (1..21).map { i ->
            PersistedPairedHost(
                environmentId = "env-$i",
                label = "Machine $i",
                nodeId = "node-$i",
                remoteNoisePubB64 = "pub-$i",
                deviceId = "dev-$i",
                relays = listOf("wss://relay.example"),
                direct = emptyList(),
                routeKind = ConnectionRouteKind.PEN_RELAY,
            )
        }
        val dialTimes = CopyOnWriteArrayList<Pair<String, Long>>()
        val reconnect = LiveGoatCoreClientReconnect(
            scope = backgroundScope,
            hostLookup = { id -> hosts.find { it.environmentId == id } },
            allHostsProvider = { hosts },
            isConnected = { false },
            hasPendingSocket = { false },
            reconnectHost = { h -> dialTimes.add(h.environmentId to testScheduler.currentTime) },
            jitterMsProvider = { envId, raw ->
                val idx = envId.substringAfter("-").toLongOrNull() ?: 0L
                (idx * 17L) % (raw / 4L + 1L)
            },
        )

        reconnect.retryOfflineHostsImmediately("foreground")
        runCurrent()

        val immediateCount = dialTimes.count { it.second == 0L }
        assertTrue(
            "21-host reconnect must enforce 1-hop <=${LiveGoatCoreClientReconnect.MAX_ACTIVE_MOBILE_SOCKETS} governor instead of dialing all 21 (immediate=$immediateCount)",
            immediateCount in 1..LiveGoatCoreClientReconnect.MAX_ACTIVE_MOBILE_SOCKETS,
        )
        advanceTimeBy(2_000L)
        runCurrent()
        assertTrue(
            "21-host reconnect must stay within 1-hop MAX_ACTIVE_MOBILE_SOCKETS cap (got ${dialTimes.size})",
            dialTimes.size in 1..LiveGoatCoreClientReconnect.MAX_ACTIVE_MOBILE_SOCKETS,
        )

        // Verify AWS Full Jitter (300ms..30s) spreads simultaneous drops across distinct timestamps
        dialTimes.clear()
        val dropStart = testScheduler.currentTime
        for (i in 1..6) {
            reconnect.scheduleBackoffIfEligible("env-$i")
        }
        advanceTimeBy(2_000L)
        runCurrent()
        val offsets = dialTimes.map { it.second - dropStart }.toSet()
        assertTrue(
            "Backoff Full Jitter must spread 6 dropped hosts across multiple timestamps (offsets=$offsets)",
            offsets.size >= 4,
        )
        assertTrue(
            "All Full Jitter attempt-0 delays must stay within [0, ${LiveGoatCoreClientReconnect.SUPERVISOR_BASE_DELAY_MS}ms] (offsets=$offsets)",
            offsets.all { it in 0L..LiveGoatCoreClientReconnect.SUPERVISOR_BASE_DELAY_MS },
        )
    }

    @Test
    fun reflectionHandlesAreCachedWithZeroRepeatedClassScans() {
        UniFFIReflectionSupport.resetCachesForTest()

        // Warm-up: 1 scan per distinct class / member family
        val constructed = UniFFIReflectionSupport.constructRecord(
            ReflectionSampleRecord::class.java,
            "warm",
            40L,
            true,
        ) as ReflectionSampleRecord
        assertEquals("warm", UniFFIReflectionSupport.readString(constructed, "label"))
        assertEquals(40L, UniFFIReflectionSupport.readLong(constructed, "count"))
        assertEquals(true, UniFFIReflectionSupport.readBoolean(constructed, "flag"))
        assertEquals(42L, UniFFIReflectionSupport.invokeInstance(constructed, "computeScore", 2))
        assertEquals("k:7", UniFFIReflectionSupport.invokeStatic(ReflectionSampleRecord::class.java, "staticCombine", "k", 7))
        assertEquals(
            ReflectionSampleEnum.BETA,
            UniFFIReflectionSupport.enumConstant(ReflectionSampleEnum::class.java.name, "BETA"),
        )

        val scansAfterWarmup = UniFFIReflectionSupport.reflectionScanCount.get()
        assertTrue("Expected cold warmup to populate caches (scans=$scansAfterWarmup)", scansAfterWarmup > 0L)

        // 200 hot calls must trigger ZERO additional clazz.methods / clazz.constructors scans
        repeat(200) { i ->
            val rec = UniFFIReflectionSupport.constructRecord(
                ReflectionSampleRecord::class.java,
                "hot-$i",
                i.toLong(),
                false,
            )
            assertEquals("hot-$i", UniFFIReflectionSupport.readString(rec, "label"))
            assertEquals(i.toLong(), UniFFIReflectionSupport.readLong(rec, "count"))
            assertEquals(false, UniFFIReflectionSupport.readBoolean(rec, "flag"))
            assertEquals(i.toLong() + 3L, UniFFIReflectionSupport.invokeInstance(rec, "computeScore", 3))
            assertEquals("k:$i", UniFFIReflectionSupport.invokeStatic(ReflectionSampleRecord::class.java, "staticCombine", "k", i))
            assertEquals(
                ReflectionSampleEnum.BETA,
                UniFFIReflectionSupport.enumConstant(ReflectionSampleEnum::class.java.name, "BETA"),
            )
        }
        assertEquals(
            "Hot FFI reflection calls must perform 0 additional class scans after warm-up",
            scansAfterWarmup,
            UniFFIReflectionSupport.reflectionScanCount.get(),
        )
    }

    @Test
    fun perKeySerializingExecutorPreventsCrossMachineHoLWhilePreservingPerSocketFifo() {
        val pool = Executors.newFixedThreadPool(2)
        try {
            val machineA = UniFFIPenSocketProxy.PerKeySerializingExecutor(pool)
            val machineB = UniFFIPenSocketProxy.PerKeySerializingExecutor(pool)

            val machineAStarted = CountDownLatch(1)
            val releaseMachineA = CountDownLatch(1)
            val machineBDone = CountDownLatch(1)
            val machineAOrder = CopyOnWriteArrayList<String>()
            val machineAAllDone = CountDownLatch(2)

            machineA.execute {
                machineAOrder.add("A-1-start")
                machineAStarted.countDown()
                assertTrue(releaseMachineA.await(5, TimeUnit.SECONDS))
                machineAOrder.add("A-1-end")
                machineAAllDone.countDown()
            }
            machineA.execute {
                machineAOrder.add("A-2")
                machineAAllDone.countDown()
            }

            assertTrue("Machine A task 1 must start", machineAStarted.await(5, TimeUnit.SECONDS))

            // While Machine A is blocked, Machine B must complete immediately (zero HoL!)
            machineB.execute { machineBDone.countDown() }
            assertTrue(
                "Machine B must not be head-of-line blocked by Machine A",
                machineBDone.await(5, TimeUnit.SECONDS),
            )

            releaseMachineA.countDown()
            assertTrue(machineAAllDone.await(5, TimeUnit.SECONDS))
            assertEquals(
                "Machine A must preserve strict FIFO order",
                listOf("A-1-start", "A-1-end", "A-2"),
                machineAOrder,
            )
        } finally {
            pool.shutdownNow()
        }
    }

    @Test
    fun inboundFastTypeSkipsJsonParseForCommandResultAndNonPingFrames() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        runCurrent()

        val parsesBefore = client.runtime.frames.inboundJsonParseCount.get()
        val pingParsesBefore = UniFFIPenSocketProxy.pingJsonParseCount.get()

        // Large command_result mentioning "ping" in body must skip BOTH ping JSON parse AND frames JSON parse
        val bigRpcPayload = """{"type":"command_result","reqId":"r-1","ok":true,"value":{"text":"running ping test ${"x".repeat(4096)}"}}"""
        assertNull(UniFFIPenSocketProxy.buildPongReplyIfPing(bigRpcPayload))
        bridge.emitInboundFrame("env-1", "sock-1", bigRpcPayload)
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"pong","at":"2026-12-20T10:00:00Z"}""")
        runCurrent()

        assertEquals(
            "Non-ping frames containing 'ping' substring must trigger 0 ping JSON parses",
            pingParsesBefore,
            UniFFIPenSocketProxy.pingJsonParseCount.get(),
        )
        assertEquals(
            "Unhandled command_result and pong frames must trigger 0 LiveGoatCoreClientFrames JSON parses",
            parsesBefore,
            client.runtime.frames.inboundJsonParseCount.get(),
        )

        // Real ping frame (even with reordered keys) MUST still generate a valid pong reply
        val pong = UniFFIPenSocketProxy.buildPongReplyIfPing("""{"at":"2026-12-20T10:00:05Z","type":"ping"}""")
        assertNotNull(pong)
        val pongObj = JSONObject(pong!!)
        assertEquals("pong", pongObj.getString("type"))
        assertEquals("2026-12-20T10:00:05Z", pongObj.getString("at"))
    }

    @Test
    fun singleFlightReadRpcDeduplicatesConcurrentIdenticalReadsLeaderCancelSurvivesAndNotMutations() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val sentReadIds = CopyOnWriteArrayList<String>()
        val sentWriteIds = CopyOnWriteArrayList<String>()
        val delegate = FakeNativeClientBridge()
        val bridge = object : NativeClientBridge by delegate {
            override fun sendRpcRequest(
                environmentId: String,
                method: String,
                paramsJson: String,
                socketId: String,
                attachmentEpoch: Long,
                clientRequestId: String?,
                timeoutMs: Long?,
                sendViaPen: Boolean,
                nowMs: Long,
            ): NativeRpcOutboundFrame {
                val frame = delegate.sendRpcRequest(
                    environmentId, method, paramsJson, socketId, attachmentEpoch,
                    clientRequestId, timeoutMs, sendViaPen, nowMs,
                )
                val reqId = frame.requestId!!
                if (method == "read_page") sentReadIds.add(reqId)
                if (method == "send_input") sentWriteIds.add(reqId)
                return frame
            }
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )
        delegate.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        runCurrent()

        val readDeferreds = (1..5).map { idx ->
            async {
                val params = if (idx % 2 == 0) {
                    JSONObject().put("limit", 100).put("threadId", "t-1").put("before", 999L)
                } else {
                    JSONObject().put("threadId", "t-1").put("before", 999L).put("limit", 100)
                }
                client.performLiveViewRpc("env-1", "read_page", params, "cid-$idx")
            }
        }
        runCurrent()

        assertEquals("5 concurrent identical read_page RPCs must coalesce to 1 wire request", 1, sentReadIds.size)

        // Cancel the leader (caller 0) — followers 1..4 must STILL receive the response!
        readDeferreds[0].cancel(CancellationException("leader navigated away"))
        runCurrent()

        delegate.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                environmentId = "env-1",
                requestId = sentReadIds.single(),
                method = "read_page",
                ok = true,
                resultJson = """{"lines":[],"hasMore":false}""",
                revision = 10L,
            ),
        )
        val followerResults = readDeferreds.drop(1).awaitAll()
        assertTrue(followerResults.all { it is CoreValueResult.Success && it.value == """{"lines":[],"hasMore":false}""" })

        // Mutations must NEVER be deduplicated
        val writeDeferreds = (1..2).map { idx ->
            async {
                val params = JSONObject().put("threadId", "t-1").put("text", "hello")
                client.performLiveViewRpc("env-1", "send_input", params, "w-$idx")
            }
        }
        runCurrent()
        assertEquals("Concurrent send_input mutations must never be deduplicated", 2, sentWriteIds.size)
        sentWriteIds.forEachIndexed { idx, reqId ->
            delegate.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                    environmentId = "env-1",
                    requestId = reqId,
                    method = "send_input",
                    ok = true,
                    resultJson = """{"ok":true}""",
                    revision = 20L + idx,
                ),
            )
        }
        writeDeferreds.awaitAll()
    }

    @Test
    fun unsubscribeThreadOnNavigateBackAndLruEvictIdleThreadFlows() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to """{"lines":[],"hasMore":false}""" }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        runCurrent()

        // Keep thread t-pinned actively collected — it must NEVER be LRU-evicted
        val pinnedFlow = client.observeThread("env-1::t-pinned")
        val pinnedCollector = pinnedFlow.launchIn(backgroundScope)
        runCurrent()
        client.clearActiveThreadPresence("env-1", "t-pinned")

        // Open and leave 22 other threads sequentially
        for (i in 1..22) {
            client.observeThread("env-1::t-$i")
            runCurrent()
            client.clearActiveThreadPresence("env-1", "t-$i")
            runCurrent()
        }

        assertTrue(
            "Leaving threads must unsubscribe subscribe_thread streams (unsubscribed=${bridge.unsubscribedIds.size})",
            bridge.unsubscribedIds.size >= 22,
        )

        val threadFlowsField = LiveGoatCoreClient::class.java.getDeclaredField("threadFlows")
        threadFlowsField.isAccessible = true
        val threadFlowsMap = threadFlowsField.get(client) as Map<*, *>
        assertTrue(
            "Idle threadFlows must be LRU-evicted <= 16 entries (got ${threadFlowsMap.size})",
            threadFlowsMap.size <= 16,
        )
        assertTrue(
            "Actively collected thread flow must remain protected from LRU eviction",
            threadFlowsMap.containsKey("env-1::t-pinned"),
        )
        assertFalse(
            "Oldest idle thread flow t-1 must have been LRU-evicted",
            threadFlowsMap.containsKey("env-1::t-1"),
        )
        pinnedCollector.cancel()
    }

    @Test
    fun publishCardsCoalescesBurstsAtomicallyWithoutDoubleEmit() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        advanceUntilIdle()

        val publishBefore = client.runtime.frames.publishCardsCount.get()

        // Burst 1: cards_reset + 25 card_changed + cards_caught_up must sort/emit ONCE
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"cards_reset","subId":"sc"}""")
        for (i in 1..25) {
            bridge.emitInboundFrame(
                "env-1",
                "sock-1",
                """{"type":"card_changed","subId":"sc","card":{"id":"t-$i","title":"Thread $i","status":"idle","updatedAt":"2026-12-20T10:00:${"%02d".format(i)}Z"}}""",
            )
        }
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"cards_caught_up","subId":"sc"}""")
        advanceUntilIdle()

        val afterResetSync = client.runtime.frames.publishCardsCount.get() - publishBefore
        assertEquals(25, client.workspace.value.threads.size)
        assertEquals(
            "cards_reset + 25 card_changed + cards_caught_up must coalesce into exactly 1 publishCards sort/emit",
            1L,
            afterResetSync,
        )

        // Burst 2: 20 rapid steady-state card_changed frames within debounce window must coalesce into 1 publish
        val publishBeforeBurst2 = client.runtime.frames.publishCardsCount.get()
        for (i in 1..20) {
            bridge.emitInboundFrame(
                "env-1",
                "sock-1",
                """{"type":"card_changed","subId":"sc","card":{"id":"t-$i","title":"Updated $i","status":"running","updatedAt":"2026-12-20T10:05:${"%02d".format(i)}Z"}}""",
            )
        }
        advanceTimeBy(100L)
        advanceUntilIdle()

        val burst2Publishes = client.runtime.frames.publishCardsCount.get() - publishBeforeBurst2
        assertEquals(
            "20 rapid steady-state card_changed frames must coalesce into 1 publishCards sort/emit",
            1L,
            burst2Publishes,
        )

        // Burst 3: Explicitly verify production 48ms time-window debounce (coalesceYieldOnly=false)
        val wsFlow = kotlinx.coroutines.flow.MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected,
                activeEnvironmentName = null,
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = emptyList(),
                cacheSummary = ClientCacheSummary(),
            ),
        )
        val timedFrames = LiveGoatCoreClientFrames(
            workspaceFlow = wsFlow,
            threadFlows = java.util.concurrent.ConcurrentHashMap(),
            streamingDeltaFlows = java.util.concurrent.ConcurrentHashMap(),
            latestSeqByThread = java.util.concurrent.ConcurrentHashMap(),
            defaultThreadSnapshot = { id ->
                ThreadDetailSnapshot(id, "T", "Mac", "", false, emptyList())
            },
            isConnected = { true },
            clockMs = { 1_766_200_000_000L },
            coalesceScope = backgroundScope,
            cardsPublishDebounceMs = 48L,
            coalesceYieldOnly = false,
        )
        timedFrames.handleInboundFrame("env-1", "s1", """{"type":"card_changed","card":{"id":"d-1","title":"D1","status":"idle"}}""")
        advanceTimeBy(20L)
        runCurrent()
        assertEquals("Debounce window (48ms) must not publish early at 20ms", 0L, timedFrames.publishCardsCount.get())
        timedFrames.handleInboundFrame("env-1", "s1", """{"type":"card_changed","card":{"id":"d-2","title":"D2","status":"idle"}}""")
        advanceTimeBy(30L)
        runCurrent()
        assertEquals("Both card_changed frames within 48ms must coalesce into 1 publish", 1L, timedFrames.publishCardsCount.get())
        assertEquals(2, wsFlow.value.threads.size)
    }

    @Test
    fun terminalListSkipsNonTerminalThreadsAndReadPageParsesOnce() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { sent ->
            when (sent.method) {
                "terminal_list" -> true to """{"terminals":[]}"""
                "read_page" -> true to """{
                    "hasMore": true,
                    "lines": [
                        {"seq": 1, "type": "thread.created", "engine": {"modelSelection": {"instanceId": "codex", "model": "gpt-5"}}},
                        {"seq": 2, "type": "item.completed", "item": {"id": "m-1", "type": "assistant_message", "text": "Hello from single parse"}}
                    ]
                }"""
                else -> true to "{}"
            }
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )
        for (m in 1..21) {
            val envId = "env-$m"
            bridge.emitInboundFrame(envId, "sock-$m", """{"type":"phone_hello","environmentId":"$envId","label":"Host $m"}""")
            val cards = JSONArray()
            for (t in 1..24) {
                cards.put(
                    JSONObject()
                        .put("id", "t-$m-$t")
                        .put("title", "Thread $m-$t")
                        .put("canOpenTerminal", false)
                        .put("status", "idle"),
                )
            }
            bridge.emitInboundFrame(envId, "sock-$m", JSONObject().put("type", "cards_changed").put("cards", cards).toString())
        }
        advanceUntilIdle()

        client.loadThreadsTerminals()
        assertEquals(
            "504 non-terminal threads across 21 machines must send 0 terminal_list RPCs",
            0,
            bridge.sentRpcs.count { it.method == "terminal_list" },
        )

        // Verify read_page parses the full response ONCE while still extracting thread.created model selection
        val parsesBefore = client.runtime.outboxSync.readPageFullParseCount.get()
        val threadFlow = client.observeThread("env-1::t-1-1")
        advanceUntilIdle()
        assertEquals(1L, client.runtime.outboxSync.readPageFullParseCount.get() - parsesBefore)
        assertEquals("gpt-5", client.runtime.frames.threadModels.current("env-1::t-1-1").modelId)
        assertTrue(threadFlow.value!!.items.any { it.body.contains("Hello from single parse") })
    }

    @Test
    fun streamingDeltaGuardsRedundantIsStreamingCopy() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to """{"lines":[],"hasMore":false}""" }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        client.observeThread("env-1::t-stream")
        runCurrent()

        val copiesBefore = client.runtime.streamingSnapshotCopyCount.get()
        for (i in 1..25) {
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                    environmentId = "env-1",
                    threadId = "t-stream",
                    text = "tok-$i ",
                    isFinal = false,
                    revision = i.toLong(),
                ),
            )
        }
        runCurrent()

        assertEquals(
            "25 streaming token deltas must copy ThreadDetailSnapshot for isStreaming=true only ONCE",
            1L,
            client.runtime.streamingSnapshotCopyCount.get() - copiesBefore,
        )
        assertTrue(client.observeThread("env-1::t-stream").value!!.isStreaming)
    }

    @Test
    fun searchThreadMessagesRunsAcrossHostsInParallel() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val inFlight = CopyOnWriteArrayList<Pair<String, String>>()
        val delegate = FakeNativeClientBridge()
        val bridge = object : NativeClientBridge by delegate {
            override fun sendRpcRequest(
                environmentId: String,
                method: String,
                paramsJson: String,
                socketId: String,
                attachmentEpoch: Long,
                clientRequestId: String?,
                timeoutMs: Long?,
                sendViaPen: Boolean,
                nowMs: Long,
            ): NativeRpcOutboundFrame {
                val frame = delegate.sendRpcRequest(
                    environmentId, method, paramsJson, socketId, attachmentEpoch,
                    clientRequestId, timeoutMs, sendViaPen, nowMs,
                )
                if (method == "search_threads") {
                    inFlight.add(environmentId to frame.requestId!!)
                    if (inFlight.size == 5) {
                        inFlight.forEachIndexed { idx, (env, reqId) ->
                            delegate.emitChange(
                                NativeClientChange(
                                    kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                                    environmentId = env,
                                    requestId = reqId,
                                    method = "search_threads",
                                    ok = true,
                                    resultJson = """{"matches":[{"threadId":"thr-$env","messageId":"m-$env","snippet":"hit-$env"}]}""",
                                    revision = 100L + idx,
                                ),
                            )
                        }
                    }
                }
                return frame
            }
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )
        val envs = (1..5).map { "env-$it" }
        envs.forEachIndexed { idx, env ->
            delegate.emitInboundFrame(env, "sock-$idx", """{"type":"phone_hello","environmentId":"$env","label":"Host $idx"}""")
        }
        runCurrent()

        val result = client.searchThreadMessages(envs, "perf-query")
        assertTrue("Parallel search across 5 hosts must succeed (sequential deadlocks to timeout)", result is CoreValueResult.Success)
        val matches = (result as CoreValueResult.Success).value
        assertEquals(envs, matches.map { it.environmentId })
    }

    @Test
    fun ptyTerminalOutputCoalescesRapidScrollbackRebuildsAndSkipsUnobservedCopies() = runTest {
        val state = LiveTerminalFrameState(
            clockMs = { 1_766_200_000_000L },
            coalesceScope = backgroundScope,
            outputCoalesceMs = 16L,
        )

        // 1. Unobserved terminal: 30 chunks must perform ZERO scrollback list rebuilds until observed/read
        for (i in 1..30) {
            state.handleTerminalOutput("env-1", JSONObject().put("terminalId", "term-bg").put("data", "bg $i\n"))
        }
        advanceTimeBy(100L)
        assertEquals(
            "Unobserved terminal must perform 0 scrollback rebuilds on output chunks",
            0L,
            state.scrollbackRebuildCount.get(),
        )
        assertEquals(30, state.getSession("term-bg")?.outputLines?.size)
        assertEquals(1L, state.scrollbackRebuildCount.get())

        // 2. Actively observed terminal: 50 rapid chunks within 16ms must coalesce into 1 rebuild
        val emissions = AtomicInteger(0)
        val job = state.observeSession("term-1").onEach { item ->
            if (item != null) emissions.incrementAndGet()
        }.launchIn(backgroundScope)
        runCurrent()
        emissions.set(0)
        val rebuildsBefore = state.scrollbackRebuildCount.get()

        for (i in 1..50) {
            state.handleTerminalOutput(
                "env-1",
                JSONObject()
                    .put("terminalId", "term-1")
                    .put("data", "line $i\n"),
            )
        }
        advanceTimeBy(50L)
        advanceUntilIdle()

        val finalLines = state.getSession("term-1")?.outputLines.orEmpty()
        assertEquals(50, finalLines.size)
        assertEquals(
            "50 rapid terminal_output chunks must coalesce into 1 scrollback rebuild",
            1L,
            state.scrollbackRebuildCount.get() - rebuildsBefore,
        )
        assertTrue("Coalesced emissions must be <= 2 (got ${emissions.get()})", emissions.get() <= 2)
        job.cancel()
    }

    @Test
    fun cGateR1P1FixesCoverBraceEscapesPresenceUnsubscribeAndPerEnvResetPagination() = runTest {
        // P1-1: Forward string-aware model lifecycle extractor handles unbalanced { / } in strings
        // and rejects nested spoofed objects inside item.completed
        val trickyPage = """{
            "hasMore": false,
            "lines": [
                {"seq": 1, "title": "Fix {unbalanced and \"escaped}\"", "cwd": "/tmp/{a}b", "type": "thread.created", "engine": {"modelSelection": {"instanceId": "codex", "model": "gpt-5"}}},
                {"seq": 2, "type": "item.completed", "item": {"id": "tool-1", "type": "tool_call", "input": {"seq": 999, "type": "thread.changed", "modelSelection": {"instanceId": "evil", "model": "spoofed"}}}},
                {"seq": 3, "title": "Fix } closing brace", "type": "provider.switched", "modelSelection": {"instanceId": "claude", "model": "sonnet-4"}}
            ]
        }"""
        val extracted = LiveGoatCoreClientOutboxSync.extractModelLifecycleLines(trickyPage)
        assertEquals("Must extract only top-level thread.created and provider.switched (not nested spoof)", 2, extracted.size)
        assertEquals("thread.created", extracted[0].getString("type"))
        assertEquals("provider.switched", extracted[1].getString("type"))

        val nestedPage = """{"page":{"lines":[{"seq":1,"title":"Nested {brace}","type":"thread.created","engine":{"modelSelection":{"instanceId":"codex","model":"o3"}}}]}}"""
        val extractedNested = LiveGoatCoreClientOutboxSync.extractModelLifecycleLines(nestedPage)
        assertEquals(1, extractedNested.size)
        assertEquals("o3", extractedNested[0].getJSONObject("engine").getJSONObject("modelSelection").getString("model"))

        // Malformed JSON must terminate cleanly without hanging
        assertEquals(emptyList<JSONObject>(), LiveGoatCoreClientOutboxSync.extractModelLifecycleLines("""{"lines":[}]}"""))
        assertNull(UniFFIPenSocketProxy.extractTopLevelFrameType("""{"a":},"type":"ping"}"""))

        // P1-3: Unsubscribe works both after background->foreground and on direct Thread A -> Thread B navigation
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to """{"lines":[],"hasMore":false}""" }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )
        bridge.emitInboundFrame("env-a", "sock-a", """{"type":"phone_hello","environmentId":"env-a","label":"Host A"}""")
        bridge.emitInboundFrame("env-b", "sock-b", """{"type":"phone_hello","environmentId":"env-b","label":"Host B"}""")
        runCurrent()

        // Case A: background clears activeThreadIdsByEnv, then navigate-back still unsubscribes t-bg
        client.observeThread("env-a::t-bg")
        runCurrent()
        client.didEnterBackground()
        client.didBecomeActive()
        client.clearActiveThreadPresence("env-a", "t-bg")
        runCurrent()
        assertTrue(
            "Navigate-back after background/foreground must still unsubscribe t-bg",
            bridge.unsubscribedIds.any { it.contains("t-bg") },
        )

        // Case B: direct navigation t-first -> t-second overwrites activeThreadIdsByEnv["env-a"], then t-first onDispose unsubscribes t-first without touching t-second
        client.observeThread("env-a::t-first")
        client.observeThread("env-a::t-second")
        runCurrent()
        client.clearActiveThreadPresence("env-a", "t-first")
        runCurrent()
        assertTrue(
            "Direct Thread A -> Thread B navigation must unsubscribe Thread A on dispose",
            bridge.unsubscribedIds.any { it.contains("t-first") },
        )
        assertFalse(
            "Disposing Thread A must not unsubscribe Thread B",
            bridge.unsubscribedIds.any { it.contains("t-second") },
        )

        // P1-4: Host B sending cards_reset and dropping must NOT block Host A's card_page pagination
        bridge.emitInboundFrame("env-b", "sock-b", """{"type":"cards_reset","subId":"sc-b"}""")
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-b",
                socketId = "sock-b",
                connected = false,
                closeCode = 1006,
                revision = 50L,
            ),
        )
        bridge.emitInboundFrame(
            "env-a",
            "sock-a",
            """{"type":"card_page","subId":"sc-a","pages":[{"projectId":"p1","remaining":12,"before":"cursor-1"}]}""",
        )
        runCurrent()
        assertTrue(
            "Host A pagination must publish immediately even if Host B disconnected mid-reset",
            client.workspace.value.threadPagination.hasMore,
        )
        assertEquals("cursor-1", client.workspace.value.threadPagination.nextCursor)
    }
}
