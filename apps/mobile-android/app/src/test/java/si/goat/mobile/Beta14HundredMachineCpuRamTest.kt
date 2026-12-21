package si.goat.mobile

import android.content.ComponentCallbacks2
import android.content.Context
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.test.core.app.ApplicationProvider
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
import si.goat.mobile.app.GoatAndroidLifecycleDriver
import si.goat.mobile.app.GoatJvmCacheMemoryTrimParticipant
import si.goat.mobile.app.MemoryPressureLevel
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardsStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.RichMarkdownBlockCache
import si.goat.mobile.features.richcontent.markdown.StreamingRichMarkdownParser
import si.goat.mobile.features.threads.list.ThreadsViewModel
import java.io.File
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicInteger

/**
 * Beta .14 red-first regression suite for 100-machine CPU & RAM killers:
 * 1. Multi-env card dedup preferring direct host over relayed copies (`cardsByEnv.values`).
 * 2. `mergeCardsCursorDelta` top-level `epoch`/`cardSeq` + `remotes` merging.
 * 3. No redundant double-emit of `_threadsListMetadata` + `workspaceFlow` on card flush.
 * 4. Tight <= 512 KiB bound on persisted card baselines in `goat2_cards_cursors_v1`.
 * 5. Kill `SharingStarted.Eagerly` & O(N*P) / O(M*N) background storms.
 * 6. 48ms streaming markdown throttle + `onTrimMemory` clearing `RichMarkdownBlockCache`.
 * 7. Single `quiesceAndClose` on `ON_STOP` across `GoatAndroidLifecycleDriver` & `LiveGoatCoreClient`.
 * 8. Home-only `includeRemote` / `subscribe_fleet` gate + `push/1` `set_push` (300ms).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta14HundredMachineCpuRamTest {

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

    private class FakeLifecycleOwner : LifecycleOwner {
        private val registry = LifecycleRegistry(this)
        override val lifecycle: Lifecycle get() = registry
        fun handleEvent(event: Lifecycle.Event) {
            registry.handleLifecycleEvent(event)
        }
    }

    private val mainDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(mainDispatcher)
        RichMarkdownBlockCache.clearForTests()
        ApplicationProvider.getApplicationContext<Context>()
            .getSharedPreferences("goat2_cards_cursors_v1", Context.MODE_PRIVATE)
            .edit()
            .clear()
            .commit()
    }

    @After
    fun tearDown() {
        RichMarkdownBlockCache.clearForTests()
        Dispatchers.resetMain()
    }

    private fun locateAppSrcDir(): File {
        val candidates = listOf(File("src"), File("app/src"), File("apps/mobile-android/app/src"))
        return candidates.firstOrNull { File(it, "main/java/si/goat/mobile").isDirectory }
            ?: error("Could not locate apps/mobile-android/app/src from ${File(".").absolutePath}")
    }

    private fun seedHosts(store: InMemorySecretStore, vararg envIds: String) {
        val arr = JSONArray()
        for (envId in envIds) {
            arr.put(
                JSONObject()
                    .put("environmentId", envId)
                    .put("label", "Host $envId")
                    .put("nodeId", "pen-node-$envId")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                    .put("deviceId", "dev-$envId")
                    .put("relays", JSONArray().put("wss://relay.example.test"))
                    .put("direct", JSONArray()),
            )
        }
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, arr.toString())
    }

    private fun connectHost(bridge: FakeNativeClientBridge, envId: String, capabilities: List<String> = emptyList()): String {
        val sock = bridge.openedManagedSockets.lastOrNull { it.first == envId }?.second?.socketId
            ?: "pen-$envId-direct"
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = sock,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        val helloObj = JSONObject()
            .put("type", "phone_hello")
            .put("environmentId", envId)
            .put("label", "Host $envId")
            .put(
                "hello",
                JSONObject()
                    .put("nodeId", envId)
                    .put("capabilities", JSONArray(capabilities)),
            )
        bridge.emitInboundFrame(envId, sock, helloObj.toString())
        return sock
    }

    // ---- 1. Multi-env dedup preferring direct host over relayed copy ----

    @Test
    fun dedupCardsAcrossMultiEnvPrefersDirectHostOverRelayedCopies() = runTest {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val store = InMemorySecretStore()
        val envIds = (0 until 25).map { "env-$it" }.toTypedArray()
        seedHosts(store, *envIds)
        val bridge = FakeNativeClientBridge()

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = mainDispatcher,
            applicationContext = ctx,
            clockMs = { 50_000L },
        )
        advanceTimeBy(30_000L)
        runCurrent()

        val socks = envIds.associateWith { connectHost(bridge, it) }
        runCurrent()

        // Relayed copies arrive FIRST from env-0 (home) and env-2..env-24 for env-1's threads.
        for (relayIdx in envIds.indices) {
            if (relayIdx == 1) continue
            val relayEnv = envIds[relayIdx]
            val cardsArr = JSONArray()
            for (t in 0 until 5) {
                cardsArr.put(
                    JSONObject()
                        .put("id", "thr-shared-$t")
                        .put("title", "Relayed from $relayEnv #$t")
                        .put("status", "idle")
                        .put("updatedAt", "2026-12-21T00:05:00Z")
                        .put("machine", JSONObject().put("nodeId", "env-1").put("name", "Host env-1")),
                )
            }
            bridge.emitInboundFrame(
                relayEnv,
                socks.getValue(relayEnv),
                JSONObject().put("type", "cards_changed").put("subId", "s-$relayEnv").put("cards", cardsArr).toString(),
            )
        }
        // Direct host env-1 sends authoritative copies (even with an earlier timestamp than stale relay!).
        val directArr = JSONArray()
        for (t in 0 until 5) {
            directArr.put(
                JSONObject()
                    .put("id", "thr-shared-$t")
                    .put("title", "Direct Authoritative #$t")
                    .put("status", "running")
                    .put("updatedAt", "2026-12-21T00:04:00Z"),
            )
        }
        bridge.emitInboundFrame(
            "env-1",
            socks.getValue("env-1"),
            JSONObject().put("type", "cards_changed").put("subId", "s-env-1").put("cards", directArr).toString(),
        )
        // Another relayed copy arrives AFTER direct copy: direct MUST still win!
        bridge.emitInboundFrame(
            "env-2",
            socks.getValue("env-2"),
            JSONObject()
                .put("type", "card_changed")
                .put("subId", "s-env-2")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-shared-0")
                        .put("title", "Late Relayed Copy")
                        .put("status", "idle")
                        .put("updatedAt", "2026-12-21T00:10:00Z")
                        .put("machine", JSONObject().put("nodeId", "env-1").put("name", "Host env-1")),
                )
                .toString(),
        )
        runCurrent()

        val threads = client.workspace.value.threads
        assertEquals("25 machines relaying 5 threads MUST deduplicate to exactly 5 cards", 5, threads.size)
        for (t in 0 until 5) {
            val scopedId = "env-1::thr-shared-$t"
            val card = threads.single { it.id == scopedId }
            assertEquals("Direct host copy must win over relayed copy for $scopedId", "Direct Authoritative #$t", card.title)
            val meta = client.threadsListMetadata.value[scopedId]
            assertNotNull("Metadata must exist for $scopedId", meta)
            assertFalse("Winning direct copy must not be flagged as remote machine", meta!!.isRemoteMachine)
        }
    }

    // ---- 2. mergeCardsCursorDelta top-level epoch & cardSeq ----

    @Test
    fun mergeCardsCursorDeltaUpdatesTopLevelEpochAndCardSeqWhilePreservingRemotes() = runTest {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val store = InMemorySecretStore()
        seedHosts(store, "env-home")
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
        val sock = connectHost(bridge, "env-home")
        runCurrent()

        val initialCursor = JSONObject()
            .put("epoch", "ep-alpha")
            .put("cardSeq", 100L)
            .put(
                "remotes",
                JSONArray()
                    .put(JSONObject().put("nodeId", "remote-1").put("epoch", "r1").put("cardSeq", 5L))
                    .put(JSONObject().put("nodeId", "remote-2").put("epoch", "r2").put("cardSeq", 8L)),
            )
        bridge.emitInboundFrame(
            "env-home",
            sock,
            JSONObject()
                .put("type", "cards_caught_up")
                .put("subId", "sub-1")
                .put("delta", false)
                .put("cursor", initialCursor)
                .toString(),
        )
        runCurrent()

        val deltaCursor = JSONObject()
            .put("epoch", "ep-alpha")
            .put("cardSeq", 142L)
            .put(
                "remotes",
                JSONArray().put(JSONObject().put("nodeId", "remote-1").put("epoch", "r1").put("cardSeq", 12L)),
            )
        bridge.emitInboundFrame(
            "env-home",
            sock,
            JSONObject()
                .put("type", "cards_caught_up")
                .put("subId", "sub-1")
                .put("delta", true)
                .put("cursor", deltaCursor)
                .toString(),
        )
        runCurrent()

        val mergedRaw = client.runtime.frames.cardsCursorFor("env-home")
        assertNotNull(mergedRaw)
        val merged = JSONObject(mergedRaw!!)
        assertEquals("Top-level epoch must be preserved/updated on delta", "ep-alpha", merged.optString("epoch"))
        assertEquals("Top-level cardSeq must advance from 100 to 142 on delta", 142L, merged.optLong("cardSeq", -1L))

        val remotesByNode = buildMap {
            val arr = merged.optJSONArray("remotes") ?: JSONArray()
            for (i in 0 until arr.length()) {
                val o = arr.getJSONObject(i)
                put(o.getString("nodeId"), o.getLong("cardSeq"))
            }
        }
        assertEquals(12L, remotesByNode["remote-1"])
        assertEquals("Untouched remote-2 must be preserved on delta", 8L, remotesByNode["remote-2"])
    }

    // ---- 3. Stop double-emitting _threadsListMetadata + workspaceFlow on flush ----

    @Test
    fun singleCardFlushTriggersSingleThreadsViewModelProjectionNotDouble() = runTest {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val store = InMemorySecretStore()
        seedHosts(store, "env-home")
        val bridge = FakeNativeClientBridge()

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = mainDispatcher,
            applicationContext = ctx,
            clockMs = { 20_000L },
        )
        runCurrent()
        val sock = connectHost(bridge, "env-home")
        runCurrent()

        val projectionCount = AtomicInteger(0)
        val vm = ThreadsViewModel(
            coreClient = client,
            scope = backgroundScope,
            clockEpochMs = {
                projectionCount.incrementAndGet()
                20_000L
            },
        )
        runCurrent()
        projectionCount.set(0)

        bridge.emitInboundFrame(
            "env-home",
            sock,
            JSONObject()
                .put("type", "cards_changed")
                .put("subId", "sub-1")
                .put(
                    "cards",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "thr-single-emit")
                            .put("title", "Single Emit Thread")
                            .put("status", "idle")
                            .put("workspace", JSONObject().put("branch", "feat/single-emit"))
                            .put("updatedAt", "2026-12-21T00:00:00Z"),
                    ),
                )
                .toString(),
        )
        runCurrent()

        assertEquals(
            "A single cards flush must trigger exactly 1 ThreadsViewModel projection (not 2 from redundant metadata+workspace emits)",
            1,
            projectionCount.get(),
        )
        assertTrue(vm.uiState.value.flatThreads.any { it.id == "env-home::thr-single-emit" })
        assertEquals("feat/single-emit", client.threadsListMetadata.value["env-home::thr-single-emit"]?.branchName)

        // Metadata-only update (branchName changes while ThreadSummary stays identical) still triggers 1 projection!
        projectionCount.set(0)
        bridge.emitInboundFrame(
            "env-home",
            sock,
            JSONObject()
                .put("type", "card_changed")
                .put("subId", "sub-1")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-single-emit")
                        .put("title", "Single Emit Thread")
                        .put("status", "idle")
                        .put("workspace", JSONObject().put("branch", "feat/meta-only"))
                        .put("updatedAt", "2026-12-21T00:00:00Z"),
                )
                .toString(),
        )
        runCurrent()
        assertEquals("Metadata-only card update must still trigger exactly 1 projection", 1, projectionCount.get())
        assertEquals("feat/meta-only", client.threadsListMetadata.value["env-home::thr-single-emit"]?.branchName)
    }

    // ---- 4. Persisted card baseline cap <= 512 KiB across 100 machines ----

    @Test
    fun persistedCardBaselinesNeverExceed512KiBInSharedPreferences() = runTest {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val prefs = ctx.getSharedPreferences("goat2_cards_cursors_v1", Context.MODE_PRIVATE)
        val store = InMemorySecretStore()
        val envIds = (0 until 100).map { "env-m$it" }.toTypedArray()
        seedHosts(store, *envIds)
        val bridge = FakeNativeClientBridge()

        LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = mainDispatcher,
            applicationContext = ctx,
            clockMs = { 30_000L },
        )
        advanceTimeBy(30_000L)
        runCurrent()

        val pad = "x".repeat(1_024)
        for (envId in envIds) {
            val sock = connectHost(bridge, envId)
            val cardsArr = JSONArray()
            for (c in 0 until 12) {
                cardsArr.put(
                    JSONObject()
                        .put("id", "thr-$envId-$c")
                        .put("title", "Thread $c")
                        .put("latestAnswerExcerpt", pad)
                        .put("status", "idle")
                        .put("updatedAt", "2026-12-21T00:00:00Z"),
                )
            }
            bridge.emitInboundFrame(
                envId,
                sock,
                JSONObject().put("type", "cards_changed").put("subId", "s-$envId").put("cards", cardsArr).toString(),
            )
            bridge.emitInboundFrame(
                envId,
                sock,
                JSONObject()
                    .put("type", "cards_caught_up")
                    .put("subId", "s-$envId")
                    .put("cursor", JSONObject().put("epoch", "ep-$envId").put("cardSeq", 12L))
                    .toString(),
            )
        }
        runCurrent()

        val totalBytes = prefs.all.values.sumOf { (it as? String)?.length ?: 0 }
        assertTrue(
            "SharedPreferences goat2_cards_cursors_v1 total baseline size MUST stay <= 512 KiB across 100 machines (got $totalBytes bytes)",
            totalBytes <= 512 * 1024,
        )
    }

    // ---- 5. Kill SharingStarted.Eagerly & O(N*P) / O(M*N) storms ----

    @Test
    fun offscreenCatalogLibraryInboxStopUsingEagerlyAndIndexLinearly() = runTest {
        val srcDir = locateAppSrcDir()
        val checkedFiles = listOf(
            "main/java/si/goat/mobile/core/auth/LiveNewTaskAndHistoryCalls.kt",
            "main/java/si/goat/mobile/features/library/LiveLibraryAndMemoryClients.kt",
            "main/java/si/goat/mobile/features/threads/LiveInboxAndThreadsActions.kt",
            "main/java/si/goat/mobile/core/transport/LiveThreadsAndFleetClients.kt",
        )
        for (rel in checkedFiles) {
            val src = File(srcDir, rel).readText()
            assertFalse(
                "$rel must not use SharingStarted.Eagerly for off-screen flows",
                src.contains("SharingStarted.Eagerly"),
            )
        }

        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val store = InMemorySecretStore()
        val envIds = (0 until 10).map { "env-p$it" }.toTypedArray()
        seedHosts(store, *envIds)
        val bridge = FakeNativeClientBridge()

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = mainDispatcher,
            applicationContext = ctx,
            clockMs = { 40_000L },
        )
        advanceTimeBy(30_000L)
        runCurrent()

        for (envId in envIds) {
            val sock = connectHost(bridge, envId)
            val projectsArr = JSONArray()
            for (p in 0 until 20) {
                projectsArr.put(
                    JSONObject()
                        .put("id", "proj-$envId-$p")
                        .put("title", "Project $p")
                        .put("workspaceRoot", "/work/$envId/proj-$p"),
                )
            }
            bridge.emitInboundFrame(
                envId,
                sock,
                JSONObject().put("type", "projects").put("projects", projectsArr).toString(),
            )
            val cardsArr = JSONArray()
            for (c in 0 until 50) {
                val pIdx = c % 20
                cardsArr.put(
                    JSONObject()
                        .put("id", "thr-$envId-$c")
                        .put("title", "Task $c")
                        .put("projectId", "proj-$envId-$pIdx")
                        .put("status", if (c % 5 == 0) "running" else "idle")
                        .put("updatedAt", "2026-12-21T00:00:00Z"),
                )
            }
            bridge.emitInboundFrame(
                envId,
                sock,
                JSONObject().put("type", "cards_changed").put("subId", "s-$envId").put("cards", cardsArr).toString(),
            )
        }
        runCurrent()

        // On-demand .value must still return accurate indexed results with 0 collectors!
        val catalog = client.newTaskCatalog.value
        assertEquals(200, catalog.projects.size)
        assertEquals(NewTaskProjectRef("env-p0", "proj-env-p0-0"), catalog.threadProjects["thr-env-p0-0"])

        val libProjects = client.libraryProjects.value
        assertEquals(200, libProjects.size)
        assertEquals(3, libProjects.first { it.environmentId == "env-p0" && it.projectId == "proj-env-p0-0" }.threadCount)

        val summary = client.loadShellSummaryCounts()
        assertTrue(summary is CoreValueResult.Success)
        val counts = (summary as CoreValueResult.Success).value
        assertEquals(50, counts["env-p0"]?.totalCards)
        assertEquals(10, counts["env-p0"]?.runningCards)
    }

    // ---- 6. 48ms streaming markdown throttle + onTrimMemory clears RichMarkdownBlockCache ----

    @Test
    fun streamingMarkdownThrottles120HzUpdatesTo48msAndFlushesPendingTail() {
        var nowMs = 1_000L
        val parser = StreamingRichMarkdownParser(clockMs = { nowMs })
        val sb = StringBuilder()

        // 20 deltas arriving every 8ms (~120Hz = 152ms total span).
        for (i in 0 until 20) {
            if (i > 0) sb.append(' ')
            sb.append("tok$i")
            parser.updateThrottled(sb.toString(), nowMs = nowMs)
            nowMs += 8L
        }

        // First token (t=1000) + at most 3 more projections over 152ms / 48ms = 4 total (NOT 20!).
        assertTrue(
            "120Hz streaming deltas over 152ms must coalesce to <= 5 AST re-projections (got ${parser.reprojectCountForTests})",
            parser.reprojectCountForTests in 1L..5L,
        )
        assertTrue("Trailing tokens within final 48ms window must remain pending for flush", parser.hasPendingProjection)

        val flushed = parser.flushPending(nowMs = nowMs + 48L)
        assertFalse(parser.hasPendingProjection)
        assertEquals(listOf(RichBlock.Paragraph(sb.toString(), 0)), flushed.blocks)
        parser.close()
    }

    @Test
    fun onTrimMemoryClearsRichMarkdownBlockCache() {
        RichMarkdownBlockCache.getOrParse("# Heading\n\nParagraph content for cache trim test")
        assertTrue(RichMarkdownBlockCache.cachedEntryCountForTests() > 0)

        val participant = GoatJvmCacheMemoryTrimParticipant()
        @Suppress("DEPRECATION")
        participant.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW, MemoryPressureLevel.LOW)
        assertEquals(
            "onTrimMemory must clear RichMarkdownBlockCache LRU entries",
            0,
            RichMarkdownBlockCache.cachedEntryCountForTests(),
        )
    }

    // ---- 7. Single quiesceAndClose on ON_STOP ----

    @Test
    fun onStopRunsSingleQuiesceAndCloseAcrossDriverAndLiveClient() = runTest {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val store = InMemorySecretStore()
        seedHosts(store, "env-home")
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

        val directExecutor = Executor { it.run() }
        val owner = FakeLifecycleOwner()
        val driver = GoatAndroidLifecycleDriver(executor = directExecutor)
        driver.attach(ctx, owner)
        owner.handleEvent(Lifecycle.Event.ON_START)
        owner.handleEvent(Lifecycle.Event.ON_RESUME)

        driver.bindNativeClientBridge(bridge)
        driver.registerLifecycleParticipant(client)
        assertEquals(0, bridge.quiesceCount)

        owner.handleEvent(Lifecycle.Event.ON_STOP)
        assertEquals(
            "ON_STOP must invoke bridge.quiesceAndClose exactly ONCE (never double-quiesce across driver + LiveGoatCoreClient)",
            1,
            bridge.quiesceCount,
        )

        // Duplicate didEnterBackground while already backgrounded must NOT double-quiesce.
        client.didEnterBackground()
        assertEquals(1, bridge.quiesceCount)

        // Foreground + second backgrounding quiesces cleanly once more.
        owner.handleEvent(Lifecycle.Event.ON_START)
        owner.handleEvent(Lifecycle.Event.ON_RESUME)
        owner.handleEvent(Lifecycle.Event.ON_STOP)
        assertEquals(2, bridge.quiesceCount)

        driver.detach()
    }

    // ---- 8. Home-only includeRemote/subscribe_fleet gate + push/1 set_push (300ms) ----

    @Test
    fun homeOnlyIncludeRemoteGateAndPushV1SetPushPolicy() = runTest {
        val allHosts = (0 until 100).map { "env-$it" }
        val homeOnlyRemote = allHosts.filter {
            LiveGoatCoreClientCardsStore.shouldIncludeRemoteCards(it, activeEnvironmentId = "env-0", pairedHostIds = allHosts)
        }
        assertEquals(listOf("env-0"), homeOnlyRemote)
        val homeOnlyFleet = allHosts.filter {
            LiveGoatCoreClientCardsStore.shouldSubscribeFullFleet(it, activeEnvironmentId = "env-0", pairedHostIds = allHosts)
        }
        assertEquals(listOf("env-0"), homeOnlyFleet)
        assertNull(LiveGoatCoreClientCardsStore.buildSetPushFrameIfSupported(emptySet()))
        val pushFrame = LiveGoatCoreClientCardsStore.buildSetPushFrameIfSupported(setOf("push/1"))
        assertNotNull(pushFrame)
        assertEquals("set_push", pushFrame!!.getString("type"))
        assertEquals(300, pushFrame.getInt("coalesceMs"))

        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val store = InMemorySecretStore()
        seedHosts(store, "env-push", "env-legacy")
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

        val sockPush = connectHost(bridge, "env-push", capabilities = listOf("push/1"))
        val sockLegacy = connectHost(bridge, "env-legacy", capabilities = emptyList())
        bridge.emitInboundFrame(
            "env-push",
            sockPush,
            JSONObject().put("type", "cards_caught_up").put("subId", "s1").put("cursor", JSONObject().put("epoch", "e1").put("cardSeq", 1L)).toString(),
        )
        // Second caught_up on same socket must NOT resend duplicate set_push!
        bridge.emitInboundFrame(
            "env-push",
            sockPush,
            JSONObject().put("type", "cards_caught_up").put("subId", "s1").put("cursor", JSONObject().put("epoch", "e1").put("cardSeq", 2L)).toString(),
        )
        bridge.emitInboundFrame(
            "env-legacy",
            sockLegacy,
            JSONObject().put("type", "cards_caught_up").put("subId", "s2").put("cursor", JSONObject().put("epoch", "e2").put("cardSeq", 1L)).toString(),
        )
        runCurrent()

        val pushFrames = bridge.sentRawTextFrames.filter { it.second.contains("\"set_push\"") }
        assertEquals("set_push must be sent exactly once to push/1 host and never to legacy host", 1, pushFrames.size)
        assertEquals(sockPush, pushFrames.single().first)
        assertEquals(300, JSONObject(pushFrames.single().second).getInt("coalesceMs"))
        assertTrue(client.shouldIncludeRemoteForHost("env-push"))
        assertFalse(client.shouldIncludeRemoteForHost("env-legacy"))
    }
}
