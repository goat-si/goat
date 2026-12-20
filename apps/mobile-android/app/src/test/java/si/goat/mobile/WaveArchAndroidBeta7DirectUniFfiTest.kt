package si.goat.mobile

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.core.push.RustDiagnosticSeverity
import si.goat.mobile.core.push.RustDiagnosticsAndNotificationBridge
import si.goat.mobile.features.artifacts.RustWave2ArtifactsAdapter
import si.goat.mobile.features.bots.RustWave2BotSessionAdapter
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalOutputLine
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.diff.FfiDiffScope
import si.goat.mobile.features.devtools.diff.RustWave2DiffReadStoreAdapter
import si.goat.mobile.features.devtools.files.RustFilesStoreAdapter
import si.goat.mobile.features.devtools.terminal.RustTerminalResizeOutcome
import si.goat.mobile.features.devtools.terminal.RustTerminalSessionInput
import si.goat.mobile.features.devtools.terminal.RustTerminalStoreAdapter
import si.goat.mobile.features.git.RustWave2GitWriteStoreAdapter
import si.goat.mobile.features.library.RustMemoryStoreBridge
import si.goat.mobile.features.liveview.RustControlLease
import si.goat.mobile.features.liveview.RustControlLeaseHolder
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import si.goat.mobile.features.liveview.RustLiveViewFrameTelemetryInput
import si.goat.mobile.features.liveview.RustLiveViewInputAction
import si.goat.mobile.features.liveview.RustLiveViewSessionStatus
import si.goat.mobile.features.liveview.RustLiveViewStoreAdapter
import si.goat.mobile.features.liveview.RustLiveViewTargetKind
import si.goat.mobile.features.liveview.RustPrivacyCurtainState
import si.goat.mobile.features.prs.data.RustWave2PrStoreAdapter
import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.settings.RustPreferencesStoreAdapter
import si.goat.mobile.features.settings.RustWave2SettingsAdapter
import si.goat.mobile.features.usage.RustWave2UsageQueueAdapter
import si.goat.mobile.features.voice.live.RustWave2LiveVoiceAdapter
import si.goat.mobile.navigation.RustDeepLinkDispatchOutcome
import si.goat.mobile.navigation.RustDeepLinkRouterBridge
import si.goat.mobile.navigation.RustWave2WireAndFindAdapter

/**
 * Beta .7 direct compile-time Wave-2 UniFFI regression suite covering all C-Gate R1 P0/P1/P2 fixes
 * (`DirectLiveViewStoreAdapter`, `DirectFilesStoreAdapter`, `DirectTerminalStoreAdapter`,
 * `DirectDeepLinkRouter`, and smoke checks across all 16 directly bound Wave-2 adapters).
 */
class WaveArchAndroidBeta7DirectUniFfiTest {
    @Before
    fun setUp() {
        RustWave2RichContentAdapter.resetForTests()
        RustWave2SettingsAdapter.resetForTests()
        RustPreferencesStoreAdapter.resetForTests()
        RustWave2ArtifactsAdapter.resetForTests()
        RustWave2UsageQueueAdapter.resetForTests()
        RustWave2WireAndFindAdapter.resetForTests()
    }

    @After
    fun tearDown() {
        RustWave2RichContentAdapter.resetForTests()
        RustWave2SettingsAdapter.resetForTests()
        RustPreferencesStoreAdapter.resetForTests()
        RustWave2ArtifactsAdapter.resetForTests()
        RustWave2UsageQueueAdapter.resetForTests()
        RustWave2WireAndFindAdapter.resetForTests()
    }

    @Test
    fun liveViewNonRedactedFrameClearsPrivacyCurtainAndAllowsInputWhileRedactedBlocks() {
        val store = RustLiveViewStoreAdapter.create("env-live")
        store.openSession("sess-1", RustLiveViewTargetKind.BROWSER_TAB, "tab-1", RustLiveViewAccessMode.CONTROL)
        store.setSessionStatus("sess-1", RustLiveViewSessionStatus.STREAMING)
        store.applyControlLease(
            "sess-1",
            RustControlLease(RustControlLeaseHolder.LOCAL_OPERATOR, "lease-1", grantedAtMs = 1_000L, expiresAtMs = 60_000L),
        )

        // Non-redacted frame MUST clear the initial AWAITING_VERIFICATION curtain (P0-1 regression).
        val telemetry = store.ingestFrameTelemetry(
            "sess-1",
            RustLiveViewFrameTelemetryInput(
                frameWidth = 1080,
                frameHeight = 1920,
                viewportWidth = 390,
                viewportHeight = 844,
                frameSeq = 1L,
                receivedAtMs = 2_000L,
                frameRedacted = false,
            ),
        )
        assertFalse("Non-redacted frame must not remain redacted", telemetry.frameRedacted)
        assertEquals(RustPrivacyCurtainState.Clear, store.session("sess-1")?.privacyCurtain)

        val validated = store.prepareInputAction("sess-1", RustLiveViewInputAction.Tap(0.5, 0.5), nowMs = 2_100L)
        assertEquals("sess-1", validated.sessionId)

        // Redacted frame MUST re-engage privacy curtain and fail-closed on input.
        val redacted = store.ingestFrameTelemetry(
            "sess-1",
            RustLiveViewFrameTelemetryInput(1080, 1920, 390, 844, frameSeq = 2L, receivedAtMs = 2_200L, frameRedacted = true),
        )
        assertTrue("Redacted frame must report frameRedacted=true", redacted.frameRedacted)
        assertTrue(store.session("sess-1")?.privacyCurtain is RustPrivacyCurtainState.Engaged)
        val inputBlocked = runCatching {
            store.prepareInputAction("sess-1", RustLiveViewInputAction.Tap(0.5, 0.5), nowMs = 2_300L)
        }.isFailure
        assertTrue("Input must be denied while privacy curtain is engaged", inputBlocked)
    }

    @Test
    fun filesStoreDirectSubdirNavigationDotNormalizationAndTraversalRejection() {
        val store = RustFilesStoreAdapter.create()
        val entries = listOf(
            FileTreeEntryItem(path = "src/app/Main.kt", name = "Main.kt", kind = FileEntryKind.FILE, depth = 2, sizeBytes = 42L),
        )
        store.setDirectoryEntries("src/app", entries)

        // Direct subdirectory lookup without root/ancestors loaded must return entries (P1-1).
        assertEquals(listOf("src/app/Main.kt"), store.visibleTree("src/app").map { it.path })
        assertEquals(listOf("src/app/Main.kt"), store.snapshot("src/app").visibleEntries.map { it.path })

        // "." normalizes to root cleanly without crashing.
        assertNotNull(store.visibleTree("."))

        // Traversal / absolute / drive-prefixed baseDir must reject (P1-1).
        for (bad in listOf("../etc", "/etc/passwd", "C:\\Windows", "src/\u0000bad")) {
            assertTrue("Expected rejection for baseDir=$bad", runCatching { store.visibleTree(bad) }.isFailure)
            assertTrue("Expected rejection for snapshot baseDir=$bad", runCatching { store.snapshot(bad) }.isFailure)
        }

        // Line slice with 0 or negative line must reject instead of silently coercing (P2-3).
        store.cacheFilePreview("src/app/Main.kt", "line1\nline2\nline3", isBinary = false, totalBytes = 17L)
        assertTrue(runCatching { store.sliceFileLines("src/app/Main.kt", 0, 2) }.isFailure)
        assertEquals(2, store.sliceFileLines("src/app/Main.kt", 1, 2)?.lines?.size)
    }

    @Test
    fun terminalStoreClampsZeroDimensionsAndHandlesClosedSessionResizeSafely() {
        val store = RustTerminalStoreAdapter.create(resizeDebounceMs = 100L)
        val created = store.upsertSession(
            RustTerminalSessionInput(
                sessionId = "term-1",
                environmentId = "env-1",
                threadId = "thr-1",
                cwd = "/repo",
                title = "Shell",
                dimensions = TerminalDimensions(cols = 0, rows = 0),
                status = TerminalStatus.RUNNING,
                reconnectGeneration = 1L,
            ),
        )
        assertTrue("cols must clamp >= 20 (got ${created.dimensions.cols})", created.dimensions.cols >= 20)
        assertTrue("rows must clamp >= 5 (got ${created.dimensions.rows})", created.dimensions.rows >= 5)

        // Closed session resize must return Unchanged instead of throwing SessionClosed (P1-2).
        assertTrue(store.closeSession("term-1"))
        assertEquals(
            RustTerminalResizeOutcome.Unchanged,
            store.requestResize("term-1", TerminalDimensions(120, 40), nowMs = 5_000L),
        )

        // upsertItem preserves outputLines and exitCode atomically after upsert succeeds.
        val exited = store.upsertItem(
            TerminalSessionItem(
                sessionId = "term-2",
                environmentId = "env-1",
                threadId = "thr-1",
                cwd = "/repo",
                status = TerminalStatus.EXITED,
                exitCode = 42,
                dimensions = TerminalDimensions(80, 24),
                metadata = TerminalMetadata(title = "Build", scrollbackLines = 1, scrollbackLimit = 10),
                reconnectGeneration = 1L,
                outputLines = listOf(TerminalOutputLine("l1", "done")),
            ),
        )
        assertEquals(42, exited.exitCode)
        assertEquals(1, exited.outputLines.size)
    }

    @Test
    fun deepLinkValidationAcceptsAliasSchemesAndRouterPreservesPairingQueryParams() {
        assertTrue("goat2-dev scheme must validate", RustDeepLinkRouterBridge.validateUrlSecurity("goat2-dev://threads/env-1/thr-1"))
        assertTrue("goat2-preview scheme must validate", RustDeepLinkRouterBridge.validateUrlSecurity("goat2-preview://settings/usage"))
        assertFalse("javascript scheme must be blocked", RustDeepLinkRouterBridge.validateUrlSecurity("javascript:alert(1)"))
        assertFalse("traversal path must be blocked", RustDeepLinkRouterBridge.validateUrlSecurity("goat2://threads/../approve"))

        val router = RustDeepLinkRouterBridge.createRouter(maxEntries = 8)
        val pairUrl = "goat2-preview://pair?pen=invite123&relay=wss://relay.goat.si"
        val outcome = router.submitUrl(pairUrl, receivedAtMs = 1_000L)
        assertTrue(outcome is RustDeepLinkDispatchOutcome.Buffered)
        val drained = router.markReady()
        assertEquals(1, drained.size)
        assertEquals(pairUrl, drained.first().rawUrl)

        val immediate = router.submitUrl("goat2-dev://threads/env-1/thr-2?messageId=m9", receivedAtMs = 2_000L)
        assertTrue(immediate is RustDeepLinkDispatchOutcome.Immediate)
        assertEquals("goat2-dev://threads/env-1/thr-2?messageId=m9", (immediate as RustDeepLinkDispatchOutcome.Immediate).navigation.rawUrl)
        router.close()
    }

    @Test
    fun allRemainingWave2AdaptersConstructAndExecuteCleanly() {
        // Diagnostics & Notifications
        val diag = RustDiagnosticsAndNotificationBridge.createDiagnosticsCollector(16)
        diag.record(1_000L, RustDiagnosticSeverity.INFO, "beta7", "Bearer secret-token-1234567890")
        assertFalse(diag.entries().first().message.contains("secret-token-1234567890"))
        diag.close()
        RustDiagnosticsAndNotificationBridge.createNotificationCoordinator(5_000L).close()

        // Artifacts, Bots, Diff, Git, Memory, PR, Settings, Preferences, Usage, Voice, Wire+Find
        RustWave2ArtifactsAdapter.createStore().use { store ->
            assertEquals(0L, store.epochForEnvironment("env-1"))
        }
        assertEquals(1, RustWave2BotSessionAdapter.create().schemaVersion())
        assertTrue(RustWave2DiffReadStoreAdapter.create().fileTreeSummary(FfiDiffScope.WORKING_TREE).isSuccess)
        assertTrue(RustWave2GitWriteStoreAdapter.create("env-1", "/repo").commitDraft().isSuccess)
        RustMemoryStoreBridge.open("env-1").use { mem -> assertTrue(mem.listEntries().isEmpty()) }
        assertTrue(RustWave2PrStoreAdapter.create().snapshot().isSuccess)
        assertEquals(1, RustWave2SettingsAdapter.openSettingsStore().schemaVersion())
        assertEquals(0L, RustPreferencesStoreAdapter.open().revision())
        RustWave2UsageQueueAdapter.createHandle().use { u -> assertEquals(1, u.schemaVersion()) }
        assertEquals(1, RustWave2LiveVoiceAdapter.create("env-1").schemaVersion())
        RustWave2WireAndFindAdapter.createConversationFindHandle().use { f -> assertEquals(1, f.schemaVersion()) }
        assertFalse(
            RustWave2WireAndFindAdapter.redactDiagnosticsText("Authorization: Bearer abcdef1234567890")
                .contains("abcdef1234567890"),
        )
    }
}
