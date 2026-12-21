package si.goat.mobile

import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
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
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.crash.AtomicBoundedCrashStore
import si.goat.mobile.crash.CrashCaptureManager
import si.goat.mobile.crash.InMemoryCrashOptInStore
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.settings.diagnostics.CompositeSettingsCrashLogSource
import si.goat.mobile.features.settings.diagnostics.CrashCaptureManagerCrashLogSource
import si.goat.mobile.features.settings.diagnostics.InMemoryDiagnosticsClearCutoffStore
import si.goat.mobile.features.settings.diagnostics.SettingsCrashLogSnapshot
import si.goat.mobile.features.settings.diagnostics.SettingsCrashRecord
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsCrashState
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsViewModel
import si.goat.mobile.features.settings.diagnostics.SettingsStartupCrashLogStatus
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.list.ThreadsBotVisibility
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.io.File
import java.nio.file.Files
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

/**
 * Beta .17 silent wire-bug regression suite (`Android-Beta17-Silent-Wire-Cards-Diag`):
 * - `[Android P0-3]`: `LiveThreadCardParser` canonical `workspace.root`, `workspace.worktreePath`,
 *   `engine.cwd`, `checkout.mainRoot`, `capabilities` / `canOpenTerminal` + cold-start terminal polling.
 * - `[Android P1-1]`: `LiveGoatCoreClientCardMetadata` canonical `kind == "bot"` (with legacy
 *   `botSession` fallback only when `kind` is absent).
 * - `[Android P1-3]`: `SettingsSuiteDestinations` + `CompositeSettingsCrashLogSource` wiring
 *   `CrashCaptureManager` alongside `AndroidExitInfoCrashLogSource` with redaction & clear parity.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17SilentWireCardsDiagTest {

    private val nowMs = 1_797_732_000_000L
    private val mainDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(mainDispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun mainSource(relativeUnderMobile: String): String {
        val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
        val file = listOf(
            File(relative),
            File("app/$relative"),
            File("apps/mobile-android/app/$relative"),
        ).firstOrNull { it.isFile } ?: error("Missing source file: $relative")
        return file.readText()
    }

    private fun makeRuntime(
        hosts: List<PersistedPairedHost>,
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        clockMs: () -> Long,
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
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PreviewGoatCoreClient().pairingState.value),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { hostsById[it] },
            allHostsProvider = { hosts },
            ioDispatcher = dispatcher,
            clockMs = clockMs,
        )
    }

    // -------------------------------------------------------------------------
    // [Android P0-3] LiveThreadCardParser canonical workspace + canOpenTerminal
    // -------------------------------------------------------------------------

    @Test
    fun p0_3_canonicalLocalWorkspaceCardPopulatesWorkspaceRootThreadCwdAndCanOpenTerminal() {
        val card = JSONObject()
            .put("id", "thr-local-1")
            .put("kind", "user")
            .put("title", "Canonical Local Thread")
            .put("status", "idle")
            .put("updatedAt", "2026-12-20T10:00:00Z")
            .put(
                "workspace",
                JSONObject()
                    .put("mode", "local")
                    .put("root", "/Users/jun/Developer/goat")
                    .put("worktreePath", JSONObject.NULL)
                    .put("branch", "goat2")
                    .put("baseRef", JSONObject.NULL)
                    .put("managed", false)
                    .put("preparation", JSONObject.NULL),
            )
            .put(
                "engine",
                JSONObject()
                    .put("providerInstanceId", "codex-1")
                    .put("cwd", "/Users/jun/Developer/goat"),
            )

        val parsed = LiveThreadCardParser.parseThreadCard("env-1", "Mac Studio", emptyMap(), card, nowMs)!!.first
        assertEquals("/Users/jun/Developer/goat", parsed.workspaceRoot)
        assertEquals("/Users/jun/Developer/goat", parsed.threadCwd)
        assertTrue("Canonical local ThreadCard must enable terminal access", parsed.canOpenTerminal)
        assertEquals("goat", parsed.projectName)
    }

    @Test
    fun p0_3_canonicalWorktreeCardResolvesWorktreePathReadyAndBlocksUnreadyPreparation() {
        val readyCard = JSONObject()
            .put("id", "thr-wt-ready")
            .put("kind", "user")
            .put("title", "Ready Worktree")
            .put("status", "idle")
            .put("updatedAt", "2026-12-20T10:00:00Z")
            .put(
                "workspace",
                JSONObject()
                    .put("mode", "worktree")
                    .put("root", "/Users/jun/Developer/goat")
                    .put("worktreePath", "/Users/jun/.goat2/worktrees/goat/wt-ready")
                    .put("branch", "feat/wt-ready")
                    .put("baseRef", "goat2")
                    .put("managed", true)
                    .put("preparation", "ready"),
            )
            .put("engine", JSONObject().put("cwd", "/Users/jun/Developer/goat"))

        val ready = LiveThreadCardParser.parseThreadCard("env-1", "Mac Studio", emptyMap(), readyCard, nowMs)!!.first
        assertEquals("/Users/jun/Developer/goat", ready.workspaceRoot)
        assertEquals("/Users/jun/.goat2/worktrees/goat/wt-ready", ready.threadCwd)
        assertTrue(ready.canOpenTerminal)

        val preparingCard = JSONObject()
            .put("id", "thr-wt-prep")
            .put("kind", "user")
            .put("title", "Preparing Worktree")
            .put("status", "idle")
            .put("updatedAt", "2026-12-20T10:00:00Z")
            .put(
                "workspace",
                JSONObject()
                    .put("mode", "worktree")
                    .put("root", "/Users/jun/Developer/goat")
                    .put("worktreePath", JSONObject.NULL)
                    .put("managed", true)
                    .put("preparation", "preparing"),
            )
            .put("engine", JSONObject().put("cwd", "/Users/jun/Developer/goat"))

        val preparing = LiveThreadCardParser.parseThreadCard("env-1", "Mac Studio", emptyMap(), preparingCard, nowMs)!!.first
        assertEquals("/Users/jun/Developer/goat", preparing.workspaceRoot)
        assertNull("Preparing worktree must never fall back to workspace.root or engine.cwd", preparing.threadCwd)
        assertFalse("Preparing worktree must not enable terminal before ready", preparing.canOpenTerminal)

        val failedCard = JSONObject()
            .put("id", "thr-wt-failed")
            .put("kind", "user")
            .put("title", "Failed Worktree")
            .put("status", "failed")
            .put("updatedAt", "2026-12-20T10:00:00Z")
            .put(
                "workspace",
                JSONObject()
                    .put("mode", "worktree")
                    .put("root", "/Users/jun/Developer/goat")
                    .put("worktreePath", "/Users/jun/.goat2/worktrees/goat/stale")
                    .put("managed", true)
                    .put("preparation", "failed"),
            )
        val failed = LiveThreadCardParser.parseThreadCard("env-1", "Mac Studio", emptyMap(), failedCard, nowMs)!!.first
        assertNull(failed.threadCwd)
        assertFalse(failed.canOpenTerminal)
    }

    @Test
    fun p0_3_capabilitiesAndLegacyFallbacksRespectedExplicitly() {
        val explicitDenied = JSONObject()
            .put("id", "thr-denied")
            .put("workspace", JSONObject().put("mode", "local").put("root", "/repo"))
            .put("canOpenTerminal", false)
        assertFalse(LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), explicitDenied, nowMs)!!.first.canOpenTerminal)

        val capsObjTrue = JSONObject()
            .put("id", "thr-caps-obj-true")
            .put("capabilities", JSONObject().put("canOpenTerminal", true))
        assertTrue(LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), capsObjTrue, nowMs)!!.first.canOpenTerminal)

        val capsObjFalse = JSONObject()
            .put("id", "thr-caps-obj-false")
            .put("workspace", JSONObject().put("mode", "local").put("root", "/repo"))
            .put("capabilities", JSONObject().put("terminal", false))
        assertFalse(LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), capsObjFalse, nowMs)!!.first.canOpenTerminal)

        val capsArrTrue = JSONObject()
            .put("id", "thr-caps-arr-true")
            .put("capabilities", JSONArray().put("terminal_list"))
        assertTrue(LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), capsArrTrue, nowMs)!!.first.canOpenTerminal)

        val capsArrFalse = JSONObject()
            .put("id", "thr-caps-arr-false")
            .put("workspace", JSONObject().put("mode", "local").put("root", "/repo"))
            .put("capabilities", JSONArray().put("files"))
        assertFalse(LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), capsArrFalse, nowMs)!!.first.canOpenTerminal)

        val engineOnly = JSONObject()
            .put("id", "thr-engine-only")
            .put("engine", JSONObject().put("cwd", "/srv/app"))
        val engineParsed = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), engineOnly, nowMs)!!.first
        assertEquals("/srv/app", engineParsed.threadCwd)
        assertEquals("/srv/app", engineParsed.workspaceRoot)
        assertTrue(engineParsed.canOpenTerminal)

        val bare = JSONObject().put("id", "thr-bare").put("title", "Bare")
        val bareParsed = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), bare, nowMs)!!.first
        assertNull(bareParsed.workspaceRoot)
        assertNull(bareParsed.threadCwd)
        assertFalse(bareParsed.canOpenTerminal)
    }

    @Test
    fun p0_3_canonicalCardTriggersColdStartTerminalPollingInLiveThreadsTerminalsStore() =
        runTest(UnconfinedTestDispatcher()) {
            val host = PersistedPairedHost(
                environmentId = "env-1",
                label = "Mac Studio",
                nodeId = "pen-node-env-1",
                remoteNoisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                deviceId = "dev-env-1",
                relays = listOf("wss://relay.example.test"),
                direct = emptyList(),
                routeKind = ConnectionRouteKind.PEN_RELAY,
            )
            val clock = AtomicLong(nowMs)
            val terminalListCalls = AtomicInteger(0)
            val bridge = FakeNativeClientBridge()
            bridge.rpcResponder = { req ->
                if (req.method == "terminal_list") {
                    terminalListCalls.incrementAndGet()
                    true to JSONObject()
                        .put(
                            "terminals",
                            JSONArray().put(
                                JSONObject()
                                    .put("terminalId", "term-canonical-1")
                                    .put("threadId", "thr-canonical-term")
                                    .put("title", "zsh")
                                    .put("cwd", "/Users/jun/Developer/goat")
                                    .put("status", "running"),
                            ),
                        )
                        .toString()
                } else {
                    true to "{}"
                }
            }
            val rt = makeRuntime(listOf(host), bridge, UnconfinedTestDispatcher()) { clock.get() }
            bridge.subscribeWake { _, _ -> rt.scheduleDrain() }
            rt.activeEnvironmentId = "env-1"
            rt.attachedSockets["env-1"] = LiveGoatCoreClientRuntime.AttachedSocket("env-1", "sock-1", 1L)
            rt.rebuildHostList()

            val store = LiveThreadsTerminalsStore(rt)
            rt.frames.onCardsCaughtUp = store::onCardsCaughtUp

            // Real goat2-contracts ThreadCard payload: NO synthetic top-level canOpenTerminal or workspaceRoot!
            val canonicalCard = JSONObject()
                .put("id", "thr-canonical-term")
                .put("kind", "user")
                .put("title", "Canonical Terminal Thread")
                .put("status", "idle")
                .put("updatedAt", "2026-12-20T10:00:00Z")
                .put(
                    "workspace",
                    JSONObject()
                        .put("mode", "local")
                        .put("root", "/Users/jun/Developer/goat")
                        .put("worktreePath", JSONObject.NULL)
                        .put("managed", false),
                )
            rt.frames.handleInboundFrame(
                "env-1",
                "sock-1",
                JSONObject().put("type", "card_changed").put("card", canonicalCard).toString(),
            )
            rt.frames.handleInboundFrame(
                "env-1",
                "sock-1",
                JSONObject().put("type", "cards_caught_up").put("subId", "sub-1").toString(),
            )

            assertEquals("Canonical workspace card must trigger cold-start terminal_list polling", 1, terminalListCalls.get())
            assertEquals(1, store.threadsTerminals.value.size)
            assertEquals("term-canonical-1", store.threadsTerminals.value.single().sessionId)
            assertEquals(TerminalStatus.RUNNING, store.threadsTerminals.value.single().status)
        }

    // -------------------------------------------------------------------------
    // [Android P1-1] LiveGoatCoreClientCardMetadata canonical kind == "bot"
    // -------------------------------------------------------------------------

    @Test
    fun p1_1_canonicalKindBotMarksBotSessionAndHidesFromRegularThreadsList() {
        val canonicalBotCard = JSONObject()
            .put("id", "thr_uuid_bot_canonical")
            .put("kind", "bot")
            .put("title", "Main Bot")
            .put("status", "idle")
            .put("updatedAt", "2026-12-20T10:00:00Z")

        val botSummary = LiveThreadCardParser.parseThreadCard("env-1", "Mac", emptyMap(), canonicalBotCard, nowMs)!!.first
        val botMeta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-1",
            scopedId = botSummary.id,
            cardEnvId = "env-1",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = canonicalBotCard,
            nowMs = nowMs,
        )
        assertTrue("Canonical kind == \"bot\" must set isBotSession = true", botMeta.isBotSession)

        val hidden = ThreadsBotVisibility.computeHiddenBotThreadIds(
            threads = listOf(botSummary),
            metaMap = mapOf(botSummary.id to botMeta),
            knownBotSessions = emptySet(),
        )
        assertTrue("Canonical kind == \"bot\" thread must be hidden from regular thread list", botSummary.id in hidden)

        // Canonical kind == "user" must NOT be treated as a bot session even if stray botSession=true appears.
        val canonicalUserCard = JSONObject()
            .put("id", "thr_user_1")
            .put("kind", "user")
            .put("botSession", true)
            .put("status", "idle")
        val userMeta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-1",
            scopedId = "env-1::thr_user_1",
            cardEnvId = "env-1",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = canonicalUserCard,
            nowMs = nowMs,
        )
        assertFalse("Canonical kind == \"user\" must take precedence over stray botSession", userMeta.isBotSession)

        // Legacy payload without kind still falls back to botSession when present.
        val legacyBotCard = JSONObject()
            .put("id", "thr_legacy_bot")
            .put("botSession", true)
            .put("status", "idle")
        val legacyMeta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-1",
            scopedId = "env-1::thr_legacy_bot",
            cardEnvId = "env-1",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = legacyBotCard,
            nowMs = nowMs,
        )
        assertTrue("Legacy payload without kind must still honor botSession=true fallback", legacyMeta.isBotSession)
    }

    // -------------------------------------------------------------------------
    // [Android P1-3] SettingsSuiteDestinations wires CompositeSettingsCrashLogSource
    // -------------------------------------------------------------------------

    @Test
    fun p1_3_settingsSuiteDestinationsWiresCompositeCrashLogSourceWithCrashCaptureManager() {
        val destinationsSrc = mainSource("features/settings/SettingsSuiteDestinations.kt")
        assertTrue(
            "SettingsSuiteDestinations must wire CompositeSettingsCrashLogSource instead of standalone AndroidExitInfoCrashLogSource",
            destinationsSrc.contains("CompositeSettingsCrashLogSource"),
        )
        assertFalse(
            "SettingsSuiteDestinations must not wire standalone AndroidExitInfoCrashLogSource directly",
            destinationsSrc.contains("AndroidExitInfoCrashLogSource("),
        )
    }

    @Test
    fun p1_3_compositeCrashSourceReadsCapturedCrashesWithOptInRedactionDedupeAndClearParity() =
        runTest(UnconfinedTestDispatcher()) {
            val tempDir = Files.createTempDirectory("beta17-diag-crash-test").toFile()
            try {
                val storeDir = File(tempDir, "crash-reports")
                val clock = AtomicLong(nowMs - 30_000L)
                val optIn = InMemoryCrashOptInStore(initialOptIn = false)
                val manager = CrashCaptureManager(
                    store = AtomicBoundedCrashStore(storeDirProvider = { storeDir }),
                    optInStore = optIn,
                    appVersion = "2.1.0",
                    appBuild = "17",
                    clock = { clock.get() },
                )

                // Record a real crash containing secret token + local private path.
                val secretBoom = IllegalStateException(
                    "Boom with Bearer secret_beta17_token_xyz at /data/user/0/si.goat.goat2.native/db.sqlite",
                )
                assertNotNull(manager.recordThrowableForDiagnostics(Thread.currentThread(), secretBoom))

                // Exit-info source returns:
                // 1) A duplicate crash 2s after the uncaught exception (must dedupe against richer captured crash)
                // 2) An older distinct ANR containing a secret token (must appear & be redacted)
                val duplicateExitTs = nowMs - 28_000L
                val distinctAnrTs = nowMs - 120_000L
                val exitRecords = mutableListOf(
                    SettingsCrashRecord(
                        timestampMillis = duplicateExitTs,
                        timestampLabel = "dup",
                        description = "java.lang.IllegalStateException: raw",
                        detail = "App crashed: java.lang.IllegalStateException: raw",
                    ),
                    SettingsCrashRecord(
                        timestampMillis = distinctAnrTs,
                        timestampLabel = "anr",
                        description = "ANR on https://host.example/pair?access_token=anr_secret_999 at /Users/jun/repo",
                        detail = "App not responding: ANR on https://host.example/pair?access_token=anr_secret_999 at /Users/jun/repo",
                    ),
                )
                val cutoffStore = InMemoryDiagnosticsClearCutoffStore()
                val composite = CompositeSettingsCrashLogSource(
                    capturedSource = CrashCaptureManagerCrashLogSource(manager, localeProvider = { Locale.US }),
                    exitInfoSource = {
                        SettingsCrashLogSnapshot(
                            records = exitRecords.toList(),
                            startupLog = SettingsStartupCrashLogStatus.KEPT,
                            recordedLog = true,
                        )
                    },
                    clearCutoffStore = cutoffStore,
                )

                // 1. Opt-in OFF (default): captured crash appears as metadata-only summary (no message/stack leak),
                //    duplicate OS crash is deduplicated, and distinct ANR is redacted.
                val snapOff = composite.load(nowMs)
                assertTrue(snapOff.recordedLog)
                assertEquals(2, snapOff.records.size)
                val capturedOff = snapOff.records[0]
                assertEquals(nowMs - 30_000L, capturedOff.timestampMillis)
                assertTrue(capturedOff.description.contains("IllegalStateException"))
                assertFalse("Opt-in OFF must never leak message", capturedOff.description.contains("Boom with"))
                assertFalse(capturedOff.description.contains("secret_beta17_token_xyz"))
                assertTrue("Opt-in OFF must keep stack frames empty", capturedOff.frames.isEmpty())

                val anrOff = snapOff.records[1]
                assertEquals(distinctAnrTs, anrOff.timestampMillis)
                assertFalse("Exit info secrets must be redacted before display", anrOff.description.contains("anr_secret_999"))
                assertFalse("Exit info local paths must be redacted before display", anrOff.description.contains("/Users/jun/repo"))

                // 2. Opt-in ON: captured crash enriches with re-redacted message & stack frames.
                manager.setOptIn(true)
                val snapOn = composite.load(nowMs)
                assertEquals(2, snapOn.records.size)
                val capturedOn = snapOn.records[0]
                assertTrue(capturedOn.description.contains("IllegalStateException"))
                assertTrue(capturedOn.description.contains("[REDACTED]"))
                assertFalse(capturedOn.description.contains("secret_beta17_token_xyz"))
                assertFalse(capturedOn.description.contains("/data/user/0/si.goat.goat2.native/db.sqlite"))
                assertTrue("Opt-in ON must expose redacted stack frames", capturedOn.frames.isNotEmpty())

                // 3. Clear parity: deletes CrashCaptureManager files AND hides OS exits <= clear time.
                val clearedCount = composite.clear(nowMs)
                assertEquals(1, clearedCount)
                assertTrue(manager.listPendingReports().isEmpty())
                val snapCleared = composite.load(nowMs + 1_000L)
                assertTrue(snapCleared.recordedLog)
                assertTrue("Clear must hide both captured and prior exit-info records", snapCleared.records.isEmpty())

                // 4. New crash after clear appears immediately.
                clock.set(nowMs + 2_000L)
                assertNotNull(manager.recordThrowableForDiagnostics(Thread.currentThread(), RuntimeException("after clear")))
                val snapAfterNew = composite.load(nowMs + 3_000L)
                assertEquals(1, snapAfterNew.records.size)
                assertTrue(snapAfterNew.records.single().description.contains("after clear"))
            } finally {
                tempDir.deleteRecursively()
            }
        }

    @Test
    fun p1_3_compositeCrashSourceStaysAvailableWhenExitInfoUnreadableAndIntegratesWithGoatNativeApplication() =
        runTest(UnconfinedTestDispatcher()) {
            val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
            app.crashCaptureManager.clearAllReports()
            try {
                val liveNow = System.currentTimeMillis()
                assertNotNull(
                    app.crashCaptureManager.recordThrowableForDiagnostics(
                        Thread.currentThread(),
                        IllegalArgumentException("App crash Bearer token_app_secret_123"),
                    ),
                )

                // Even when OS exit history is unreadable (e.g. API < 30), captured crash MUST still surface!
                val compositeWithUnreadableExits = CompositeSettingsCrashLogSource(
                    capturedSource = CrashCaptureManagerCrashLogSource(
                        manager = app.crashCaptureManager,
                        localeProvider = { Locale.US },
                        ioDispatcher = mainDispatcher,
                    ),
                    exitInfoSource = {
                        SettingsCrashLogSnapshot(
                            records = emptyList(),
                            startupLog = SettingsStartupCrashLogStatus.UNREADABLE,
                            recordedLog = false,
                        )
                    },
                    ioDispatcher = mainDispatcher,
                )
                val vm = SettingsDiagnosticsViewModel(
                    crashes = compositeWithUnreadableExits,
                    streams = null,
                    version = "2.1.0",
                    build = "17",
                    clock = { liveNow + 1_000L },
                )
                vm.load()
                val crashState = vm.uiState.value.crashState
                assertTrue("Captured crash must render Records state even if OS exit history is unreadable", crashState is SettingsDiagnosticsCrashState.Records)
                val records = (crashState as SettingsDiagnosticsCrashState.Records).records
                assertEquals(1, records.size)
                assertTrue(records.single().description.contains("IllegalArgumentException"))
                assertFalse(records.single().description.contains("token_app_secret_123"))

                // Both sources failing/unreadable must fall back cleanly to Unavailable.
                val bothUnreadable = CompositeSettingsCrashLogSource(
                    capturedSource = null,
                    exitInfoSource = {
                        SettingsCrashLogSnapshot(
                            records = emptyList(),
                            startupLog = SettingsStartupCrashLogStatus.UNREADABLE,
                            recordedLog = false,
                        )
                    },
                    ioDispatcher = mainDispatcher,
                )
                val unreadableSnap = bothUnreadable.load(liveNow + 1_000L)
                assertFalse(unreadableSnap.recordedLog)
                assertTrue(unreadableSnap.records.isEmpty())

                // Production factory forContext(app) must read directly from GoatNativeApplication.crashCaptureManager!
                val prodSource = CompositeSettingsCrashLogSource.forContext(app)
                val prodSnap = prodSource.load(liveNow + 1_000L)
                assertTrue(prodSnap.recordedLog)
                assertTrue(
                    "CompositeSettingsCrashLogSource.forContext(app) must read GoatNativeApplication.crashCaptureManager",
                    prodSnap.records.any { it.description.contains("IllegalArgumentException") },
                )
            } finally {
                app.crashCaptureManager.clearAllReports()
            }
        }
}
