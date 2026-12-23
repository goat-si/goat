package si.goat.mobile

import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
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
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustBoardApplyResult
import si.goat.mobile.core.ffi.RustBoardPatch
import si.goat.mobile.core.ffi.RustBoardProjectorHandle
import si.goat.mobile.core.ffi.RustBoardScope
import si.goat.mobile.core.ffi.RustFleetApplyOutcome
import si.goat.mobile.core.ffi.RustFleetProjectorHandle
import si.goat.mobile.core.ffi.RustFleetProjectorStats
import si.goat.mobile.core.ffi.RustShellKvStore
import si.goat.mobile.core.ffi.RustThreadBaselineStore
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFleetState
import si.goat.mobile.core.rpc.LiveGoatCoreClientSurfaces
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.artifacts.ARTIFACT_CACHE_TTL_MS
import si.goat.mobile.features.artifacts.createArtifactCache
import si.goat.mobile.features.inbox.InboxCountKind
import si.goat.mobile.features.inbox.InboxQueueState
import si.goat.mobile.features.inbox.InboxViewModel
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardMemberOrigin
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.MobileWireBoardProjector
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.features.usage.RustUsageQueueEnvelope
import si.goat.mobile.features.usage.UsageProviderKind
import si.goat.mobile.features.usage.UsageResolution
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.navigation.resolveFleetHeaderNeedsYouCount

/**
 * Beta 13 Wave A4 / B3 / B1 verification suite:
 * - Wave A4: Offline thread baseline cache hydration + persistence via Rust ConversationCache,
 *   and Artifacts KV migration off EncryptedSharedPreferences (`SecureSecretStore`) onto Rust
 *   `CacheShellHandle` (`shell-store.sqlite`, 7-day TTL) with clean in-memory fallback.
 * - Wave B3: Zero-reflection dual-mode UniFFI delegation for `FleetProjectorHandle`,
 *   `BoardProjectorHandle`, and `UsageAndQueueOpsHandle` (`usage_project_ledger_json` /
 *   `usage_aggregate_fleet_json`).
 * - Wave B1: Unified RN-parity person-routed Inbox badge count across `workspace.needsYouCount`,
 *   `WorkspaceFleetHeader`, `InboxViewModel`, and `InboxQueueState.count` without multi-host
 *   `notification_dismissed` clobbering.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta13BaselinesArtifactsRustParityTest {

    private class RecordingSecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        val reads = AtomicInteger(0)
        val writes = AtomicInteger(0)
        val removes = AtomicInteger(0)
        val containsChecks = AtomicInteger(0)

        fun totalTouches(): Int = reads.get() + writes.get() + removes.get() + containsChecks.get()

        override fun getString(key: String): String? {
            reads.incrementAndGet()
            return map[key]
        }

        override fun putString(key: String, value: String): Boolean {
            writes.incrementAndGet()
            map[key] = value
            return true
        }

        override fun remove(key: String): Boolean {
            removes.incrementAndGet()
            return map.remove(key) != null
        }

        override fun contains(key: String): Boolean {
            containsChecks.incrementAndGet()
            return map.containsKey(key)
        }
    }

    private class FakeShellKvStore : RustShellKvStore {
        data class Entry(val value: String, val updatedAtMs: Long, val expiresAtMs: Long)

        val entries = LinkedHashMap<Pair<String, String>, Entry>()
        val setCalls = mutableListOf<Triple<String, String, Long>>()
        val getCalls = AtomicInteger(0)
        val deleteCalls = AtomicInteger(0)
        val prefixScanCalls = AtomicInteger(0)

        override fun get(namespace: String, key: String, nowMs: Long): String? =
            getEntry(namespace, key, nowMs)?.first

        override fun getEntry(namespace: String, key: String, nowMs: Long): Pair<String, Long>? {
            getCalls.incrementAndGet()
            val entry = entries[namespace to key] ?: return null
            if (nowMs >= entry.expiresAtMs) {
                entries.remove(namespace to key)
                return null
            }
            return entry.value to entry.updatedAtMs
        }

        override fun set(namespace: String, key: String, value: String, ttlMs: Long, nowMs: Long): Boolean {
            setCalls.add(Triple(namespace, key, ttlMs))
            entries[namespace to key] = Entry(value, nowMs, nowMs + ttlMs)
            return true
        }

        override fun delete(namespace: String, key: String): Boolean {
            deleteCalls.incrementAndGet()
            return entries.remove(namespace to key) != null
        }

        override fun prefixKeys(namespace: String, prefix: String, nowMs: Long): List<String> {
            prefixScanCalls.incrementAndGet()
            return entries.entries
                .filter { (k, v) -> k.first == namespace && k.second.startsWith(prefix) && nowMs < v.expiresAtMs }
                .map { it.key.second }
                .sorted()
        }
    }

    private val mainDispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(mainDispatcher)
        DirectFleetBoardUsageUniFfi.resetForTests()
    }

    @After
    fun tearDown() {
        DirectFleetBoardUsageUniFfi.resetForTests()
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

    // ---- Wave A4: Offline Thread Baselines ----

    @Test
    fun waveA4_loadThreadPageHydratesColdFromBaselineCacheAndPersistsFreshPage() = runTest {
        val cachedBaselines = LinkedHashMap<String, Pair<Long, String>>()
        val savedCalls = mutableListOf<Triple<String, String, Long>>()
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = {
            object : RustThreadBaselineStore {
                override fun loadThreadBaselineJson(
                    environmentId: String,
                    threadId: String,
                    required: Boolean,
                ): Pair<Long, String>? = cachedBaselines["$environmentId:$threadId"]

                override fun saveThreadBaselineJson(
                    environmentId: String,
                    threadId: String,
                    seq: Long,
                    rawPageJson: String,
                    essential: Boolean,
                ): Long {
                    savedCalls.add(Triple(environmentId, threadId, seq))
                    cachedBaselines["$environmentId:$threadId"] = seq to rawPageJson
                    return 1L
                }
            }
        }

        val cachedJson = """
            {"lines":[
                {"v":1,"seq":4,"at":"2026-12-20T10:00:00Z","type":"input.accepted","text":"Offline prompt"},
                {"v":1,"seq":5,"at":"2026-12-20T10:00:02Z","type":"item.completed","item":{"id":"asst-5","type":"assistant_message","text":"Cached offline answer"}}
            ]}
        """.trimIndent()
        cachedBaselines["env-mac:thr-offline"] = 5L to cachedJson

        val bridge = FakeNativeClientBridge()
        var allowRpc = false
        val freshJson = """
            {"lines":[
                {"v":1,"seq":4,"at":"2026-12-20T10:00:00Z","type":"input.accepted","text":"Offline prompt"},
                {"v":1,"seq":5,"at":"2026-12-20T10:00:02Z","type":"item.completed","item":{"id":"asst-5","type":"assistant_message","text":"Cached offline answer"}},
                {"v":1,"seq":10,"at":"2026-12-20T10:05:00Z","type":"item.completed","item":{"id":"asst-10","type":"assistant_message","text":"Fresh online reply"}}
            ]}
        """.trimIndent()
        bridge.rpcResponder = { req ->
            if (req.method == "read_page" && allowRpc) true to freshJson else false to "offline"
        }

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 1_797_768_000_000L },
        )

        // 1. Offline cold load: RPC fails, yet thread hydrates from Rust ConversationCache baseline!
        val parsesBefore = client.runtime.outboxSync.readPageFullParseCount.get()
        client.runtime.outboxSync.loadThreadPage("env-mac::thr-offline")
        val offlineSnap = client.observeThread("env-mac::thr-offline").value
        assertNotNull("Expected offline hydrated snapshot", offlineSnap)
        assertEquals(2, offlineSnap!!.items.size)
        assertTrue(offlineSnap.items.any { it.body == "Cached offline answer" })
        assertTrue(offlineSnap.isOffline)
        assertFalse(offlineSnap.isStreaming)
        assertEquals("Baseline hydration must not inflate RPC readPageFullParseCount", parsesBefore, client.runtime.outboxSync.readPageFullParseCount.get())

        // 2. Host comes online and read_page succeeds -> fresh page is rendered AND persisted to Rust ConversationCache!
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-mac",
                socketId = "sock-mac",
                connected = true,
                attachmentEpoch = 1L,
                revision = 1L,
            ),
        )
        allowRpc = true
        client.runtime.outboxSync.loadThreadPage("env-mac::thr-offline")
        val onlineSnap = client.observeThread("env-mac::thr-offline").value!!
        assertEquals(3, onlineSnap.items.size)
        assertTrue(onlineSnap.items.any { it.body == "Fresh online reply" })
        assertEquals(1L, client.runtime.outboxSync.readPageFullParseCount.get() - parsesBefore)
        assertEquals(listOf(Triple("env-mac", "thr-offline", 10L)), savedCalls)
        assertEquals(10L, cachedBaselines["env-mac:thr-offline"]?.first)

        // 3. Stale baseline (seq 4..5, hasMore=false) followed by newer read_page (seq 51..52, hasMore=true)
        //    must cleanly replace baseline items & pagination cursors without splicing a seq 6..50 gap!
        cachedBaselines["env-mac:thr-advanced"] = 5L to cachedJson
        val advancedJson = """
            {"hasMore":true,"lines":[
                {"v":1,"seq":51,"at":"2026-12-20T11:00:00Z","type":"input.accepted","text":"Newer question"},
                {"v":1,"seq":52,"at":"2026-12-20T11:00:05Z","type":"item.completed","item":{"id":"asst-52","type":"assistant_message","text":"Newer answer"}}
            ]}
        """.trimIndent()
        bridge.rpcResponder = { req ->
            // The older lines, which Beta .24 fills in by itself, do not come here.
            if (req.method == "read_page" && JSONObject(req.paramsJson).getInt("limit") != 70) true to advancedJson else false to "err"
        }
        client.runtime.outboxSync.loadThreadPage("env-mac::thr-advanced")
        val advancedSnap = client.observeThread("env-mac::thr-advanced").value!!
        assertEquals(2, advancedSnap.items.size)
        assertTrue(advancedSnap.items.none { it.body == "Cached offline answer" })
        assertTrue("Fresh read_page hasMore=true must not be poisoned by stale baseline", advancedSnap.hasMoreHistory)
        assertEquals(51L, client.runtime.oldestLoadedSeqForThread("env-mac::thr-advanced"))

        // 4. Also verify LiveGoatCoreClientSurfaces path directly (existing loadThreadBaselinePage / saveThreadBaselineJson)
        val fakeConvo = WaveWireAndroid2Test.FakeRustConversationCache()
        val surfaces = LiveGoatCoreClientSurfaces().apply {
            attachRustConversationCacheForTest(fakeConvo)
        }
        client.runtime.outboxSync.attachBaselineSurfaces(surfaces)
        client.runtime.outboxSync.loadThreadPage("env-mac::thr-surfaces")
        assertTrue("Expected saveThreadBaselineJson via LiveGoatCoreClientSurfaces", fakeConvo.scopes.containsKey("env-mac:thr-surfaces"))
    }

    // ---- Wave A4: Artifacts Cache off EncryptedSharedPreferences onto CacheShellHandle ----

    @Test
    fun waveA4_artifactsCacheMigratedOffSecureSecretStoreOntoRustShellKvWith7DayTtl() = runTest {
        val secretStore = RecordingSecretStore()
        val fakeShellKv = FakeShellKvStore()
        DirectFleetBoardUsageUniFfi.shellKvStoreFactoryOverride = { fakeShellKv }

        val now = AtomicLong(1_797_768_000_000L)
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = secretStore,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { now.get() },
        )
        val kvResult = client.openArtifactCache("env-mac")
        assertTrue("Expected openArtifactCache success", kvResult is HostCallResult.Success)
        val kv = (kvResult as HostCallResult.Success).value
        val cache = createArtifactCache(
            kv = kv,
            environmentId = "env-mac",
            ttlMs = ARTIFACT_CACHE_TTL_MS,
            clock = { now.get() },
        )
        val beforeTouches = secretStore.totalTouches()
        cache.writeList(
            listOf(
                ArtifactRecord(
                    artifactId = "art-1",
                    title = "Design Spec",
                    kind = "markdown",
                    latestVersion = 1,
                    latestVersionId = "v1",
                    updatedAtMs = now.get(),
                    createdAtMs = now.get(),
                    starred = false,
                ),
            ),
            now = now.get(),
            complete = true,
        )
        cache.writeText("art-1", "v1", "sha-1", "Hello multi-MB artifact body", now = now.get())

        // Zero EncryptedSharedPreferences touches!
        assertEquals(
            "Artifacts cache must NEVER read/write SecureSecretStore (EncryptedSharedPreferences)",
            beforeTouches,
            secretStore.totalTouches(),
        )
        assertTrue("Rust CacheShellHandle.kvSet must be called", fakeShellKv.setCalls.isNotEmpty())
        assertTrue(
            "Every CacheShellHandle.kvSet write must use 7-day ARTIFACT_CACHE_TTL_MS",
            fakeShellKv.setCalls.all { it.first == "artifacts.cache.v1.env-mac" && it.third == ARTIFACT_CACHE_TTL_MS },
        )

        // Fresh cold read on a new client instance reads back from Rust CacheShellHandle.kvGet!
        val coldClient = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = secretStore,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { now.get() },
        )
        val beforeColdArtifactTouches = secretStore.totalTouches()
        val coldKv = (coldClient.openArtifactCache("env-mac") as HostCallResult.Success).value
        val coldCache = createArtifactCache(coldKv, "env-mac", ARTIFACT_CACHE_TTL_MS, clock = { now.get() })
        assertEquals("Hello multi-MB artifact body", coldCache.readText("art-1", "v1", "sha-1")?.value)
        assertTrue("Expected CacheShellHandle.kvGet read", fakeShellKv.getCalls.get() > 0)

        // Clear sweeps shell-store.sqlite via prefixScan + delete and still has zero SecureSecretStore touches.
        coldCache.clear()
        assertTrue("Expected CacheShellHandle.kvPrefixScan during clear", fakeShellKv.prefixScanCalls.get() > 0)
        assertTrue("Expected CacheShellHandle.kvDelete during clear", fakeShellKv.deleteCalls.get() > 0)
        assertTrue("All persisted keys for env-mac must be removed after clear", fakeShellKv.entries.isEmpty())
        assertEquals(beforeColdArtifactTouches, secretStore.totalTouches())

        // Clean in-memory fallback (stub mode: shellKv == null) also respects 7-day TTL.
        DirectFleetBoardUsageUniFfi.shellKvStoreFactoryOverride = null
        val stubClient = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = secretStore,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { now.get() },
        )
        val beforeStubArtifactTouches = secretStore.totalTouches()
        val stubKv = (stubClient.openArtifactCache("env-stub") as HostCallResult.Success).value
        stubKv.write("k1", "v1")
        assertEquals("v1", stubKv.read("k1"))
        now.addAndGet(ARTIFACT_CACHE_TTL_MS + 1L)
        assertNull("Expired in-memory entry must not be returned after 7d TTL", stubKv.read("k1"))
        assertEquals(beforeStubArtifactTouches, secretStore.totalTouches())
    }

    // ---- Wave B3: FleetProjectorHandle, BoardProjectorHandle, UsageAndQueueOpsHandle ----

    @Test
    fun waveB3_fleetFramesDelegateToRustFleetProjectorHandleAndSuppressNoOpDeltas() {
        var resetCount = 0
        var framesIn = 0L
        var framesSuppressed = 0L
        val lastByNode = LinkedHashMap<String, String>()
        DirectFleetBoardUsageUniFfi.fleetProjectorFactoryOverride = {
            object : RustFleetProjectorHandle {
                override fun applyFrameJson(frameJson: String): RustFleetApplyOutcome {
                    framesIn += 1
                    val obj = JSONObject(frameJson)
                    val type = obj.optString("type")
                    if (type == "fleet_summary") {
                        lastByNode.clear()
                        val arr = obj.optJSONArray("machines") ?: JSONArray()
                        for (i in 0 until arr.length()) {
                            val m = arr.getJSONObject(i)
                            val id = m.getJSONObject("machine").getString("nodeId")
                            lastByNode[id] = "${m.optString("state")}:${m.optInt("running")}"
                        }
                        return RustFleetApplyOutcome(true, suppressed = false, changedCount = lastByNode.size, totalMachines = lastByNode.size, filteredJson = frameJson)
                    }
                    if (type == "fleet_delta") {
                        val updated = obj.optJSONArray("updated") ?: JSONArray()
                        val dirty = JSONArray()
                        for (i in 0 until updated.length()) {
                            val m = updated.getJSONObject(i)
                            val id = m.getJSONObject("machine").getString("nodeId")
                            val sig = "${m.optString("state")}:${m.optInt("running")}"
                            if (lastByNode[id] != sig) {
                                lastByNode[id] = sig
                                dirty.put(m)
                            }
                        }
                        if (dirty.length() == 0 && (obj.optJSONArray("removed")?.length() ?: 0) == 0) {
                            framesSuppressed += 1
                            return RustFleetApplyOutcome(true, suppressed = true, changedCount = 0, totalMachines = lastByNode.size, filteredJson = null)
                        }
                        val filtered = JSONObject(frameJson).put("updated", dirty).toString()
                        return RustFleetApplyOutcome(true, suppressed = false, changedCount = dirty.length(), totalMachines = lastByNode.size, filteredJson = filtered)
                    }
                    return RustFleetApplyOutcome(false, false, 0, lastByNode.size, null)
                }

                override fun reset() {
                    resetCount += 1
                    lastByNode.clear()
                }

                override fun stats(): RustFleetProjectorStats =
                    RustFleetProjectorStats(framesIn, framesSuppressed, lastByNode.size.toLong(), framesIn - framesSuppressed)
            }
        }

        val fleet = LiveGoatCoreClientFleetState { 1_797_768_000_000L }
        val summary = JSONObject(
            """{"type":"fleet_summary","machines":[
                {"machine":{"nodeId":"peer-1","name":"Mac Mini"},"state":"online","running":1,"waiting":0},
                {"machine":{"nodeId":"peer-2","name":"Linux Box"},"state":"online","running":2,"waiting":0}
            ]}""",
        )
        assertTrue(fleet.handleFleetSummaryFrame("hub-1", summary))
        assertEquals(2, fleet.allMachines().size)

        // Identical no-op delta is suppressed by Rust FleetProjectorHandle -> returns false (zero UI churn)!
        val noopDelta = JSONObject(
            """{"type":"fleet_delta","updated":[
                {"machine":{"nodeId":"peer-1","name":"Mac Mini"},"state":"online","running":1,"waiting":0}
            ]}""",
        )
        assertFalse("Redundant fleet_delta must be suppressed by Rust FleetProjectorHandle", fleet.handleFleetDeltaFrame("hub-1", noopDelta))
        assertEquals(1L, fleet.fleetProjectorStats("hub-1")?.framesSuppressed)

        // Mixed delta (1 unchanged + 1 changed) is filtered to ONLY dirty peer-2!
        val partialDelta = JSONObject(
            """{"type":"fleet_delta","updated":[
                {"machine":{"nodeId":"peer-1","name":"Mac Mini"},"state":"online","running":1,"waiting":0},
                {"machine":{"nodeId":"peer-2","name":"Linux Box"},"state":"online","running":5,"waiting":1}
            ]}""",
        )
        assertTrue(fleet.handleFleetDeltaFrame("hub-1", partialDelta))
        assertEquals(5, fleet.allMachines().first { it.nodeId == "peer-2" }.activeThreadCount)

        // Disconnect resets projector state cleanly.
        fleet.markHubDisconnected("hub-1")
        assertEquals(1, resetCount)
        fleet.clearEnvironment("hub-1")
        assertEquals(2, resetCount)
    }

    @Test
    fun waveB3_boardProjectorDelegatesToRustBoardProjectorHandleAndEnforcesMachineScope() {
        var resetCalls = 0
        var applyCalls = 0
        val sampleEvent = BoardEvent(
            seq = 7L,
            eventId = "ev-rust-7",
            author = BoardAuthor.Member("m-1"),
            kind = BoardEventKind.PROGRESS,
            text = "Projected directly in Rust BoardProjectorHandle",
            urgent = false,
            rootEventId = "ev-rust-7",
            replyTo = null,
            channel = "main",
            createdAtMs = 1_797_768_000_000L,
        )
        val sampleMember = BoardMembership(
            memberId = "m-1",
            active = true,
            threadKey = "thr-1",
            origin = BoardMemberOrigin.OWNER,
            alias = "coordinator",
            hostName = "Mac Studio",
            channels = listOf("main"),
            status = null,
            muted = false,
            lastReadSeq = 7L,
        )
        val fakePatch = RustBoardPatch(
            boardId = "brd_rust_1",
            epoch = "ep-1",
            revision = 3L,
            highWaterSeq = 7L,
            activeMemberCount = 1,
            readOnly = false,
            tombstoned = false,
            events = listOf(sampleEvent),
            receipts = mapOf("ev-rust-7" to BoardReceiptState.RESOLVED),
            members = listOf(sampleMember),
            channels = emptyList(),
            plan = BoardPlanView(),
        )

        DirectFleetBoardUsageUniFfi.boardProjectorFactoryOverride = {
            object : RustBoardProjectorHandle {
                override fun resetSnapshotJson(scope: RustBoardScope, snapshotJson: String): RustBoardPatch {
                    resetCalls += 1
                    return fakePatch
                }

                override fun applyUpdateJson(scope: RustBoardScope, updateJson: String): RustBoardApplyResult {
                    applyCalls += 1
                    return RustBoardApplyResult(revision = 4L, applied = true)
                }

                override fun drainPatch(scope: RustBoardScope, fromRevision: Long): RustBoardPatch = fakePatch
                override fun markRead(scope: RustBoardScope, seq: Long): Boolean = true
                override fun removeScope(scope: RustBoardScope): Boolean = true
                override fun revision(scope: RustBoardScope): Long = 4L
                override fun scopeCount(): Int = 1
            }
        }

        val projected = MobileWireBoardProjector.projectBoardReadResult(
            """{"boardId":"brd_rust_1","epoch":"ep-1","highWater":7,"events":[]}""",
        )
        assertNotNull(projected)
        assertEquals(1, resetCalls)
        assertEquals("brd_rust_1", projected!!.boardId)
        assertEquals(7L, projected.highWater)
        assertEquals("Projected directly in Rust BoardProjectorHandle", projected.events.single().text)
        assertEquals(BoardReceiptState.RESOLVED, projected.receipts["ev-rust-7"])
        assertEquals("coordinator", projected.members.single().alias)

        // Stateful handle + machine.nodeId scoping enforcement
        val handle = MobileWireBoardProjector.createRustBoardProjector()!!
        val scope = RustBoardScope(1L, "env-1", "node-A", "brd_rust_1", "ep-1")
        val wrongMachine = MobileWireBoardProjector.applyRustBoardUpdate(
            projector = handle,
            scope = scope,
            rawFrameJson = """{"machine":{"nodeId":"node-B"},"update":{"type":"summary","boardId":"brd_rust_1"}}""",
            expectedMachineNodeId = "node-A",
        )
        assertNull("Mismatched machine.nodeId must be rejected before Rust applyUpdateJson", wrongMachine)
        assertEquals(0, applyCalls)

        val matchedMachine = MobileWireBoardProjector.applyRustBoardUpdate(
            projector = handle,
            scope = scope,
            rawFrameJson = """{"machine":{"nodeId":"node-A"},"update":{"type":"summary","boardId":"brd_rust_1"}}""",
            expectedMachineNodeId = "node-A",
        )
        assertNotNull(matchedMachine)
        assertTrue(matchedMachine!!.applied)
        assertEquals(1, applyCalls)

        // enforceMachineScope=true with expectedMachineNodeId=null rejects frames tagged with a remote machine.
        val remoteRejected = MobileWireBoardProjector.applyRustBoardUpdate(
            projector = handle,
            scope = scope,
            rawFrameJson = """{"machine":{"nodeId":"node-A"},"update":{"type":"summary","boardId":"brd_rust_1"}}""",
            expectedMachineNodeId = null,
            enforceMachineScope = true,
        )
        assertNull("Remote machine frame must be rejected when expecting local (null) machine scope", remoteRejected)
        assertEquals(1, applyCalls)
    }

    @Test
    fun waveB3_usageCatalogDelegatesLedgerAndFleetAggregationToRustFfi() {
        var ledgerFfiCalls = 0
        var fleetFfiCalls = 0
        val observedSinceDays = mutableListOf<String>()
        DirectFleetBoardUsageUniFfi.usageProjectLedgerOverride = { envId, label, _, sinceDay, _, _, _ ->
            ledgerFfiCalls += 1
            observedSinceDays.add(sinceDay)
            RustUsageQueueEnvelope(
                schemaVersion = 1,
                kind = "usage_environment_summary",
                payloadJson = """
                    {
                      "schemaVersion": 1,
                      "kind": "usage_environment_summary",
                      "data": {
                        "environmentId": "$envId",
                        "label": "$label",
                        "enabled": true,
                        "connected": true,
                        "hasSummary": true,
                        "totals": {
                          "totalTokens": 98765,
                          "costUsd": 4.25,
                          "sessions": 6,
                          "cachedInputTokens": 12000,
                          "uncachedInputTokens": 40000,
                          "cacheCreationTokens": 1500,
                          "outputTokens": 35000,
                          "reasoningTokens": 10265,
                          "unpricedShare": 0.125,
                          "records": 8
                        },
                        "providers": [
                          {"provider": "claude", "totalTokens": 98765, "costUsd": 4.25, "sessions": 6}
                        ],
                        "models": [
                          {"id": "claude:claude-sonnet-4-6", "provider": "claude", "model": "claude-sonnet-4-6", "totalTokens": 98765, "costUsd": 4.25}
                        ],
                        "daily": [
                          {"key": "2026-12-20", "totalTokens": 98765, "costUsd": 4.25, "sessions": 6, "byProvider": [{"provider": "claude", "totalTokens": 98765, "costUsd": 4.25, "sessions": 6}]}
                        ],
                        "hourly": [],
                        "configuredWidgetProviders": ["claude"]
                      }
                    }
                """.trimIndent(),
            )
        }
        DirectFleetBoardUsageUniFfi.usageAggregateFleetOverride = { _, _, nowMs ->
            fleetFfiCalls += 1
            RustUsageQueueEnvelope(1, "fleet_usage_summary", """{"schemaVersion":1,"kind":"fleet_usage_summary","data":{"totalTokens":98765,"nowEpochMs":$nowMs}}""")
        }

        val catalog = LiveGoatCoreClientUsageAndCatalog { 1_797_768_000_000L }
        val window = UsageWindowRequest(sinceDay = "2026-12-14", untilDay = "2026-12-20", timeZone = "UTC", resolution = UsageResolution.DAY)
        val rawLedger = JSONObject("""{"week7d":{"totals":{"totalTokens":1,"effectiveCostUsd":0.01}}}""")
        val snapshot = catalog.buildUsageSnapshot(
            window = window,
            targetHosts = listOf(
                PersistedPairedHost(
                    environmentId = "env-mac",
                    label = "Mac Studio",
                    nodeId = "pen-node-1",
                    remoteNoisePubB64 = "",
                    deviceId = "env-mac",
                    relays = emptyList(),
                    direct = emptyList(),
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                ),
            ),
            connectedEnvIds = setOf("env-mac"),
            fetchedLedgers = mapOf("env-mac" to rawLedger),
        )

        assertEquals("Rust usage_project_ledger_json must be invoked", 1, ledgerFfiCalls)
        val summary = snapshot.environments.single()
        assertEquals(98_765L, summary.totalTokens)
        assertEquals(4.25, summary.costUsd, 0.0001)
        assertEquals(12_000L, summary.cachedInputTokens)
        assertEquals(40_000L, summary.uncachedInputTokens)
        assertEquals(1_500L, summary.cacheWriteTokens)
        assertEquals(35_000L, summary.outputTokens)
        assertEquals(10_265L, summary.reasoningTokens)
        assertEquals(6, summary.sessions)
        assertEquals(8, summary.recordCount)
        assertEquals(UsageProviderKind.CLAUDE, summary.providers.single().provider)
        assertEquals("claude-sonnet-4-6", summary.models.single().modelId)
        assertEquals("2026-12-20", summary.daily.single().day)
        assertTrue(UsageProviderKind.CLAUDE in summary.configuredWidgetProviders)

        val fleetEnv = catalog.aggregateFleetUsageJson("[]", null, 1_797_768_000_000L)
        assertEquals(1, fleetFfiCalls)
        assertEquals("fleet_usage_summary", fleetEnv.kind)
        assertTrue(fleetEnv.payloadJson.contains("98765"))

        // Verify UsageResolution.HOUR maps effectiveSince to untilDay so Rust selects the "today" bucket.
        val hourWindow = UsageWindowRequest(sinceDay = "2026-12-14", untilDay = "2026-12-20", timeZone = "UTC", resolution = UsageResolution.HOUR)
        catalog.parseLedgerToEnvironmentSummary("env-mac", "Mac Studio", "env-mac", true, rawLedger, hourWindow)
        assertEquals(listOf("2026-12-14", "2026-12-20"), observedSinceDays)
    }

    // ---- Wave B1: Unified 3-Way Inbox Badge Count ----

    @Test
    fun waveB1_unifiedInboxBadgeExcludesAgentRoutedAndPreventsMultiHostDismissClobber() = runTest {
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_797_768_000_000L },
        )
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-a",
                socketId = "sock-a",
                connected = true,
                attachmentEpoch = 1L,
                revision = 1L,
            ),
        )
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-b",
                socketId = "sock-b",
                connected = true,
                attachmentEpoch = 1L,
                revision = 2L,
            ),
        )

        fun openDecision(id: String, threadId: String, routedTo: String? = null): JSONObject = JSONObject().apply {
            put("id", id)
            put("source", "pending_request")
            put("kind", "approval")
            put("title", "Approve $id")
            put("context", "Run command")
            put("status", "open")
            put("createdAt", "2026-12-20T12:00:00Z")
            put("updatedAt", "2026-12-20T12:00:00Z")
            if (routedTo != null) put("routedTo", routedTo)
            put("pending", JSONObject().put("threadId", threadId).put("requestId", "req-$id"))
        }

        val inboxA = JSONObject().put("type", "inbox").put(
            "items",
            JSONArray()
                .put(openDecision("a-person-1", "t-a1"))
                .put(openDecision("a-person-2", "t-a2"))
                .put(openDecision("a-agent-1", "t-a3", routedTo = "parent")),
        ).toString()
        val inboxB = JSONObject().put("type", "inbox").put(
            "items",
            JSONArray()
                .put(openDecision("b-person-1", "t-b1"))
                .put(openDecision("b-person-2", "t-b2"))
                .put(openDecision("b-person-3", "t-b3"))
                .put(openDecision("b-agent-1", "t-b4", routedTo = "parent")),
        ).toString()

        bridge.emitInboundFrame("env-a", "sock-a", inboxA)
        bridge.emitInboundFrame("env-b", "sock-b", inboxB)

        // All 4 surfaces must agree on 5 person-routed waiting items (excluding the 2 routedTo="parent" items).
        assertEquals(5, client.workspace.value.needsYouCount)
        assertEquals(InboxCountKind.NEED_YOU to 5, InboxQueueState(client.inboxQueue.value.items).count)
        assertEquals(5, resolveFleetHeaderNeedsYouCount(client.workspace.value))
        val vm = InboxViewModel(client, backgroundScope, computeDispatcher = dispatcher)
        assertEquals(5, vm.uiState.value.needsYouCount)

        // Single-host notification_dismissed(badgeCount=0) on env-a MUST NOT clobber env-b's 3 waiting items,
        // and ALL 4 surfaces must stay in lockstep at 3!
        bridge.emitInboundFrame(
            "env-a",
            "sock-a",
            """{"type":"notification_dismissed","threadId":"t-a1","reason":"thread_read","threadOpenAsks":0,"badgeCount":0}""",
        )
        assertEquals(
            "Single-host notification_dismissed(0) on env-a must preserve env-b's 3 waiting items",
            3,
            client.workspace.value.needsYouCount,
        )
        assertEquals(3, resolveFleetHeaderNeedsYouCount(client.workspace.value))
        assertEquals(InboxCountKind.NEED_YOU to 3, InboxQueueState(client.inboxQueue.value.items).count)
        assertEquals(3, vm.uiState.value.needsYouCount)

        // Fresh inbox frame on env-a supersedes the dismissed override with authoritative items.
        val inboxAUpdated = JSONObject().put("type", "inbox").put(
            "items",
            JSONArray().put(openDecision("a-person-4", "t-a4")),
        ).toString()
        bridge.emitInboundFrame("env-a", "sock-a", inboxAUpdated)
        assertEquals(4, client.workspace.value.needsYouCount)
        assertEquals(InboxCountKind.NEED_YOU to 4, InboxQueueState(client.inboxQueue.value.items).count)
        assertEquals(4, vm.uiState.value.needsYouCount)

        // Disconnecting env-b drops its 3 un-relayed waiting items from ALL 4 surfaces (leaving env-a's 1).
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-b",
                socketId = "sock-b",
                connected = false,
                attachmentEpoch = 1L,
                revision = 3L,
            ),
        )
        assertEquals(1, client.workspace.value.needsYouCount)
        assertEquals(1, resolveFleetHeaderNeedsYouCount(client.workspace.value))
        assertEquals(InboxCountKind.NEED_YOU to 1, InboxQueueState(client.inboxQueue.value.items).count)
        assertEquals(1, vm.uiState.value.needsYouCount)

        // Reconnecting env-b via phone_hello recovers its cached inbox items across all surfaces.
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-b",
                socketId = "sock-b-2",
                connected = true,
                attachmentEpoch = 2L,
                revision = 4L,
            ),
        )
        bridge.emitInboundFrame("env-b", "sock-b-2", """{"type":"phone_hello","environmentId":"env-b","label":"Host B"}""")
        assertEquals(4, client.workspace.value.needsYouCount)

        // Dual-host direct + relay dedup: peer-b direct item relayed through hub-a must stay owned by peer-b
        // when both are active, fall back to hub-a if peer-b disconnects, and keep routedToAgent intact!
        val relayedFromB = openDecision("shared-item", "t-shared").apply {
            put("machine", JSONObject().put("nodeId", "env-b").put("name", "Host B"))
        }
        val directOnB = openDecision("shared-item", "t-shared")
        bridge.emitInboundFrame("env-b", "sock-b-2", JSONObject().put("type", "inbox").put("items", JSONArray().put(directOnB)).toString())
        bridge.emitInboundFrame("env-a", "sock-a", JSONObject().put("type", "inbox").put("items", JSONArray().put(relayedFromB)).toString())
        // Re-refresh env-b (direct) AFTER hub-a already holds relayed copy -> direct must STILL own it even if hub-a dismisses!
        bridge.emitInboundFrame("env-b", "sock-b-2", JSONObject().put("type", "inbox").put("items", JSONArray().put(directOnB)).toString())
        assertEquals(1, client.workspace.value.needsYouCount)
        bridge.emitInboundFrame("env-a", "sock-a", """{"type":"notification_dismissed","threadId":"t-x","reason":"thread_read","threadOpenAsks":0,"badgeCount":0}""")
        assertEquals("Hub-A dismissal must not wipe Peer-B's direct-owned item", 1, client.workspace.value.needsYouCount)

        // Clear hub-a dismissal with fresh relayed inbox, then disconnect peer-b -> hub-a relay fallback keeps item visible!
        bridge.emitInboundFrame("env-a", "sock-a", JSONObject().put("type", "inbox").put("items", JSONArray().put(relayedFromB)).toString())
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-b",
                socketId = "sock-b-2",
                connected = false,
                attachmentEpoch = 2L,
                revision = 5L,
            ),
        )
        assertEquals("Active hub-a relay must preserve shared item when peer-b disconnects", 1, client.workspace.value.needsYouCount)

        // Clearing the last environments must empty workspace.inboxItems completely (zero leaked items!).
        client.runtime.frames.clearEnvironment("env-a")
        client.runtime.frames.clearEnvironment("env-b")
        assertTrue("clearEnvironment on last host must clear workspace.inboxItems", client.workspace.value.inboxItems.isEmpty())
        assertEquals(0, client.workspace.value.needsYouCount)
        assertEquals(0, vm.uiState.value.needsYouCount)
    }

    // ---- Source Contract & Zero Reflection Ratchet Check ----

    @Test
    fun waveB3_directUniFfiAdapterExistsInDirectAndStubWithZeroReflection() {
        val srcDir = locateAppSrcDir()
        val directFile = File(srcDir, "uniffiDirect/java/si/goat/mobile/core/ffi/DirectFleetBoardUsageUniFfi.kt")
        val stubFile = File(srcDir, "uniffiStub/java/si/goat/mobile/core/ffi/DirectFleetBoardUsageUniFfi.kt")
        assertTrue("DirectFleetBoardUsageUniFfi.kt must exist in uniffiDirect", directFile.isFile)
        assertTrue("DirectFleetBoardUsageUniFfi.kt must exist in uniffiStub", stubFile.isFile)

        val directSrc = directFile.readText()
        assertTrue(directSrc.contains("FleetProjectorHandle"))
        assertTrue(directSrc.contains("BoardProjectorHandle"))
        assertTrue(directSrc.contains("usageProjectLedgerJson"))
        assertTrue(directSrc.contains("usageAggregateFleetJson"))
        assertTrue(directSrc.contains("CacheShellHandle"))
        assertTrue(directSrc.contains("ConversationCache"))
        assertFalse(directSrc.contains("java.lang.reflect"))
        assertFalse(directSrc.contains("Class.forName"))

        // Verify LiveGoatRichContentArtifacts no longer references SecureSecretStore in code.
        val artifactsFile = File(srcDir, "main/java/si/goat/mobile/core/media/LiveGoatRichContentArtifacts.kt")
        assertFalse(
            "LiveGoatRichContentArtifacts must not import SecureSecretStore",
            artifactsFile.readText().contains("import si.goat.mobile.core.storage.SecureSecretStore"),
        )
    }
}
