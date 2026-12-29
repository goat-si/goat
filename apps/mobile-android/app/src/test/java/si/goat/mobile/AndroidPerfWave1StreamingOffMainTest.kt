package si.goat.mobile

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustThreadBaselineStore
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.Beta18NoReplySuppression
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.LiveTurnWriter
import si.goat.mobile.core.rpc.TextAppendStep
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.markdown.LocalStreamingMarkdownDispatcher
import si.goat.mobile.features.richcontent.markdown.StreamingRichMarkdownParser
import si.goat.mobile.features.settings.RustDiagnosticsRedactorBinding
import si.goat.mobile.features.settings.RustWave2SettingsAdapter
import si.goat.mobile.features.settings.diagnostics.ObservableSettingsStreamDiagnosticsSource
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsViewModel
import si.goat.mobile.features.settings.diagnostics.SettingsThreadStreamDiagnosticsRegistry
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadAssistantMessageRow
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedState
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.PreviewRichContentHost
import java.time.Duration
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.locks.LockSupport

/**
 * Regression proofs for Android Perf Wave 1 (Lanes A + B + C + D):
 * - A: Feed & VM projection run off-Main on single-concurrency dispatcher with thread-safe ThreadFeedState.
 * - B: Streaming answer markdown throttles 48ms before Rust FFI and parses once off-Main.
 * - C: Inbound deltas do not trigger Rust diagnostics redaction when Diagnostics is closed,
 *      skip redundant routeHostFrameJson / per-chunk suppression FFI, and keep UTF-16/multiline buffer parity.
 * - D: Bot chat isolates streaming tail into its own throttled flow and projects full chat off-Main.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class AndroidPerfWave1StreamingOffMainTest {

    @Before
    fun setUp() {
        ShadowChoreographer.setPaused(false)
        SettingsThreadStreamDiagnosticsRegistry.clear()
        RustWave2SettingsAdapter.resetForTests()
        Beta18NoReplySuppression.rustFilterForTests = null
        ThreadRemoteReportsParser.sanitizeAssistantReplyOverride = null
    }

    @After
    fun tearDown() {
        SettingsThreadStreamDiagnosticsRegistry.clear()
        RustWave2SettingsAdapter.resetForTests()
        Beta18NoReplySuppression.rustFilterForTests = null
        ThreadRemoteReportsParser.sanitizeAssistantReplyOverride = null
    }

    private fun awaitUntil(timeoutMs: Long = 3_000L, step: () -> Unit = {}, condition: () -> Boolean) {
        val deadline = System.nanoTime() + timeoutMs * 1_000_000L
        while (!condition() && System.nanoTime() < deadline) {
            step()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(10L))
            LockSupport.parkNanos(10_000_000L)
        }
    }

    // ---- Lane A: Feed Projection off-Main + thread-safe ThreadFeedState ----

    @Test
    fun laneA_threadFeedAndVmProjectOffMainAndThreadFeedStateIsThreadSafe() {
        val mainThread = Thread.currentThread()
        val executor = Executors.newSingleThreadExecutor { r ->
            Thread(r, "laneA-proj-worker").apply { isDaemon = true }
        }
        val bgDispatcher = executor.asCoroutineDispatcher()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        try {
            val base = PreviewGoatCoreClient()
            val seed = base.observeThread("thread-m3b").value!!
            val threadFlow = MutableStateFlow<ThreadDetailSnapshot?>(seed)
            val client = object : GoatCoreClient by base {
                override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = threadFlow
            }
            val feedController = ThreadFeedController(
                threadId = "thread-m3b",
                coreClient = client,
                scope = scope,
                projectionDispatcher = bgDispatcher,
            )
            val vm = ThreadViewModel(
                threadId = "thread-m3b",
                coreClient = client,
                scope = scope,
                includeLegacyPresentationRows = false,
                projectionDispatcher = bgDispatcher,
            )
            threadFlow.value = seed.copy(
                items = seed.items + ThreadFeedItem(
                    id = "laneA-item",
                    kind = ThreadMessageKind.ASSISTANT,
                    authorLabel = "Assistant",
                    body = "Projected off main",
                    timestampLabel = "now",
                ),
            )
            awaitUntil(3_000L) {
                feedController.uiState.value.rows.isNotEmpty() &&
                    vm.uiState.value.hasSnapshot &&
                    vm.lastProjectionThreadForTests != null &&
                    vm.lastProjectionThreadForTests !== mainThread &&
                    feedController.feedState.lastProjectionThread != null &&
                    feedController.feedState.lastProjectionThread !== mainThread
            }
            assertNotNull("Expected ThreadViewModel projection thread", vm.lastProjectionThreadForTests)
            assertTrue("Expected ThreadViewModel projection to run on worker thread", vm.lastProjectionThreadForTests !== mainThread)
            assertNotNull("Expected ThreadFeedController projection thread", feedController.feedState.lastProjectionThread)
            assertTrue(
                "Expected ThreadFeedController projection to run on worker thread",
                feedController.feedState.lastProjectionThread !== mainThread,
            )
            assertTrue("Expected ThreadViewModel projection to complete off-Main", vm.uiState.value.hasSnapshot)
            assertTrue("Expected ThreadFeedController rows to project off-Main", feedController.uiState.value.rows.isNotEmpty())

            // Concurrent ThreadFeedState mutations (Main) + projections (worker) must not throw or corrupt state.
            val feedState = ThreadFeedState()
            val errors = CopyOnWriteArrayList<Throwable>()
            val source = ThreadFeedSource(
                entries = listOf(
                    ThreadFeedSourceEntry.Activity(
                        si.goat.mobile.features.threads.ThreadFeedActivity(
                            id = "act-1",
                            createdAt = 1_000L,
                            runId = "run-1",
                            kind = si.goat.mobile.features.threads.ThreadFeedItemKind.COMMAND_EXECUTION,
                            lifecycle = ThreadFeedLifecycle.COMPLETED,
                            label = "Run check",
                        ),
                    ),
                ),
                latestRun = ThreadFeedRun("run-1", ThreadFeedRunStatus.RUNNING, startedAt = 1_000L),
            )
            val latch = CountDownLatch(2)
            val t1 = Thread {
                try {
                    repeat(250) { i ->
                        feedState.toggleRunFold("run-${i % 3}")
                        feedState.toggleWorkGroup("grp-${i % 3}")
                        feedState.toggleWorkRow("act-1", standInGroupId = "grp-0")
                    }
                } catch (t: Throwable) {
                    errors.add(t)
                } finally {
                    latch.countDown()
                }
            }
            val t2 = Thread {
                try {
                    repeat(250) { i ->
                        feedState.observeLatestRun(
                            ThreadFeedRun("run-${i % 3}", ThreadFeedRunStatus.RUNNING, startedAt = 1_000L),
                        )
                        assertTrue(feedState.rows(source).isNotEmpty())
                    }
                } catch (t: Throwable) {
                    errors.add(t)
                } finally {
                    latch.countDown()
                }
            }
            t1.start(); t2.start()
            assertTrue(latch.await(5, TimeUnit.SECONDS))
            assertTrue("Concurrent ThreadFeedState threw: $errors", errors.isEmpty())
        } finally {
            scope.cancel()
            executor.shutdownNow()
        }
    }

    // ---- Lane B: Streaming Markdown throttles BEFORE Rust FFI & parses off-Main ----

    @Test
    fun laneB_streamingMarkdownThrottlesBeforeRustAndParsesOffMain() {
        val mainThread = Thread.currentThread()
        val suppressionCalls = AtomicInteger(0)
        val sanitizeCalls = AtomicInteger(0)
        val rustThreads = CopyOnWriteArrayList<Thread>()

        Beta18NoReplySuppression.rustFilterForTests = { _, streaming ->
            if (streaming) {
                suppressionCalls.incrementAndGet()
                rustThreads.add(Thread.currentThread())
            }
            false
        }
        ThreadRemoteReportsParser.sanitizeAssistantReplyOverride = { text, streaming ->
            if (streaming) {
                sanitizeCalls.incrementAndGet()
                rustThreads.add(Thread.currentThread())
            }
            text
        }

        val executor = Executors.newSingleThreadExecutor { r ->
            Thread(r, "laneB-md-worker").apply { isDaemon = true }
        }
        val bgDispatcher = executor.asCoroutineDispatcher()
        val deltaState = mutableStateOf("")
        val item = ThreadFeedItem(
            id = "stream-b1",
            kind = ThreadMessageKind.ASSISTANT,
            authorLabel = "Assistant",
            body = "",
            timestampLabel = "now",
            isStreaming = true,
        )
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val richScope = RichContentScope(
            host = PreviewRichContentHost(),
            environmentId = "env-b",
            threadId = "thr-b",
            machineLabel = "Mac",
        )
        val screen = Beta22TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(
                    LocalGoatNavigator provides navigator,
                    LocalRichContentScope provides richScope,
                    LocalStreamingMarkdownDispatcher provides bgDispatcher,
                ) {
                    ThreadAssistantMessageRow(
                        item = item,
                        streamingState = deltaState,
                        footer = null,
                        artifacts = emptyList(),
                    )
                }
            }
        }
        try {
            screen.settle()
            assertEquals("Empty streaming row must make 0 Rust calls", 0, suppressionCalls.get())
            assertEquals("Empty streaming row must make 0 sanitize calls", 0, sanitizeCalls.get())

            // Emit 15 rapid streaming chunks inside a single 48ms window.
            val sb = StringBuilder()
            for (i in 1..15) {
                if (i > 1) sb.append(' ')
                sb.append("tok$i")
                deltaState.value = sb.toString()
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(2L))
                screen.settle()
            }
            // Wait past 48ms throttle + background parse completion until the final coalesced token is displayed.
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(80L))
            screen.settleUntil {
                sanitizeCalls.get() > 0 && screen.texts().any { it.contains("tok15") }
            }

            assertTrue("Expected Rust calls to run off-Main", rustThreads.isNotEmpty() && rustThreads.all { it !== mainThread })
            assertTrue(
                "15 rapid chunks within 30ms must coalesce before Rust FFI (suppression=${suppressionCalls.get()}, sanitize=${sanitizeCalls.get()})",
                suppressionCalls.get() in 1..4 && sanitizeCalls.get() in 1..4,
            )
            assertTrue("Final coalesced markdown tok15 must be displayed", screen.texts().any { it.contains("tok15") })

            // Slow parse must NOT be cancelled when a new chunk arrives mid-parse: slow1 completes and displays while slow2 runs next.
            val slow1Entered = CountDownLatch(1)
            val releaseSlow1 = CountDownLatch(1)
            val slow2Entered = CountDownLatch(1)
            val releaseSlow2 = CountDownLatch(1)
            ThreadRemoteReportsParser.sanitizeAssistantReplyOverride = { text, streaming ->
                if (streaming && text.contains("slow2")) {
                    slow2Entered.countDown()
                    releaseSlow2.await(2, TimeUnit.SECONDS)
                } else if (streaming && text.contains("slow1")) {
                    slow1Entered.countDown()
                    releaseSlow1.await(2, TimeUnit.SECONDS)
                }
                text
            }
            deltaState.value = "${sb} slow1"
            screen.settle()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(60L))
            assertTrue("Slow parse slow1 must start on worker", slow1Entered.await(2, TimeUnit.SECONDS))
            // Arrive mid-parse: conflation queues slow2 without cancelling slow1.
            deltaState.value = "${sb} slow1 slow2"
            screen.settle()
            releaseSlow1.countDown()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(60L))
            assertTrue("Conflated slow2 must start after slow1 completes", slow2Entered.await(2, TimeUnit.SECONDS))
            screen.settleUntil { screen.texts().any { it.contains("slow1") } }
            assertTrue("slow1 must render even while slow2 was waiting", screen.texts().any { it.contains("slow1") })
            releaseSlow2.countDown()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(80L))
            screen.settleUntil { screen.texts().any { it.contains("slow2") } }
            assertTrue("Latest chunk slow2 must render after slow2 finishes", screen.texts().any { it.contains("slow2") })

            // Verify StreamingRichMarkdownParser.projectStreamingReply skips sanitize when suppressed=true.
            val parser = StreamingRichMarkdownParser()
            val sanitizeWhenSuppressed = AtomicInteger(0)
            val suppressedProj = parser.projectStreamingReply(
                raw = "NO_REPLY",
                isStreaming = true,
                checkSuppressed = { _, _ -> true },
                sanitizeVisible = { t, _ -> sanitizeWhenSuppressed.incrementAndGet(); t },
            )
            assertTrue(suppressedProj.suppressed)
            assertEquals(0, sanitizeWhenSuppressed.get())
            parser.close()
        } finally {
            screen.close()
            executor.shutdownNow()
        }
    }

    // ---- Lane C: Lazy Diagnostics Redaction + Incremental Buffer & UTF-16 Offset Parity ----

    @Test
    fun laneC_lazyDiagnosticsSkipsRedactionWhenClosedAndIncrementalBufferPreservesUtf16Parity() {
        val redactorCalls = AtomicLong(0L)
        RustWave2SettingsAdapter.setOverridesForTests(
            redactor = object : RustDiagnosticsRedactorBinding {
                override fun redactDiagnosticsText(text: String): String {
                    redactorCalls.incrementAndGet()
                    return text.replace("SECRET", "[REDACTED]")
                }

                override fun redactDiagnosticsJson(rawJson: String): String = rawJson
            },
        )

        val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val deltaFlows = ConcurrentHashMap<String, MutableStateFlow<String>>()
        val seqs = ConcurrentHashMap<String, Long>()
        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = MutableStateFlow(
                WorkspaceSnapshot(
                    CoreConnectionState.Disconnected, null, "Mac", 0,
                    emptyList(), emptyList(), emptyList(), emptyList(),
                ),
            ),
            threadFlows = threadFlows,
            streamingDeltaFlows = deltaFlows,
            latestSeqByThread = seqs,
            defaultThreadSnapshot = { id -> ThreadDetailSnapshot(id, id, "Mac", "M", false, emptyList()) },
            isConnected = { true },
            clockMs = { 50_000L },
        )

        // 1. Send 40 text_append chunks while Diagnostics is CLOSED -> 0 Rust redaction calls!
        val fullExpected = StringBuilder()
        repeat(40) { i ->
            val chunk = if (i % 5 == 0) "🚀한글\nchunk-$i " else "part-$i "
            fullExpected.append(chunk)
            frames.handleInboundFrame(
                "env-c",
                "sock-1",
                JSONObject()
                    .put("type", "text_append")
                    .put("threadId", "thr-diag-c")
                    .put("itemId", "item-1")
                    .put("streamKind", "assistant_text")
                    .put("text", chunk)
                    .toString(),
            )
        }
        assertEquals(
            "Inbound streaming deltas MUST NOT call Rust diagnostics redaction when Diagnostics is closed",
            0L,
            redactorCalls.get(),
        )
        assertEquals(fullExpected.toString(), deltaFlows["env-c::thr-diag-c"]?.value)
        assertNull("text_append must skip redundant routeHostFrameJson", frames.lastRoutedHostFrame.value)

        // 2. Opening Diagnostics lazily formats & redacts ONCE, and live updates arrive while open.
        val diagSource = object : ObservableSettingsStreamDiagnosticsSource {
            override val linesFlow = SettingsThreadStreamDiagnosticsRegistry.linesFlow
            override fun lines(): List<String> = SettingsThreadStreamDiagnosticsRegistry.lines()
        }
        val diagVm = SettingsDiagnosticsViewModel(crashes = null, streams = diagSource)
        diagVm.load()
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(1L, redactorCalls.get())
        assertEquals(1, diagVm.uiState.value.streamCount)
        assertTrue(diagVm.uiState.value.streamLines.single().contains("chars=${fullExpected.length}"))

        frames.handleInboundFrame(
            "env-c",
            "sock-1",
            JSONObject()
                .put("type", "text_append")
                .put("threadId", "thr-diag-c-2")
                .put("itemId", "item-2")
                .put("streamKind", "assistant_text")
                .put("text", "tail")
                .toString(),
        )
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(2, diagVm.uiState.value.streamCount)
        val callsWhileOpen = redactorCalls.get()

        // Closing Diagnostics stops eager redactions again.
        val store = androidx.lifecycle.ViewModelStore()
        val clearMethod = androidx.lifecycle.ViewModelProvider(
            store,
            object : androidx.lifecycle.ViewModelProvider.Factory {
                @Suppress("UNCHECKED_CAST")
                override fun <T : androidx.lifecycle.ViewModel> create(modelClass: Class<T>): T = diagVm as T
            },
        )[SettingsDiagnosticsViewModel::class.java]
        assertSame(diagVm, clearMethod)
        store.clear()
        frames.handleInboundFrame(
            "env-c",
            "sock-1",
            JSONObject()
                .put("type", "text_append")
                .put("threadId", "thr-diag-c")
                .put("itemId", "item-1")
                .put("streamKind", "assistant_text")
                .put("text", "more")
                .toString(),
        )
        assertEquals("Closed Diagnostics must not redact new deltas", callsWhileOpen, redactorCalls.get())

        // 3. Incremental LiveTurnWriter UTF-16 offset, overlap, gap, and replace parity.
        val writer = LiveTurnWriter(threadFlows, deltaFlows, clockMs = { 60_000L })
        val gaps = mutableListOf<Triple<String, String, String>>()
        writer.onGap = { env, sub, itemId -> gaps += Triple(env, sub, itemId) }
        val scoped = "env-c::thr-utf16"
        threadFlows[scoped] = MutableStateFlow(ThreadDetailSnapshot(scoped, "thr-utf16", "Mac", "M", false, emptyList()))

        fun appendChunk(text: String, offset: Long? = null, replace: Boolean = false) {
            val root = JSONObject().put("text", text).put("subId", "sub-1")
            if (offset != null) root.put("offset", offset)
            if (replace) root.put("replace", true)
            val step = writer.step("env-c", scoped, "it-utf16", root)
            if (step !is TextAppendStep.Gap) writer.write(scoped, "it-utf16", isAnswer = true, step)
        }

        // Emoji surrogate pair ("🚀" = 2 UTF-16 code units) + overlapping offset + multiline + gap + replace.
        appendChunk("🚀a", offset = 0L)
        assertEquals("🚀a", deltaFlows[scoped]?.value)
        appendChunk("a\nb", offset = 2L) // overlaps "a" at UTF-16 offset 2
        assertEquals("🚀a\nb", deltaFlows[scoped]?.value)
        appendChunk("skipped", offset = 10L) // gap > held(5)
        assertEquals(listOf(Triple("env-c", "sub-1", "it-utf16")), gaps)
        assertEquals("🚀a\nb", deltaFlows[scoped]?.value)
        appendChunk("fresh 🚀", offset = 0L, replace = true)
        assertEquals("fresh 🚀", deltaFlows[scoped]?.value)
    }

    // ---- Lane D: Bot Chat Streaming Tail Isolation & Off-Main Projection ----

    @Test
    fun laneD_botChatIsolatesThrottledStreamingTailAndProjectsOffMain() = runBlocking {
        val mainThread = Thread.currentThread()
        val bridge = FakeNativeClientBridge()
        val secretStore = object : SecureSecretStore {
            private val data = HashMap<String, String>()
            override fun getString(key: String) = data[key]
            override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
            override fun remove(key: String) = data.remove(key) != null
            override fun contains(key: String) = key in data
        }
        val env = "env-bot-d"
        val rawTid = "thr-bot-d"
        secretStore.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject().put("environmentId", env).put("label", "Mac Studio").put("nodeId", "node-d")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=").put("deviceId", "phone-1")
                    .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString(),
        )
        val savedPages = HashMap<String, Pair<Long, String>>()
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = {
            object : RustThreadBaselineStore {
                override fun loadThreadBaselineJson(environmentId: String, threadId: String, required: Boolean) = savedPages[threadId]
                override fun saveThreadBaselineJson(environmentId: String, threadId: String, seq: Long, rawPageJson: String, essential: Boolean) = seq
            }
        }
        val client = LiveGoatCoreClient(
            PenChannel.DEV,
            bridge,
            secretStore,
            Dispatchers.IO,
            clockMs = { 300_000L },
        )
        val answered = HashSet<String>()
        var pageJson = JSONObject().put("threadId", rawTid).put("hasMore", false).put("lines", JSONArray()).toString()
        fun drainPendingRpcs() {
            val botObj = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot")
                .put("purpose", "").put("sessionThreadId", rawTid)
                .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus"))
            while (true) {
                val next = bridge.sentRpcs.firstOrNull { it.requestId !in answered } ?: return
                answered += next.requestId
                val json = when (next.method) {
                    "read_page" -> pageJson
                    "list_bots" -> JSONObject().put("bots", JSONArray().put(botObj)).toString()
                    else -> "{}"
                }
                bridge.emitChange(
                    NativeClientChange(
                        kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                        environmentId = next.environmentId,
                        requestId = next.requestId,
                        method = next.method,
                        ok = true,
                        resultJson = json,
                        revision = 1_000L + answered.size,
                    ),
                )
            }
        }
        try {
            awaitUntil(2_000L) { bridge.openedManagedSockets.isNotEmpty() }
            val sockId = bridge.openedManagedSockets.last().second.socketId
            bridge.emitChange(
                NativeClientChange(
                    revision = 1L,
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                    environmentId = env,
                    socketId = sockId,
                    attachmentEpoch = 1L,
                    connected = true,
                ),
            )
            bridge.emitInboundFrame(
                env,
                sockId,
                JSONObject().put("type", "phone_hello").put("environmentId", env).put("label", "Mac Studio").put("phoneId", "phone-1")
                    .put("hello", JSONObject().put("protocolVersion", 2).put("hostVersion", "2.5.0").put("capabilities", JSONArray()))
                    .put("scopes", JSONArray(listOf("orchestration:read", "orchestration:operate")))
                    .toString(),
            )
            bridge.emitInboundFrame(env, sockId, """{"type":"cards_reset","subId":"sub-cards"}""")
            bridge.emitInboundFrame(
                env,
                sockId,
                JSONObject().put("type", "bot_changed").put("subId", "sub-cards")
                    .put("bot", JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", rawTid))
                    .toString(),
            )
            bridge.emitInboundFrame(env, sockId, """{"type":"cards_caught_up","subId":"sub-cards"}""")

            pageJson = JSONObject().put("threadId", rawTid).put("hasMore", false).put(
                "lines",
                JSONArray()
                    .put(JSONObject().put("seq", 1).put("type", "run.started").put("runId", "run-d"))
                    .put(JSONObject().put("seq", 2).put("type", "item.completed").put("item", JSONObject().put("id", "u1").put("type", "user_message").put("text", "Hi bot"))),
            ).toString()

            val vm = si.goat.mobile.features.bots.chat.GoatBotFullViewModel(service = client.goatBotFull(null, env), clock = { 300_000L })
            vm.load()

            awaitUntil(5_000L, step = ::drainPendingRpcs) { vm.uiState.value.rows.isNotEmpty() }
            assertTrue("Expected initial settled rows (loadState=${vm.uiState.value.loadState}, rpcs=${bridge.sentRpcs.map { it.method }})", vm.uiState.value.rows.isNotEmpty())
            val baselineRows = vm.uiState.value.rows
            val baselineSettled = vm.transcriptState.value.settledRows

            // Stream 12 rapid deltas within 20ms: full rows & settledRows must NOT rebuild!
            val tailThreads = CopyOnWriteArrayList<Thread>()
            val prevSanitize = ThreadRemoteReportsParser.sanitizeAssistantReplyOverride
            ThreadRemoteReportsParser.sanitizeAssistantReplyOverride = { text, streaming ->
                if (streaming) tailThreads.add(Thread.currentThread())
                text
            }
            try {
                // First chunk flips hasStreamingTail -> true (WRAPPING_UP); subsequent rapid deltas must NOT rebuild rows!
                bridge.emitInboundFrame(
                    env,
                    sockId,
                    JSONObject()
                        .put("type", "text_append")
                        .put("threadId", rawTid)
                        .put("itemId", "a-d")
                        .put("streamKind", "assistant_text")
                        .put("text", "chunk0 ")
                        .toString(),
                )
                awaitUntil(3_000L, step = ::drainPendingRpcs) {
                    vm.uiState.value.hasStreamingTail && vm.streamingEntry.value?.text?.contains("chunk0") == true
                }
                val rowsWhileStreaming = vm.uiState.value.rows
                val settledWhileStreaming = vm.transcriptState.value.settledRows

                for (i in 1..11) {
                    bridge.emitInboundFrame(
                        env,
                        sockId,
                        JSONObject()
                            .put("type", "text_append")
                            .put("threadId", rawTid)
                            .put("itemId", "a-d")
                            .put("streamKind", "assistant_text")
                            .put("text", "chunk$i ")
                            .toString(),
                    )
                }
                awaitUntil(5_000L, step = ::drainPendingRpcs) {
                    vm.streamingEntry.value?.text?.contains("chunk11") == true
                }
                val tail = vm.streamingEntry.value
                assertNotNull("Expected streamingEntry tail to emit final coalesced text", tail)
                assertTrue("Expected final streaming text (got ${tail?.text})", tail!!.text.contains("chunk11"))
                assertTrue("Expected streaming tail formatting off-Main", tailThreads.any { it !== mainThread })
                assertEquals(
                    "hasStreamingTail must trigger WRAPPING_UP live status",
                    si.goat.mobile.features.bots.chat.GoatBotLiveStatus.Phase(si.goat.mobile.features.bots.chat.GoatBotLivePhase.WRAPPING_UP),
                    si.goat.mobile.features.bots.chat.GoatBotLiveStatusResolver.deriveStatus(vm.uiState.value),
                )
                assertTrue(
                    "snapshot.entries must exclude streaming-$rawTid",
                    vm.uiState.value.snapshot?.entries.orEmpty().none { it.id == "streaming-$rawTid" },
                )
                assertSame("Streaming deltas must not rebuild full uiState.rows", rowsWhileStreaming, vm.uiState.value.rows)
                assertSame("Streaming deltas must not rebuild settledRows", settledWhileStreaming, vm.transcriptState.value.settledRows)
                assertTrue("Transcript must mark hasStreaming=true", vm.transcriptState.value.hasStreaming)

                // Finish turn -> streamingEntry clears and settled reply projects off-Main.
                bridge.emitInboundFrame(
                    env,
                    sockId,
                    JSONObject().put("type", "thread_event_batch").put("threadId", rawTid).put(
                        "lines",
                        JSONArray()
                            .put(JSONObject().put("seq", 3).put("type", "item.completed").put("runId", "run-d").put("item", JSONObject().put("id", "a-d").put("type", "assistant_message").put("text", "Final bot reply")))
                            .put(JSONObject().put("seq", 4).put("type", "run.finished").put("runId", "run-d").put("outcome", "completed")),
                    ).toString(),
                )
                awaitUntil(3_000L, step = ::drainPendingRpcs) {
                    vm.streamingEntry.value == null && vm.uiState.value.rows !== baselineRows
                }
                assertNull("streamingEntry must clear once turn settles", vm.streamingEntry.value)
                assertNotEquals("Settled turn must update rows", baselineRows, vm.uiState.value.rows)
                assertTrue(
                    "Settled reply must appear in rows",
                    vm.uiState.value.rows.any { row ->
                        row is si.goat.mobile.features.bots.chat.GoatBotChatRow.Item &&
                            (row.entry as? si.goat.mobile.features.bots.chat.GoatBotEntry.Bot)?.text == "Final bot reply"
                    },
                )
                assertFalse("hasStreaming must clear once settled", vm.transcriptState.value.hasStreaming)
            } finally {
                ThreadRemoteReportsParser.sanitizeAssistantReplyOverride = prevSanitize
            }
        } finally {
            DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = null
            client.runtime.scope.cancel()
        }
    }
}
