package si.goat.mobile

import android.content.ComponentCallbacks2
import android.content.Context
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.FfiBoundaryMetricsSnapshot
import si.goat.mobile.core.ffi.NativeActivityItemRecord
import si.goat.mobile.core.ffi.NativeChangeBatch
import si.goat.mobile.core.ffi.NativeClientBridge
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
import si.goat.mobile.core.ffi.RustShellCacheBackend
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFINativeClientConfig
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import si.goat.mobile.core.storage.CatalogMetadataReadException
import si.goat.mobile.core.storage.SQLiteCatalogMetadataProvider
import si.goat.mobile.app.GoatAndroidLifecycleDriver
import si.goat.mobile.app.GoatLifecycleParticipant
import si.goat.mobile.app.ProcessAppState
import java.io.File
import java.util.UUID
import java.util.concurrent.Executor

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WaveWireAndroid1Test {

    // -------------------------------------------------------------------------
    // RS-1: Hot Shell Summary & Legacy Import (`conversationsDbPath`)
    // -------------------------------------------------------------------------

    @Test
    fun shellSummaryDelegatesToRustShellCardsSummaryAndPerEnvCounts() {
        val fakeShell = FakeShellCacheHandle(
            perEnvCounts = mapOf(
                "env-mac" to FakeShellCardCounts(
                    total = 7uL,
                    ownedTotal = 5uL,
                    unreadTotal = 2uL,
                    byEnvironment = listOf(FakeShellCardBucketCount("env-mac", 7uL, 2uL)),
                    byStatus = listOf(
                        FakeShellCardBucketCount("running", 2uL, 0uL),
                        FakeShellCardBucketCount("needs_you", 1uL, 1uL),
                        FakeShellCardBucketCount("archived", 3uL, 0uL),
                    ),
                    byKind = emptyList(),
                ),
                "env-linux" to FakeShellCardCounts(
                    total = 4uL,
                    ownedTotal = 4uL,
                    unreadTotal = 1uL,
                    byEnvironment = listOf(FakeShellCardBucketCount("env-linux", 4uL, 1uL)),
                    byStatus = listOf(
                        FakeShellCardBucketCount("waiting", 1uL, 1uL),
                        FakeShellCardBucketCount("archived", 1uL, 0uL),
                    ),
                    byKind = emptyList(),
                ),
            ),
        )
        val fakeHandle = FakeNativeClientHandle(
            shellCacheObj = fakeShell,
            globalCounts = FakeShellCardCounts(
                total = 11uL,
                ownedTotal = 9uL,
                unreadTotal = 3uL,
                byEnvironment = listOf(
                    FakeShellCardBucketCount("env-mac", 7uL, 2uL),
                    FakeShellCardBucketCount("env-linux", 4uL, 1uL),
                ),
                byStatus = listOf(
                    FakeShellCardBucketCount("running", 2uL, 0uL),
                    FakeShellCardBucketCount("needs_you", 1uL, 1uL),
                    FakeShellCardBucketCount("waiting", 1uL, 1uL),
                    FakeShellCardBucketCount("archived", 4uL, 0uL),
                ),
                byKind = emptyList(),
            ),
        )
        val bridge = UniFFINativeClientBridge.createForTest(
            session = fakeHandle,
        )

        val summary = bridge.shellSummary()

        assertNotNull(summary)
        assertEquals(1, fakeHandle.shellCardsSummaryCalls)
        assertEquals(2, fakeShell.cardsCountsCalls)
        assertEquals(11L, summary!!.totalCards)
        assertEquals(9L, summary.ownedCards)
        assertEquals(3L, summary.unreadTotal)
        assertEquals(4L, summary.archivedCards)
        assertEquals(2L, summary.totalRunning)
        assertEquals(2L, summary.totalNeedsYou)
        assertEquals(
            ThreadsShellMachineCounts(
                machineId = "env-mac",
                totalCards = 7,
                archivedCards = 3,
                runningCards = 2,
                needsYouCards = 1,
            ),
            summary.machines["env-mac"],
        )
        assertEquals(
            ThreadsShellMachineCounts(
                machineId = "env-linux",
                totalCards = 4,
                archivedCards = 1,
                runningCards = 0,
                needsYouCards = 1,
            ),
            summary.machines["env-linux"],
        )
    }

    @Test
    fun shellSummaryReusesGlobalStatusForSingleEnvAndReturnsNullOnErrors() {
        // Single-environment fast path avoids a redundant per-env cardsCounts query.
        val singleShell = FakeShellCacheHandle()
        val singleHandle = FakeNativeClientHandle(
            shellCacheObj = singleShell,
            globalCounts = FakeShellCardCounts(
                total = 5uL,
                ownedTotal = 5uL,
                unreadTotal = 2uL,
                byEnvironment = listOf(FakeShellCardBucketCount("env-only", 5uL, 2uL)),
                byStatus = listOf(
                    FakeShellCardBucketCount("running", 1uL, 0uL),
                    FakeShellCardBucketCount("needs_approval", 2uL, 2uL),
                    FakeShellCardBucketCount("archived", 1uL, 0uL),
                ),
                byKind = emptyList(),
            ),
        )
        val singleSummary = UniFFINativeClientBridge.createForTest(
            session = singleHandle,
        ).shellSummary()
        assertNotNull(singleSummary)
        assertEquals(0, singleShell.cardsCountsCalls)
        assertEquals(
            ThreadsShellMachineCounts("env-only", totalCards = 5, archivedCards = 1, runningCards = 1, needsYouCards = 2),
            singleSummary!!.machines["env-only"],
        )

        // Global shellCardsSummary failure must return null (never fabricated all-zero counts).
        val failingGlobal = FakeNativeClientHandle(throwOnShellSummary = true)
        assertNull(
            UniFFINativeClientBridge.createForTest(
                session = failingGlobal,
            ).shellSummary(),
        )

        // Mid-loop per-env cardsCounts failure must also return null (never partial zeroed machines).
        val failingPerEnvShell = FakeShellCacheHandle(throwOnCardsCounts = true)
        val multiEnvHandle = FakeNativeClientHandle(
            shellCacheObj = failingPerEnvShell,
            globalCounts = FakeShellCardCounts(
                total = 9uL,
                ownedTotal = 9uL,
                unreadTotal = 1uL,
                byEnvironment = listOf(
                    FakeShellCardBucketCount("env-a", 4uL, 1uL),
                    FakeShellCardBucketCount("env-b", 5uL, 0uL),
                ),
                byStatus = listOf(FakeShellCardBucketCount("running", 3uL, 0uL)),
                byKind = emptyList(),
            ),
        )
        assertNull(
            UniFFINativeClientBridge.createForTest(
                session = multiEnvHandle,
            ).shellSummary(),
        )
    }

    @Test
    fun activeMarkdownSnapshotForThreadDelegatesDirectlyToRustHandle() {
        val fakeHandle = FakeNativeClientHandle(
            scopedMarkdownByKey = mapOf(
                ("env-1" to "thr-9") to FakeMarkdownSnapshot(
                    finished = false,
                    committedBlocks = listOf(
                        FakeMarkdownBlock(
                            nodes = listOf(FakeMarkdownNode(FakeMarkdownNodeKind(text = FakeRichText("Streaming reply")))),
                        ),
                    ),
                    tailBlocks = emptyList(),
                ),
            ),
        )
        val bridge = UniFFINativeClientBridge.createForTest(session = fakeHandle)

        assertEquals("Streaming reply", bridge.activeMarkdownSnapshotForThread("env-1", "thr-9"))
        assertNull(bridge.activeMarkdownSnapshotForThread("env-1", "thr-other"))
    }

    @Test
    fun cutoverLegacyImportPassesConversationsDbPathAndDelegatesReadToRustShellCache() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val tempRoot = File(context.cacheDir, "wave-wire-1-${UUID.randomUUID()}").apply { mkdirs() }
        try {
            val cacheDir = File(tempRoot, "goat-conversation-cache").apply { mkdirs() }
            val sqliteDir = File(tempRoot, "SQLite").apply { mkdirs() }
            val outboxDir = File(tempRoot, "thread-outbox").apply { mkdirs() }
            val convFile = File(cacheDir, "conversations.sqlite").apply { writeText("stub-conv") }
            val hotShellFile = File(sqliteDir, "goat-hot-shell.db").apply { writeText("stub-hot") }
            val clientFile = File(sqliteDir, "goat-client.db").apply { writeText("stub-client") }

            val fakeShell = FakeShellCacheHandle(
                initialPhase = null,
                kvByNamespaceKey = mapOf(
                    ("catalog" to SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY) to
                        """{"schemaVersion":2,"metadataDocumentRaw":"{\"schemaVersion\":1}","credentialIds":[],"remoteDpopEnvironmentIds":[],"lastSeenByEnvironmentId":{}}""",
                ),
            )
            val provider = SQLiteCatalogMetadataProvider(
                conversationsDbFile = convFile,
                shellStoreDbFile = File(cacheDir, "shell-store.sqlite"),
                legacyHotShellDbFile = hotShellFile,
                rustShellCacheHandle = fakeShell,
                nowMs = { 1_770_000_000_000L },
            )

            val descriptor = provider.legacyImportDescriptor()
            assertEquals(convFile.absolutePath, descriptor.conversationsDbPath)
            assertEquals(hotShellFile.absolutePath, descriptor.hotShellDbPath)
            assertEquals(clientFile.absolutePath, descriptor.clientDbPath)
            assertEquals(outboxDir.absolutePath, descriptor.threadOutboxDir)

            val envelope = provider.readCatalogMetadataEnvelopeJson()
            assertNotNull(envelope)
            assertEquals(1, fakeShell.legacyImportRunCalls.size)
            val ranSources = fakeShell.legacyImportRunCalls.single()
            assertEquals(convFile.absolutePath, ranSources.conversationsDbPath)
            assertEquals(hotShellFile.absolutePath, ranSources.hotShellDbPath)
            assertEquals(clientFile.absolutePath, ranSources.clientDbPath)
            assertEquals(outboxDir.absolutePath, ranSources.threadOutboxDir)

            // Second read sees COMPLETE phase and must NOT re-run legacyImportRun.
            assertEquals(envelope, provider.readCatalogMetadataEnvelopeJson())
            assertEquals(1, fakeShell.legacyImportRunCalls.size)
        } finally {
            tempRoot.deleteRecursively()
        }
    }

    @Test
    fun bridgeRunLegacyShellImportIfNeededUsesShellCacheAndPassesConversationsDbPath() {
        val fakeShell = FakeShellCacheHandle(initialPhase = null)
        val fakeHandle = FakeNativeClientHandle(shellCacheObj = fakeShell)
        val bridge = UniFFINativeClientBridge.createForTest(session = fakeHandle)
        val descriptor = SQLiteCatalogMetadataProvider.LegacyImportDescriptor(
            hotShellDbPath = "/data/SQLite/goat-hot-shell.db",
            clientDbPath = "/data/SQLite/goat-client.db",
            conversationsDbPath = "/data/no_backup/goat-conversation-cache/conversations.sqlite",
            threadOutboxDir = "/data/thread-outbox",
        )

        val completed = bridge.runLegacyShellImportIfNeeded(
            sources = descriptor,
            nowMs = 1_770_000_000_000L,
        )
        assertTrue(completed)
        assertEquals(1, fakeShell.legacyImportRunCalls.size)
        assertEquals(
            "/data/no_backup/goat-conversation-cache/conversations.sqlite",
            fakeShell.legacyImportRunCalls.single().conversationsDbPath,
        )
        // Fresh generation fetched for status and again for run.
        assertEquals(2, fakeShell.generationCalls)

        // Transient error in bridge helper returns false so caller can retry on foreground.
        val failingShell = FakeShellCacheHandle(initialPhase = null, throwOnLegacyImportRun = true)
        val failingBridge = UniFFINativeClientBridge.createForTest(
            session = FakeNativeClientHandle(shellCacheObj = failingShell),
        )
        assertFalse(failingBridge.runLegacyShellImportIfNeeded(descriptor, nowMs = 1_770_000_000_000L))
    }

    @Test
    fun cutoverRustLegacyImportFailsClosedAndTreatsImportedPendingCleanupAsComplete() {
        // IMPORTED_PENDING_CLEANUP is already complete -> must not re-run legacyImportRun.
        val pendingCleanupShell = FakeShellCacheHandle(
            initialPhase = FakeMigrationPhase.IMPORTED_PENDING_CLEANUP,
            kvByNamespaceKey = mapOf(
                ("catalog" to SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY) to """{"schemaVersion":2}""",
            ),
        )
        val readyProvider = SQLiteCatalogMetadataProvider(
            rustShellCacheHandle = pendingCleanupShell,
            nowMs = { 1_770_000_000_000L },
        )
        assertEquals("""{"schemaVersion":2}""", readyProvider.readCatalogMetadataEnvelopeJson())
        assertTrue(pendingCleanupShell.legacyImportRunCalls.isEmpty())

        // Incomplete phase (IMPORTING) must fail closed with CatalogMetadataReadException.
        val incompleteShell = FakeShellCacheHandle(
            initialPhase = null,
            resultPhaseAfterRun = FakeMigrationPhase.IMPORTING,
        )
        var threwIncomplete = false
        try {
            SQLiteCatalogMetadataProvider(
                rustShellCacheHandle = incompleteShell,
            ).readCatalogMetadataEnvelopeJson()
        } catch (_: CatalogMetadataReadException) {
            threwIncomplete = true
        }
        assertTrue("Incomplete legacyImportRun phase must fail closed", threwIncomplete)

        // Throwing legacyImportRun or kvGet must fail closed with CatalogMetadataReadException.
        val throwingRunShell = FakeShellCacheHandle(initialPhase = null, throwOnLegacyImportRun = true)
        var threwOnRun = false
        try {
            SQLiteCatalogMetadataProvider(
                rustShellCacheHandle = throwingRunShell,
            ).readCatalogMetadataEnvelopeJson()
        } catch (_: CatalogMetadataReadException) {
            threwOnRun = true
        }
        assertTrue("Throwing legacyImportRun must fail closed", threwOnRun)

        val throwingKvShell = FakeShellCacheHandle(
            initialPhase = FakeMigrationPhase.COMPLETE,
            throwOnKvGet = true,
        )
        var threwOnKv = false
        try {
            SQLiteCatalogMetadataProvider(
                rustShellCacheHandle = throwingKvShell,
            ).readCatalogMetadataEnvelopeJson()
        } catch (_: CatalogMetadataReadException) {
            threwOnKv = true
        }
        assertTrue("Throwing kvGet must fail closed", threwOnKv)
    }

    // -------------------------------------------------------------------------
    // RS-3: Direct Hints Path, Rust Default 64-Socket Cap, Internal Accessors
    // -------------------------------------------------------------------------

    @Test
    fun rs3InheritsRust64SocketCapPassesDirectHintsPathAndExposesInternalAccessors() {
        val defaultPath = UniFFINativeClientBridge.defaultDirectHintsPath(
            conversationsDbPath = "/data/user/0/si.goat.mobile/no_backup/goat-conversation-cache/conversations.sqlite",
            shellStorePath = "/data/user/0/si.goat.mobile/no_backup/goat-conversation-cache/shell-store.sqlite",
        )
        assertEquals(
            "/data/user/0/si.goat.mobile/no_backup/goat-conversation-cache/pen-direct-hints.json",
            defaultPath,
        )

        assertEquals(64, UniFFINativeClientConfig.resolveEffectiveSocketCap(16))
        assertEquals(64, UniFFINativeClientConfig.resolveEffectiveSocketCap(64))
        assertEquals(128, UniFFINativeClientConfig.resolveEffectiveSocketCap(128))

        // Internal accessors for Wave-Wire-Android-2/3.
        val fakeConvo = Any()
        val fakeShell = FakeShellCacheHandle()
        val fakePen = Any()
        val fakeHandle = FakeNativeClientHandle(
            conversationCacheObj = fakeConvo,
            shellCacheObj = fakeShell,
            penTransportObj = fakePen,
        )
        val bridge = UniFFINativeClientBridge.createForTest(
            session = fakeHandle,
            directHintsPath = "/cache/pen-direct-hints.json",
        )
        assertSame(fakeConvo, bridge.conversationCache)
        assertSame(fakeShell, bridge.shellCache)
        assertSame(fakePen, bridge.penTransport)
        assertEquals("/cache/pen-direct-hints.json", bridge.directHintsPath)
    }

    // -------------------------------------------------------------------------
    // RS-5: ProcessLifecycleOwner -> Rust NativeClientHandle quiesce/resume/trim
    // -------------------------------------------------------------------------

    @Test
    fun lifecycleDriverRoutesStopStartPauseAndTrimExclusivelyThroughRustBridge() {
        var now = 1_000L
        val owner = FakeLifecycleOwner()
        val driver = GoatAndroidLifecycleDriver(
            executor = Executor { it.run() },
            clockMs = { now },
        )
        val context = ApplicationProvider.getApplicationContext<Context>()
        driver.attach(context, owner)

        val bridge = RecordingLifecycleBridge()
        // Process begins BACKGROUND -> binding catches up with quiesceAndClose.
        assertTrue(driver.bindNativeClientBridge(bridge))
        assertEquals(listOf("quiesceAndClose:20@1000"), bridge.events)
        assertEquals(ProcessAppState.BACKGROUND, driver.currentState)

        bridge.events.clear()
        now = 2_000L
        owner.handleEvent(Lifecycle.Event.ON_START)
        now = 2_500L
        owner.handleEvent(Lifecycle.Event.ON_RESUME)
        assertEquals(listOf("resumeWrites@2000", "resumeWrites@2500"), bridge.events)
        assertEquals(ProcessAppState.ACTIVE, driver.currentState)

        // Split-Screen / DeX ON_PAUSE -> willResignActive ONLY, never quiesceAndClose.
        bridge.events.clear()
        now = 3_000L
        owner.handleEvent(Lifecycle.Event.ON_PAUSE)
        assertEquals(listOf("willResignActive@3000"), bridge.events)
        assertEquals(ProcessAppState.INACTIVE, driver.currentState)

        // True background ON_STOP -> quiesceAndClose.
        bridge.events.clear()
        now = 4_000L
        owner.handleEvent(Lifecycle.Event.ON_STOP)
        assertEquals(listOf("quiesceAndClose:20@4000"), bridge.events)
        assertEquals(ProcessAppState.BACKGROUND, driver.currentState)

        // Memory trim routing through Rust trimMemory.
        bridge.events.clear()
        driver.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN)
        driver.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW)
        driver.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL)
        driver.onLowMemory()
        assertEquals(
            listOf(
                "trimMemory:keepActive=true",
                "trimMemory:keepActive=true",
                "trimMemory:keepActive=false",
                "trimMemory:keepActive=false",
            ),
            bridge.events,
        )

        driver.detach()
    }

    @Test
    fun lifecycleDriverDropsStaleBackgroundCatchUpAndUnboundBridgeDispatches() {
        val pending = ArrayDeque<Runnable>()
        val driver = GoatAndroidLifecycleDriver(
            executor = Executor { pending.addLast(it) },
            clockMs = { 5_000L },
        )
        val bridge = RecordingLifecycleBridge()
        val owner = FakeLifecycleOwner()

        // Bind while BACKGROUND, then enter foreground before executor drains.
        assertTrue(driver.bindNativeClientBridge(bridge))
        driver.onStart(owner)
        driver.onResume(owner)
        while (pending.isNotEmpty()) pending.removeFirst().run()

        assertFalse(
            "Stale background catch-up must never quiesce foreground bridge: ${bridge.events}",
            bridge.events.any { it.startsWith("quiesceAndClose") },
        )
        assertEquals("resumeWrites@5000", bridge.events.lastOrNull())

        // Unbind before queued stop drains -> old bridge receives nothing.
        bridge.events.clear()
        driver.onStop(owner)
        assertTrue(driver.bindNativeClientBridge(null))
        while (pending.isNotEmpty()) pending.removeFirst().run()
        assertTrue(bridge.events.isEmpty())

        // Token dedup: bind(A) -> bind(null) -> bind(A) while BACKGROUND must emit only ONE catch-up.
        bridge.events.clear()
        assertTrue(driver.bindNativeClientBridge(bridge))
        assertTrue(driver.bindNativeClientBridge(null))
        assertTrue(driver.bindNativeClientBridge(bridge))
        while (pending.isNotEmpty()) pending.removeFirst().run()
        assertEquals(listOf("quiesceAndClose:20@5000"), bridge.events)

        // Stray onPause while already BACKGROUND must be skipped (never revert to willResignActive).
        bridge.events.clear()
        driver.onPause(owner)
        while (pending.isNotEmpty()) pending.removeFirst().run()
        assertTrue(bridge.events.isEmpty())

        // onStop superseded by onStart/onResume before drain must never quiesce the active bridge.
        driver.onStart(owner)
        driver.onResume(owner)
        while (pending.isNotEmpty()) pending.removeFirst().run()
        bridge.events.clear()
        driver.onStop(owner)
        driver.onStart(owner)
        driver.onResume(owner)
        while (pending.isNotEmpty()) pending.removeFirst().run()
        assertFalse(
            "Superseded onStop must never fire quiesceAndClose: ${bridge.events}",
            bridge.events.any { it.startsWith("quiesceAndClose") },
        )
        assertEquals("resumeWrites@5000", bridge.events.lastOrNull())
    }

    @Test
    fun lifecycleDriverUsesResumeBridgeFirstAndBackgroundParticipantsFirstOrder() {
        val log = mutableListOf<String>()
        val owner = FakeLifecycleOwner()
        val driver = GoatAndroidLifecycleDriver(
            executor = Executor { it.run() },
            clockMs = { 7_000L },
        )
        val bridge = RecordingLifecycleBridge(sink = log)
        val participant = object : GoatLifecycleParticipant {
            override fun willResignActive() { log += "participant.willResignActive" }
            override fun didEnterBackground() { log += "participant.didEnterBackground" }
            override fun willEnterForeground() { log += "participant.willEnterForeground" }
            override fun didBecomeActive() { log += "participant.didBecomeActive" }
        }
        driver.bindNativeClientBridge(bridge)
        driver.registerLifecycleParticipant(participant)
        log.clear()

        // Foreground resume: Rust bridge resumes writes BEFORE participants wake up.
        driver.onStart(owner)
        assertEquals(listOf("resumeWrites@7000", "participant.willEnterForeground"), log)

        log.clear()
        driver.onResume(owner)
        assertEquals(listOf("resumeWrites@7000", "participant.didBecomeActive"), log)

        // Background stop: participants flush BEFORE Rust bridge quiesces/closes SQLite.
        log.clear()
        driver.onStop(owner)
        assertEquals(listOf("participant.didEnterBackground", "quiesceAndClose:20@7000"), log)
    }

    @Test
    fun bridgeRoutesDeadlineZeroQuiesceToBackgroundTimeExpiringAndDidEnterBackground() {
        val fakeHandle = FakeNativeClientHandle()
        val bridge = UniFFINativeClientBridge.createForTest(session = fakeHandle)

        val immediate = bridge.quiesceAndClose(deadlineMs = 0L, nowMs = 9_000L)
        assertTrue(immediate.safeToSuspend)
        assertEquals(listOf(9_000uL), fakeHandle.backgroundTimeExpiringCalls)
        assertTrue(fakeHandle.quiesceAndCloseCalls.isEmpty())

        val graceful = bridge.quiesceAndClose(deadlineMs = 20L, nowMs = 9_500L)
        assertTrue(graceful.safeToSuspend)
        assertEquals(listOf(20uL to 9_500uL), fakeHandle.quiesceAndCloseCalls)

        val bg = bridge.didEnterBackground(nowMs = 9_900L)
        assertTrue(bg.safeToSuspend)
        assertEquals(listOf(9_900uL), fakeHandle.didEnterBackgroundCalls)
    }

    // -------------------------------------------------------------------------
    // Test Doubles
    // -------------------------------------------------------------------------

    private class FakeLifecycleOwner : LifecycleOwner {
        private val registry = LifecycleRegistry(this)
        override val lifecycle: Lifecycle get() = registry
        fun handleEvent(event: Lifecycle.Event) {
            registry.handleLifecycleEvent(event)
        }
    }

    private class RecordingLifecycleBridge(
        private val delegate: FakeNativeClientBridge = FakeNativeClientBridge(),
        private val sink: MutableList<String>? = null,
    ) : NativeClientBridge by delegate {
        val events = sink ?: mutableListOf()

        override fun willResignActive(nowMs: Long): NativeLifecycleReport {
            events += "willResignActive@$nowMs"
            return NativeLifecycleReport(1L)
        }

        override fun quiesceAndClose(deadlineMs: Long, nowMs: Long): NativeQuiesceReport {
            events += "quiesceAndClose:$deadlineMs@$nowMs"
            return NativeQuiesceReport(0, 0, true)
        }

        override fun resumeWrites(nowMs: Long): NativeLifecycleReport {
            events += "resumeWrites@$nowMs"
            return NativeLifecycleReport(2L)
        }

        override fun trimMemory(keepActiveSurface: Boolean): NativeTrimReport {
            events += "trimMemory:keepActive=$keepActiveSurface"
            return NativeTrimReport(0L, 0, 0, true)
        }
    }

    data class FakeShellCardBucketCount(
        val key: String,
        val count: ULong,
        val unreadTotal: ULong,
    )

    data class FakeShellCardCounts(
        val total: ULong,
        val ownedTotal: ULong,
        val unreadTotal: ULong,
        val byEnvironment: List<FakeShellCardBucketCount>,
        val byStatus: List<FakeShellCardBucketCount>,
        val byKind: List<FakeShellCardBucketCount>,
    )

    data class FakeRichText(val text: String)
    data class FakeMarkdownNodeKind(val text: FakeRichText?)
    data class FakeMarkdownNode(val kind: FakeMarkdownNodeKind)
    data class FakeMarkdownBlock(val nodes: List<FakeMarkdownNode>)
    data class FakeMarkdownSnapshot(
        val finished: Boolean,
        val committedBlocks: List<FakeMarkdownBlock>,
        val tailBlocks: List<FakeMarkdownBlock>,
    )

    enum class FakeMigrationPhase {
        IMPORTING,
        IMPORTED_PENDING_CLEANUP,
        COMPLETE,
    }

    class FakeShellCacheHandle(
        private var currentPhase: FakeMigrationPhase? = FakeMigrationPhase.COMPLETE,
        private val perEnvCounts: Map<String, FakeShellCardCounts> = emptyMap(),
        private val kvByNamespaceKey: Map<Pair<String, String>, String> = emptyMap(),
        private val resultPhaseAfterRun: FakeMigrationPhase? = FakeMigrationPhase.COMPLETE,
        private val throwOnCardsCounts: Boolean = false,
        private val throwOnLegacyImportRun: Boolean = false,
        private val throwOnKvGet: Boolean = false,
    ) : RustShellCacheBackend {
        constructor(
            initialPhase: FakeMigrationPhase?,
            kvByNamespaceKey: Map<Pair<String, String>, String> = emptyMap(),
            resultPhaseAfterRun: FakeMigrationPhase? = FakeMigrationPhase.COMPLETE,
            throwOnLegacyImportRun: Boolean = false,
            throwOnKvGet: Boolean = false,
        ) : this(
            currentPhase = initialPhase,
            perEnvCounts = emptyMap(),
            kvByNamespaceKey = kvByNamespaceKey,
            resultPhaseAfterRun = resultPhaseAfterRun,
            throwOnCardsCounts = false,
            throwOnLegacyImportRun = throwOnLegacyImportRun,
            throwOnKvGet = throwOnKvGet,
        )

        val legacyImportRunCalls = mutableListOf<SQLiteCatalogMetadataProvider.LegacyImportDescriptor>()
        var generationCalls: Int = 0
        var cardsCountsCalls: Int = 0

        fun cardsCountsForEnv(envId: String): FakeShellCardCounts {
            cardsCountsCalls += 1
            if (throwOnCardsCounts) error("shell store suspended")
            return perEnvCounts[envId] ?: FakeShellCardCounts(0uL, 0uL, 0uL, emptyList(), emptyList(), emptyList())
        }

        override fun runLegacyImportIfNeeded(
            descriptor: SQLiteCatalogMetadataProvider.LegacyImportDescriptor,
            nowMs: Long,
        ): Boolean {
            generationCalls += 1
            if (currentPhase == FakeMigrationPhase.COMPLETE ||
                currentPhase == FakeMigrationPhase.IMPORTED_PENDING_CLEANUP
            ) {
                return true
            }
            generationCalls += 1
            if (throwOnLegacyImportRun) error("corrupt legacy db")
            legacyImportRunCalls += descriptor
            currentPhase = resultPhaseAfterRun
            return resultPhaseAfterRun == FakeMigrationPhase.COMPLETE ||
                resultPhaseAfterRun == FakeMigrationPhase.IMPORTED_PENDING_CLEANUP
        }

        override fun readCatalogMetadataKv(nowMs: Long): String? {
            if (throwOnKvGet) error("kv read failure")
            return kvByNamespaceKey["catalog" to SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY]
        }
    }

    internal class FakeNativeClientHandle(
        private val conversationCacheObj: Any = Any(),
        private val shellCacheObj: FakeShellCacheHandle = FakeShellCacheHandle(),
        private val penTransportObj: Any = Any(),
        private val globalCounts: FakeShellCardCounts = FakeShellCardCounts(0uL, 0uL, 0uL, emptyList(), emptyList(), emptyList()),
        private val scopedMarkdownByKey: Map<Pair<String, String>, FakeMarkdownSnapshot> = emptyMap(),
        private val throwOnShellSummary: Boolean = false,
    ) : NativeClientFfiSession {
        var shellCardsSummaryCalls: Int = 0
        val quiesceAndCloseCalls = mutableListOf<Pair<ULong, ULong>>()
        val backgroundTimeExpiringCalls = mutableListOf<ULong>()
        val didEnterBackgroundCalls = mutableListOf<ULong>()

        override val conversationCacheHandle: Any get() = conversationCacheObj
        override val shellCacheHandle: Any get() = shellCacheObj
        override val penTransportHandle: Any get() = penTransportObj
        override val shellCacheBackend: RustShellCacheBackend get() = shellCacheObj

        override fun shellSummary(): NativeShellSummaryRecord? = runCatching {
            shellCardsSummaryCalls += 1
            if (throwOnShellSummary) error("shell store paused")
            fun bucket(counts: FakeShellCardCounts, vararg keys: String): Long =
                counts.byStatus.sumOf { b ->
                    if (keys.any { it.equals(b.key, ignoreCase = true) }) b.count.toLong() else 0L
                }
            val globalArchived = bucket(globalCounts, "archived")
            val globalRunning = bucket(globalCounts, "running")
            val globalNeedsYou = bucket(globalCounts, "needs_you", "needs_approval", "waiting", "waiting_for_you")
            val machines = linkedMapOf<String, ThreadsShellMachineCounts>()
            if (globalCounts.byEnvironment.size == 1) {
                val only = globalCounts.byEnvironment.single()
                machines[only.key] = ThreadsShellMachineCounts(
                    machineId = only.key,
                    totalCards = only.count.toInt(),
                    archivedCards = globalArchived.toInt(),
                    runningCards = globalRunning.toInt(),
                    needsYouCards = globalNeedsYou.toInt(),
                )
            } else {
                for (envBucket in globalCounts.byEnvironment) {
                    val envCounts = shellCacheObj.cardsCountsForEnv(envBucket.key)
                    machines[envBucket.key] = ThreadsShellMachineCounts(
                        machineId = envBucket.key,
                        totalCards = envCounts.total.toInt(),
                        archivedCards = bucket(envCounts, "archived").toInt(),
                        runningCards = bucket(envCounts, "running").toInt(),
                        needsYouCards = bucket(envCounts, "needs_you", "needs_approval", "waiting", "waiting_for_you").toInt(),
                    )
                }
            }
            NativeShellSummaryRecord(
                totalCards = globalCounts.total.toLong(),
                ownedCards = globalCounts.ownedTotal.toLong(),
                unreadTotal = globalCounts.unreadTotal.toLong(),
                archivedCards = globalArchived,
                totalRunning = globalRunning,
                totalNeedsYou = globalNeedsYou,
                machines = machines,
            )
        }.getOrNull()

        override fun activeMarkdownText(): String? = null

        override fun activeMarkdownTextForThread(environmentId: String, threadId: String): String? {
            val snap = scopedMarkdownByKey[environmentId to threadId] ?: return null
            val parts = (snap.committedBlocks + snap.tailBlocks)
                .flatMap { it.nodes }
                .mapNotNull { it.kind.text?.text }
            return parts.joinToString("\n").ifEmpty { null }
        }

        override fun quiesceAndClose(deadlineMs: Long, nowMs: Long): NativeQuiesceReport {
            quiesceAndCloseCalls += (deadlineMs.toULong() to nowMs.toULong())
            return NativeQuiesceReport(0, 0, true)
        }

        override fun backgroundTimeExpiring(nowMs: Long): NativeQuiesceReport {
            backgroundTimeExpiringCalls += nowMs.toULong()
            return NativeQuiesceReport(0, 0, true)
        }

        override fun didEnterBackground(nowMs: Long): NativeQuiesceReport {
            didEnterBackgroundCalls += nowMs.toULong()
            return NativeQuiesceReport(0, 0, true)
        }

        override fun subscribeWake(callbackExecutor: Executor, onWake: (Long, Long) -> Unit): Long = 1L
        override fun unsubscribeWake(subscriptionId: Long): Boolean = true
        override fun drainChanges(byteBudget: Long): NativeChangeBatch =
            NativeChangeBatch(0L, emptyList(), false, 0L)
        override fun setActiveSurface(surface: NativeClientSurface, nowMs: Long) = Unit
        override fun openPenSocket(
            environmentId: String,
            options: PenOpenSocketRequest,
            dispatcher: UniFFIPenSocketProxy.Dispatcher,
            nowMs: Long,
        ) = Unit
        override fun attachSocket(environmentId: String, socketId: String, nowMs: Long): Long = 1L
        override fun onSocketClosed(
            environmentId: String,
            socketId: String,
            attachmentEpoch: Long,
            closeCode: Int?,
            reason: String,
            nowMs: Long,
        ) = Unit
        override fun closePenSocket(socketId: String, code: Int, reason: String) = Unit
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
        ): NativeRpcOutboundFrame = NativeRpcOutboundFrame(environmentId, socketId, attachmentEpoch, "req-1", clientRequestId, null, "{}")
        override fun cancelRpcRequest(requestId: String): Boolean = false
        override fun subscribeStream(
            compactScopeId: String,
            environmentId: String,
            socketId: String,
            attachmentEpoch: Long,
            topic: String,
            paramsJson: String?,
            cursor: String?,
            sendViaPen: Boolean,
        ): NativeRpcOutboundFrame = NativeRpcOutboundFrame(environmentId, socketId, attachmentEpoch, null, null, "sub-1", "{}")
        override fun unsubscribeStream(socketId: String, subscriptionId: String, sendViaPen: Boolean): NativeRpcOutboundFrame? = null
        override fun sendRawTextFrame(socketId: String, payloadJson: String) = Unit
        override fun ingestRawFrame(environmentId: String, socketId: String, attachmentEpoch: Long, rawJson: String, nowMs: Long) = Unit
        override fun compiledRelays(): List<String> = emptyList()
        override fun newPenIdentity(): PenPhoneIdentityRecord = PenPhoneIdentityRecord("node", "noisePub", "signPub", "key")
        override fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord = PenPhoneIdentityRecord("node", "noisePub", "signPub", noiseKeyB64)
        override fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord =
            PenPairingOpenedRecord("pair-1", "123456", "sas", "hash")
        override fun pairRequest(pairingId: String, method: String, path: String, body: String, timeoutMs: Long): PenPairingHttpResponse =
            PenPairingHttpResponse(200, "{}")
        override fun pairClose(pairingId: String) = Unit
        override fun startDeviceLogin(noiseKeyB64: String, loginUrl: String, provider: String, deviceName: String, timeoutMs: Long): String = "{}"
        override fun pollDeviceToken(noiseKeyB64: String, loginUrl: String, deviceCode: String, timeoutMs: Long): String = "{}"
        override fun requestAccountPhoneAdmit(dial: PenPairingDialRequest, assertionJson: String, deviceName: String, platform: String): String = "{}"
        override fun registerPushDevice(
            noiseKeyB64: String,
            baseUrl: String,
            accountId: String,
            deviceId: String,
            platform: String,
            pushToken: String,
            environment: String,
            entitlement: String,
            timeoutMs: Long,
        ): Boolean = true
        override fun unregisterPushDevice(
            noiseKeyB64: String,
            baseUrl: String,
            accountId: String,
            deviceId: String,
            entitlement: String,
            timeoutMs: Long,
        ) = Unit
        override fun enqueueOutboxMessage(
            entryId: String,
            clientRequestId: String,
            environmentId: String,
            threadId: String,
            payloadJson: String,
            nowMs: Long,
            kind: NativeOutboxKind,
        ): Boolean = true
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
        override fun resumeWrites(nowMs: Long): NativeLifecycleReport = NativeLifecycleReport(2L)
        override fun trimMemory(keepActiveSurface: Boolean): NativeTrimReport = NativeTrimReport(0L, 0, 0, true)
        override fun shutdown(nowMs: Long): NativeQuiesceReport = NativeQuiesceReport(0, 0, true)
        override fun ffiMetrics(): FfiBoundaryMetricsSnapshot = FfiBoundaryMetricsSnapshot()
    }
}
