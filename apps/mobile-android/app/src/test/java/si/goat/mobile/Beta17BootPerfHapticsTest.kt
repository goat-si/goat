package si.goat.mobile

import android.content.Intent
import android.os.Looper
import android.provider.Settings
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.shadows.ShadowLooper
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.persistence.HotShellColdStartCoordinator
import si.goat.mobile.core.persistence.HotShellDiskSnapshot
import si.goat.mobile.core.persistence.HotShellDiskSnapshotStore
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardsPolicy
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.designsystem.components.NoOpGoatHapticEngine
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

/**
 * Comprehensive verification suite for Android Beta .17 Lane AND-17C-A:
 * - B18-PERF-02: Cold-start L1 hot-shell disk snapshot (top 60 root cards + 30 machines, <= 256 KiB)
 *   read asynchronously BEFORE full `.so`/Keystore/SQLite live client hydration, seamless live swap,
 *   one-way latch, fail-closed cutover error surfacing, and background flush / cache clear.
 * - B18-PERF-06: 250ms cards flush debounce + unchanged-card redundant sort guard + urgent flushes.
 * - B18-PERF-09: Home/Hub-only `includeRemote = true`; Direct Peer Socket #2 passes `includeRemote = false`
 *   on both initial subscribe and reconnect replay.
 * - B18-UX-02: Real platform `ProvideGoatHaptics` wired at app root (`MainActivity`), honoring reduce-motion.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17BootPerfHapticsTest {

    @After
    fun resetReduceMotionSetting() {
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        Settings.Global.putFloat(app.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f)
        ShadowLooper.idleMainLooper()
    }

    private fun pairedHost(
        envId: String,
        label: String,
        isEnabled: Boolean = true,
    ): PersistedPairedHost = PersistedPairedHost(
        environmentId = envId,
        label = label,
        nodeId = "pen-node-$envId",
        remoteNoisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        deviceId = "dev-$envId",
        relays = listOf("wss://relay.example.test"),
        direct = emptyList(),
        routeKind = ConnectionRouteKind.PEN_RELAY,
        isEnabled = isEnabled,
    )

    private fun makeRuntime(
        hosts: List<PersistedPairedHost>,
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        clockMs: () -> Long = { 1_770_000_000_000L },
    ): LiveGoatCoreClientRuntime {
        val hostsById = hosts.associateBy { it.environmentId }
        val workspace = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected,
                activeEnvironmentName = hosts.firstOrNull()?.label,
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = hosts.mapIndexed { idx, h ->
                    HostConnectionSummary(
                        id = h.environmentId,
                        name = h.label,
                        routeKind = h.routeKind,
                        endpointSummary = "Relay",
                        isActive = idx == 0,
                        isOnline = false,
                    )
                },
            ),
        )
        return LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PairingState.Unbound("")),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { id -> hostsById[id] },
            allHostsProvider = { hosts },
            ioDispatcher = dispatcher,
            clockMs = clockMs,
        )
    }

    private fun sampleThread(
        id: String,
        envId: String = "env-hub",
        title: String = "Thread $id",
        updatedEpochMs: Long = 1_770_000_000_000L,
        isPinned: Boolean = false,
        needsAttention: Boolean = false,
        isRunning: Boolean = false,
        isArchived: Boolean = false,
        parentThreadId: String? = null,
        preview: String = "Preview $id",
    ): ThreadSummary = ThreadSummary(
        id = "$envId::$id",
        title = title,
        projectName = "goat2",
        environmentName = "Mac Studio",
        updatedRelativeLabel = "1m ago",
        unreadCount = if (needsAttention) 1 else 0,
        needsAttention = needsAttention,
        isRunning = isRunning,
        environmentId = envId,
        isPinned = isPinned,
        isArchived = isArchived,
        lastMessagePreview = preview,
        updatedEpochMs = updatedEpochMs,
        parentThreadId = parentThreadId,
        threadStatus = when {
            needsAttention -> ThreadListStatus.APPROVAL
            isRunning -> ThreadListStatus.WORKING
            else -> ThreadListStatus.READY
        },
    )

    // ---- B18-PERF-02: L1 Hot-Shell Cold-Start Snapshot ----

    @Test
    fun b18_perf02_hotShellSnapshotCapsTop200RootCardsPrioritizesCompactsAndHandlesCorruption() {
        val nowMs = 1_770_000_500_000L
        val hosts = (0 until 35).map { idx ->
            HostConnectionSummary(
                id = "env-$idx",
                name = "Machine $idx",
                routeKind = ConnectionRouteKind.PEN_RELAY,
                endpointSummary = "relay.example.test",
                isActive = idx == 33, // Near end so we verify active host is sorted first!
                isOnline = true,
                activeThreadCount = idx,
            )
        }
        val threads = buildList {
            // 210 ordinary root threads
            repeat(210) { i ->
                add(sampleThread(id = "idle-$i", updatedEpochMs = nowMs - (300 - i) * 1_000L))
            }
            // 1 pinned (old timestamp, still must rank #1)
            add(sampleThread(id = "pinned-old", updatedEpochMs = nowMs - 999_000L, isPinned = true))
            // 1 needsAttention (old timestamp, must rank #2)
            add(sampleThread(id = "needs-you", updatedEpochMs = nowMs - 888_000L, needsAttention = true))
            // 1 running (old timestamp, must rank #3)
            add(sampleThread(id = "working-now", updatedEpochMs = nowMs - 777_000L, isRunning = true))
            // 5 archived + 5 child sub-threads MUST be excluded from L1 root snapshot
            repeat(5) { i ->
                add(sampleThread(id = "archived-$i", updatedEpochMs = nowMs + 10_000L, isArchived = true))
                add(sampleThread(id = "child-$i", updatedEpochMs = nowMs + 20_000L, parentThreadId = "env-hub::idle-0"))
            }
        }
        val ws = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-33", "Machine 33", "Pen Relay"),
            activeEnvironmentName = "Machine 33",
            accountInitial = "G",
            needsYouCount = 4,
            bots = emptyList(),
            threads = threads,
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = hosts,
        )

        val snap = HotShellDiskSnapshot.fromWorkspace(ws, nowMs)
        assertNotNull(snap)
        assertEquals(HotShellDiskSnapshot.MAX_HOSTS, snap!!.hosts.size)
        assertEquals("Active host must be kept first within the 30-host cap", "env-33", snap.hosts.first().id)
        assertEquals(HotShellDiskSnapshot.MAX_CARDS, snap.cards.size)
        assertEquals("env-hub::pinned-old", snap.cards[0].id)
        assertEquals("env-hub::needs-you", snap.cards[1].id)
        assertEquals("env-hub::working-now", snap.cards[2].id)
        assertTrue(snap.cards.none { it.id.contains("archived-") })
        assertTrue(snap.cards.none { it.id.contains("child-") })

        // Compact under tight budget (2 KiB) must strictly satisfy byte limit.
        val (_, compactJson) = snap.compactedJson(maxBytes = 2048)
        assertTrue(
            "Compacted JSON must stay <= 2048 UTF-8 bytes",
            LiveGoatCoreClientCardsPolicy.utf8ByteLength(compactJson) <= 2048,
        )

        // Disk round-trip + corrupt / unknown schema resilience.
        val tempFile = File.createTempFile("goat-hot-shell-test-", ".json")
        try {
            val store = HotShellDiskSnapshotStore(tempFile) { nowMs }
            assertTrue(store.saveSync(snap))
            val reloaded = store.loadSync()
            assertNotNull(reloaded)
            assertEquals(HotShellDiskSnapshot.MAX_CARDS, reloaded!!.cards.size)
            assertEquals("Machine 33", reloaded.activeEnvironmentName)
            assertEquals(4, reloaded.needsYouCount)

            val coldWs = reloaded.toColdWorkspaceSnapshot(nowMs + 60_000L)
            assertNotNull(coldWs)
            assertFalse("Cold L1 snapshot must paint immediately (isLoading=false)", coldWs!!.isLoading)
            assertTrue(coldWs.connectionState is CoreConnectionState.Connecting)
            assertEquals(HotShellDiskSnapshot.MAX_CARDS, coldWs.threads.size)
            assertEquals(HotShellDiskSnapshot.MAX_HOSTS, coldWs.hosts.size)
            assertTrue("Cold hosts must not falsely report online before sockets connect", coldWs.hosts.none { it.isOnline })

            // Corrupt JSON returns null safely.
            tempFile.writeText("{not valid json")
            assertNull(store.loadSync())

            // Unsupported future schemaVersion returns null safely.
            tempFile.writeText("""{"schemaVersion":99,"savedAtMs":1,"hosts":[],"cards":[]}""")
            assertNull(store.loadSync())
        } finally {
            tempFile.delete()
        }
    }

    @Test
    fun b18_perf02_coldStartOverlayPaintsL1BeforeLiveClientOpensAndSwapsSeamlessly() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val nowMs = 1_770_000_000_000L
        val tempFile = File.createTempFile("goat-hot-shell-overlay-", ".json")
        try {
            // 1. Seed L1 snapshot on disk from a previous session.
            val diskStore = HotShellDiskSnapshotStore(tempFile) { nowMs }
            val previousWs = WorkspaceSnapshot(
                connectionState = CoreConnectionState.Connected("env-hub", "Mac Studio", "Pen Relay"),
                activeEnvironmentName = "Mac Studio",
                accountInitial = "G",
                needsYouCount = 2,
                bots = emptyList(),
                threads = listOf(
                    sampleThread(id = "cached-1", title = "Cached Thread 1", isPinned = true),
                    sampleThread(id = "cached-2", title = "Cached Thread 2"),
                ),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = listOf(
                    HostConnectionSummary("env-hub", "Mac Studio", ConnectionRouteKind.PEN_RELAY, "Relay", isActive = true, isOnline = true),
                ),
            )
            assertTrue(diskStore.saveFromWorkspaceSync(previousWs))

            // 2. Simulate real LiveGoatCoreClient cold launch:
            //    - Cutover starts Running (live client NOT opened yet)
            //    - LiveGoatCoreClient._workspace starts synchronously as Disconnected + 0 threads + 0 hosts
            val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Running)
            val liveClientOpens = AtomicInteger(0)
            val liveWorkspaceFlow = MutableStateFlow(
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
                    isLoading = false,
                ),
            )
            val fakeLiveClient = object : GoatCoreClient by PreviewGoatCoreClient() {
                override val workspace = liveWorkspaceFlow
                override suspend fun clearVolatileCache(): CoreActionResult = CoreActionResult.Accepted
            }

            val coordinator = HotShellColdStartCoordinator(diskStore, { nowMs }, saveDebounceMs = 50L)
            val gated = CutoverGatedGoatCoreClient(
                penChannel = PenChannel.RELEASE,
                cutoverState = cutoverState,
                underlyingProvider = {
                    liveClientOpens.incrementAndGet()
                    fakeLiveClient
                },
                scope = backgroundScope,
                ioDispatcher = dispatcher,
            )
            val overlay = HotShellOverlayGoatCoreClient(
                gated = gated,
                cutoverState = cutoverState,
                hotShellWorkspace = coordinator.hotShellWorkspace,
                scope = backgroundScope,
                dispatcher = dispatcher,
                onClearHotShell = { coordinator.clearAsync(backgroundScope, dispatcher) },
            )
            val collectedSnapshots = mutableListOf<WorkspaceSnapshot>()
            val collectorJob = backgroundScope.launch(dispatcher) {
                overlay.workspace.collect { collectedSnapshots.add(it) }
            }

            // Preload L1 snapshot asynchronously BEFORE cutover finishes / BEFORE live client opens!
            assertNotNull("diskStore.loadSync() must return saved snapshot before preloadAsync", diskStore.loadSync())
            coordinator.preloadAsync(backgroundScope, dispatcher)
            advanceUntilIdle()

            assertNotNull("Coordinator hotShellWorkspace must be populated after preloadAsync", coordinator.hotShellWorkspace.value)
            assertEquals("Coordinator hotShellWorkspace must have 2 cached threads", 2, coordinator.hotShellWorkspace.value!!.threads.size)
            assertEquals("Live client must NOT have opened yet while cutover is Running", 0, liveClientOpens.get())
            assertFalse("Cold-start workspace must not show blank loading spinner", overlay.workspace.value.isLoading)
            assertEquals(2, overlay.workspace.value.threads.size)
            assertEquals("Cached Thread 1", overlay.workspace.value.threads[0].title)
            assertEquals(1, overlay.workspace.value.hosts.size)
            assertTrue(
                "Reactive workspace collector must receive L1 hot-shell snapshot before live client opens",
                collectedSnapshots.any { !it.isLoading && it.threads.size == 2 },
            )

            // 3. Cutover lifts and LiveGoatCoreClient opens with its real initial Disconnected + empty threads/hosts state,
            //    then transitions to Connecting -> L1 threads MUST stay visible (zero blank flash) and disk MUST NOT be wiped!
            cutoverState.value = CutoverMigrationState.NoLegacyData
            coordinator.attachLiveClient(fakeLiveClient, backgroundScope, dispatcher)
            advanceTimeBy(100L)
            advanceUntilIdle()
            assertEquals("Live client opens after cutover lifts", 1, liveClientOpens.get())
            assertEquals(
                "P0 regression: initial LiveGoatCoreClient Disconnected + 0 threads must NOT blank L1 cached threads",
                2,
                overlay.workspace.value.threads.size,
            )
            // Even offline/airplane mode (hosts loaded, Disconnected + isOffline=true, 0 threads) + backgrounding
            // MUST preserve cached L1 cards on disk and in UI!
            liveWorkspaceFlow.value = liveWorkspaceFlow.value.copy(
                hosts = previousWs.hosts,
                isOffline = true,
            )
            advanceTimeBy(100L)
            coordinator.lifecycleParticipant.didEnterBackground()
            advanceUntilIdle()
            assertEquals(2, overlay.workspace.value.threads.size)
            assertTrue("Overlay must reflect honest offline indicator while preserving L1 threads", overlay.workspace.value.isOffline)
            assertEquals(
                "P0 regression: offline cold start + background flush must NEVER erase cached L1 cards on disk",
                2,
                diskStore.loadSync()?.cards?.size,
            )

            // Connecting transition also keeps L1 threads visible until live threads arrive.
            liveWorkspaceFlow.value = liveWorkspaceFlow.value.copy(
                connectionState = CoreConnectionState.Connecting("Mac Studio"),
                activeEnvironmentName = "Mac Studio",
                isOffline = false,
            )
            advanceUntilIdle()
            assertEquals(2, overlay.workspace.value.threads.size)

            // 4. Live client emits fresh authoritative threads -> seamless swap + one-way latch!
            val freshLiveWs = previousWs.copy(
                threads = listOf(sampleThread(id = "live-fresh", title = "Live Fresh Thread")),
                needsYouCount = 0,
            )
            liveWorkspaceFlow.value = freshLiveWs
            advanceTimeBy(100L)
            advanceUntilIdle()

            assertEquals(1, overlay.workspace.value.threads.size)
            assertEquals("Live Fresh Thread", overlay.workspace.value.threads.single().title)
            // Fresh live workspace was persisted back to disk for the next cold launch!
            val persistedNext = diskStore.loadSync()
            assertNotNull(persistedNext)
            assertEquals("Live Fresh Thread", persistedNext!!.cards.single().title)

            // Backgrounding when unchanged must NOT perform a redundant rewrite.
            val mtimeBeforeBg = tempFile.lastModified()
            tempFile.setLastModified(mtimeBeforeBg - 10_000L)
            val pinnedMtime = tempFile.lastModified()
            coordinator.lifecycleParticipant.didEnterBackground()
            advanceUntilIdle()
            assertEquals("Unchanged workspace must not rewrite L1 snapshot on didEnterBackground", pinnedMtime, tempFile.lastModified())

            // 5. clearVolatileCache removes L1 disk snapshot cleanly.
            overlay.clearVolatileCache()
            advanceUntilIdle()
            assertNull("clearVolatileCache must remove L1 disk snapshot", diskStore.loadSync())
            collectorJob.cancel()
        } finally {
            tempFile.delete()
        }
    }

    @Test
    fun b18_perf02_overlayFailsClosedOnCutoverFailureWithoutMaskingRetryUi() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val tempFile = File.createTempFile("goat-hot-shell-fail-", ".json")
        try {
            val diskStore = HotShellDiskSnapshotStore(tempFile) { 1_770_000_000_000L }
            diskStore.saveFromWorkspaceSync(
                WorkspaceSnapshot(
                    connectionState = CoreConnectionState.Connected("env-1", "Mac", "Relay"),
                    activeEnvironmentName = "Mac",
                    accountInitial = "G",
                    needsYouCount = 0,
                    bots = emptyList(),
                    threads = listOf(sampleThread(id = "t-1")),
                    inboxItems = emptyList(),
                    librarySections = emptyList(),
                    hosts = emptyList(),
                ),
            )
            val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Running)
            val coordinator = HotShellColdStartCoordinator(diskStore)
            val gated = CutoverGatedGoatCoreClient(
                penChannel = PenChannel.RELEASE,
                cutoverState = cutoverState,
                underlyingProvider = { error("Must not open on failed cutover") },
                scope = backgroundScope,
                ioDispatcher = dispatcher,
            )
            val overlay = HotShellOverlayGoatCoreClient(
                gated = gated,
                cutoverState = cutoverState,
                hotShellWorkspace = coordinator.hotShellWorkspace,
                scope = backgroundScope,
                dispatcher = dispatcher,
            )
            coordinator.preloadAsync(backgroundScope, dispatcher)
            advanceUntilIdle()
            assertEquals(1, overlay.workspace.value.threads.size)

            // Cutover fails -> overlay must yield to gated Unbound error immediately!
            cutoverState.value = CutoverMigrationState.Failed("CoreStartupInitFailed", retryable = true)
            advanceUntilIdle()
            assertTrue(overlay.workspace.value.connectionState is CoreConnectionState.Unbound)
            assertTrue(overlay.workspace.value.threads.isEmpty())

            // P1 regression: lazy fileProvider must not touch disk during construction.
            val fileProviderCalls = AtomicInteger(0)
            val lazyStore = HotShellDiskSnapshotStore(fileProvider = {
                fileProviderCalls.incrementAndGet()
                tempFile
            })
            val lazyCoord = HotShellColdStartCoordinator(lazyStore)
            assertEquals("Constructing store/coordinator must not invoke fileProvider on main thread", 0, fileProviderCalls.get())
            // P2 regression: clearAsync before preload finishes must prevent stale preload resurrection.
            lazyCoord.clearAsync(backgroundScope, dispatcher)
            lazyCoord.preloadAsync(backgroundScope, dispatcher)
            advanceUntilIdle()
            assertNull("clearAsync must prevent subsequent preloadAsync from resurrecting cleared snapshot", lazyCoord.hotShellWorkspace.value)
        } finally {
            tempFile.delete()
        }
    }

    // ---- B18-PERF-06: 250ms debounce & unchanged-card redundant sort guard ----

    @Test
    fun b18_perf06_defaultCardsDebounceIs250msAndAvoidsRedundantSortOnUnchangedCard() = runTest {
        assertEquals(
            "B18-PERF-06: DEFAULT_CARDS_PUBLISH_DEBOUNCE_MS must be 250L (matching RN/iOS) to eliminate 20.8 Hz sort storm",
            250L,
            LiveGoatCoreClientFrames.DEFAULT_CARDS_PUBLISH_DEBOUNCE_MS,
        )

        val nowMs = AtomicLong(1_770_000_000_000L)
        val ws = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Connected("env-1", "Mac Studio", "Pen Relay"),
                activeEnvironmentName = "Mac Studio",
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = emptyList(),
            ),
        )
        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = ws,
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            defaultThreadSnapshot = { id -> ThreadDetailSnapshot(id, id, "Mac Studio", "Claude", false, emptyList()) },
            isConnected = { true },
            clockMs = { nowMs.get() },
            coalesceScope = backgroundScope,
            coalesceYieldOnly = false,
        )

        val cardFrame = JSONObject()
            .put("type", "card_changed")
            .put(
                "card",
                JSONObject()
                    .put("id", "thr-1")
                    .put("title", "Steady thread")
                    .put("status", "idle")
                    .put("updatedAt", "2026-12-21T12:00:00Z"),
            )
            .toString()

        // Burst over 200ms must NOT publish early at 100ms or 200ms.
        frames.handleInboundFrame("env-1", "sock-1", cardFrame)
        advanceTimeBy(100L)
        runCurrent()
        assertEquals("Must not publish at 100ms under 250ms debounce", 0L, frames.publishCardsCount.get())

        val cardFrame2 = JSONObject()
            .put("type", "card_changed")
            .put(
                "card",
                JSONObject()
                    .put("id", "thr-2")
                    .put("title", "Second thread")
                    .put("status", "idle")
                    .put("updatedAt", "2026-12-21T12:00:01Z"),
            )
            .toString()
        frames.handleInboundFrame("env-1", "sock-1", cardFrame2)
        advanceTimeBy(100L)
        runCurrent()
        assertEquals("Must still not publish at 200ms under 250ms debounce", 0L, frames.publishCardsCount.get())

        advanceTimeBy(60L)
        runCurrent()
        assertEquals("Both updates within 250ms window must coalesce into 1 publish", 1L, frames.publishCardsCount.get())
        assertEquals(2, ws.value.threads.size)

        // Clock advances by 5 minutes, identical unchanged card frame arrives -> MUST NOT re-sort / republish!
        nowMs.addAndGet(300_000L)
        frames.handleInboundFrame("env-1", "sock-1", cardFrame)
        advanceTimeBy(300L)
        runCurrent()
        assertEquals(
            "Unchanged card payload must NOT trigger redundant full-fleet sort/publish even after clock advances",
            1L,
            frames.publishCardsCount.get(),
        )

        // Real change on the same card ID MUST publish cleanly.
        val mutatedCardFrame = JSONObject()
            .put("type", "card_changed")
            .put(
                "card",
                JSONObject()
                    .put("id", "thr-1")
                    .put("title", "Renamed thread")
                    .put("status", "idle")
                    .put("updatedAt", "2026-12-21T12:00:00Z"),
            )
            .toString()
        frames.handleInboundFrame("env-1", "sock-1", mutatedCardFrame)
        advanceTimeBy(260L)
        runCurrent()
        assertEquals(2L, frames.publishCardsCount.get())
        assertEquals("Renamed thread", ws.value.threads.first { it.id == "env-1::thr-1" }.title)

        // Urgent interactive markThreadVisitedLocally flushes immediately (0ms wait) and invalidates digest.
        frames.markThreadVisitedLocally("env-1::thr-1", nowMs.get())
        assertEquals(3L, frames.publishCardsCount.get())
    }

    // ---- B18-PERF-09: Direct Peer Socket #2 must pass includeRemote = false ----

    @Test
    fun b18_perf09_directPeerSocketPassesIncludeRemoteFalseOnInitialAndReplay() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val hub = pairedHost("env-hub", "Home Hub")
        val peer2 = pairedHost("env-peer-2", "Direct Peer 2")
        val peer3 = pairedHost("env-peer-3", "Peer 3")
        val bridge = FakeNativeClientBridge()
        val rt = makeRuntime(listOf(hub, peer2, peer3), bridge, dispatcher)
        rt.activeEnvironmentId = hub.environmentId
        /** A computer says hello first on every connection. The phone asks for cards after it. */
        fun connect(socket: LiveGoatCoreClientRuntime.AttachedSocket) {
            rt.onHostConnected(socket)
            rt.firstCards.noteHello(socket.environmentId, socket.socketId, JSONObject().put("hello", JSONObject()))
            rt.firstCards.afterHello(socket.environmentId)
        }

        // Socket #1 (Home Hub): includeRemote MUST be true
        val hubSocket = LiveGoatCoreClientRuntime.AttachedSocket(hub.environmentId, "sock-hub-1", 1L)
        rt.attachedSockets[hub.environmentId] = hubSocket
        connect(hubSocket)

        val hubCardsSub = bridge.sentSubscriptions.lastOrNull {
            it.environmentId == hub.environmentId && it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS
        }
        assertNotNull("Hub must send subscribe_cards", hubCardsSub)
        assertTrue(
            "Home Hub socket MUST pass includeRemote=true",
            JSONObject(hubCardsSub!!.paramsJson ?: "{}").optBoolean("includeRemote", false),
        )

        // Socket #2 (Direct Peer): includeRemote MUST be false
        val peerSocket = LiveGoatCoreClientRuntime.AttachedSocket(peer2.environmentId, "sock-peer-1", 1L)
        rt.attachedSockets[peer2.environmentId] = peerSocket
        connect(peerSocket)

        val peerCardsSub = bridge.sentSubscriptions.lastOrNull {
            it.environmentId == peer2.environmentId && it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS
        }
        assertNotNull("Direct peer socket must send subscribe_cards", peerCardsSub)
        assertFalse(
            "B18-PERF-09: Direct Peer Socket #2 MUST pass includeRemote=false to prevent 2x card flood",
            JSONObject(peerCardsSub!!.paramsJson ?: "{}").optBoolean("includeRemote", true),
        )

        // Simulate reconnect replay on Direct Peer #2 even if prior persisted params had includeRemote=true
        rt.rpcCoordinator.registerSubscription(
            scopeId = "ws:cards:${peer2.environmentId}",
            environmentId = peer2.environmentId,
            socketId = peerSocket.socketId,
            topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS,
            paramsJson = JSONObject().put("includeRemote", true).toString(),
            cursor = null,
        )
        rt.handleTerminalSocketClose(peer2.environmentId, peerSocket.socketId, 1L, 1006, null)
        bridge.sentSubscriptions.clear()

        val peerSocket2 = LiveGoatCoreClientRuntime.AttachedSocket(peer2.environmentId, "sock-peer-2", 2L)
        rt.attachedSockets[peer2.environmentId] = peerSocket2
        connect(peerSocket2)

        val replayedPeerSub = bridge.sentSubscriptions.lastOrNull {
            it.environmentId == peer2.environmentId && it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS
        }
        assertNotNull("Reconnected peer must replay subscribe_cards", replayedPeerSub)
        assertFalse(
            "B18-PERF-09: Replayed subscribe_cards on Direct Peer Socket #2 MUST enforce includeRemote=false",
            JSONObject(replayedPeerSub!!.paramsJson ?: "{}").optBoolean("includeRemote", true),
        )

        // P1 regression 1: Switching activeEnvironmentId to Direct Peer #2 while Hub #1 stays connected
        // MUST keep Peer #2 on includeRemote=false (never 2x remote card flood!).
        rt.activeEnvironmentId = peer2.environmentId
        bridge.sentSubscriptions.clear()
        rt.handleTerminalSocketClose(peer2.environmentId, peerSocket2.socketId, 2L, 1006, null)
        val peerSocket3 = LiveGoatCoreClientRuntime.AttachedSocket(peer2.environmentId, "sock-peer-3", 3L)
        rt.attachedSockets[peer2.environmentId] = peerSocket3
        connect(peerSocket3)
        val peerSubAfterSwitch = bridge.sentSubscriptions.lastOrNull {
            it.environmentId == peer2.environmentId && it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS
        }
        assertNotNull(peerSubAfterSwitch)
        assertFalse(
            "P1 regression: Peer #2 MUST stay includeRemote=false while Hub #1 still holds the connected remote slot",
            JSONObject(peerSubAfterSwitch!!.paramsJson ?: "{}").optBoolean("includeRemote", true),
        )

        // P1 regression 2: If Hub #1 drops and reconnects while activeEnvironmentId=peer2 (which holds includeRemote=false),
        // Hub #1 MUST reclaim includeRemote=true so the relayed fleet never goes dark!
        rt.handleTerminalSocketClose(hub.environmentId, hubSocket.socketId, 1L, 1006, null)
        bridge.sentSubscriptions.clear()
        val hubSocket2 = LiveGoatCoreClientRuntime.AttachedSocket(hub.environmentId, "sock-hub-2", 2L)
        rt.attachedSockets[hub.environmentId] = hubSocket2
        connect(hubSocket2)
        val hubSubReclaimed = bridge.sentSubscriptions.lastOrNull {
            it.environmentId == hub.environmentId && it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS
        }
        assertNotNull(hubSubReclaimed)
        assertTrue(
            "P1 regression: Hub #1 reconnecting when Peer #2 has includeRemote=false MUST reclaim includeRemote=true",
            JSONObject(hubSubReclaimed!!.paramsJson ?: "{}").optBoolean("includeRemote", false),
        )

        // P1 regression 3: Disabled active host MUST NOT starve enabled hosts!
        val disabledFirst = pairedHost("env-disabled", "Disabled", isEnabled = false)
        val rtDisabled = makeRuntime(listOf(disabledFirst, peer2, peer3), FakeNativeClientBridge(), dispatcher)
        rtDisabled.activeEnvironmentId = disabledFirst.environmentId
        assertFalse(LiveGoatCoreClientRuntimeSocketLifecycle.shouldIncludeRemoteForSocket(rtDisabled, disabledFirst.environmentId))
        assertTrue(LiveGoatCoreClientRuntimeSocketLifecycle.shouldIncludeRemoteForSocket(rtDisabled, peer2.environmentId))
        assertFalse(LiveGoatCoreClientRuntimeSocketLifecycle.shouldIncludeRemoteForSocket(rtDisabled, peer3.environmentId))
    }

    // ---- B18-UX-02: Root ProvideGoatHaptics wired in MainActivity ----

    @Test
    fun b18_ux02_mainActivityProvidesLivePlatformGoatHapticsEngineAtAppRoot() {
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        Settings.Global.putFloat(app.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f)

        val controller = Robolectric.buildActivity(MainActivity::class.java, Intent(app, MainActivity::class.java)).setup()
        try {
            ShadowLooper.idleMainLooper()
            val engine = controller.get().activeRootHapticEngine
            assertNotNull("MainActivity root Compose tree must provide LocalGoatHaptics via ProvideGoatHaptics", engine)
            assertFalse(
                "B18-UX-02: Root LocalGoatHaptics must NOT fall back to NoOpGoatHapticEngine",
                engine is NoOpGoatHapticEngine,
            )
            assertFalse("Default root haptic policy must not be muted", engine!!.policy.isMuted)
            assertFalse("Default root haptic policy must not suppress cues when reduce-motion is off", engine.policy.reduceMotionEnabled)
        } finally {
            controller.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }

        // Verify system reduce-motion (ANIMATOR_DURATION_SCALE = 0f) propagates into root haptic policy.
        Settings.Global.putFloat(app.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 0f)
        val rmController = Robolectric.buildActivity(MainActivity::class.java, Intent(app, MainActivity::class.java)).setup()
        try {
            ShadowLooper.idleMainLooper()
            val rmEngine = rmController.get().activeRootHapticEngine
            assertNotNull(rmEngine)
            assertFalse(rmEngine is NoOpGoatHapticEngine)
            assertTrue(
                "Root haptic engine must honor system reduce-motion (ANIMATOR_DURATION_SCALE=0)",
                rmEngine!!.policy.reduceMotionEnabled,
            )
        } finally {
            rmController.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }
    }
}
