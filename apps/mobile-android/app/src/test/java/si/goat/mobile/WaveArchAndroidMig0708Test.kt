package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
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
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.RustWave2BotSessionAdapter
import si.goat.mobile.features.bots.chat.GoatBotRoutineSchedule
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.files.RustFilesStoreAdapter
import si.goat.mobile.features.devtools.terminal.RustTerminalResizeOutcome
import si.goat.mobile.features.devtools.terminal.RustTerminalSessionInput
import si.goat.mobile.features.devtools.terminal.RustTerminalStoreAdapter
import si.goat.mobile.features.liveview.RustControlLease
import si.goat.mobile.features.liveview.RustControlLeaseHolder
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import si.goat.mobile.features.liveview.RustLiveViewFrameTelemetryInput
import si.goat.mobile.features.liveview.RustLiveViewInputAction
import si.goat.mobile.features.liveview.RustLiveViewSessionStatus
import si.goat.mobile.features.liveview.RustLiveViewStoreAdapter
import si.goat.mobile.features.liveview.RustLiveViewTargetKind
import si.goat.mobile.features.liveview.RustPrivacyCurtainReason
import si.goat.mobile.features.liveview.RustPrivacyCurtainState
import si.goat.mobile.features.voice.live.LiveV2AudioFormat
import si.goat.mobile.features.voice.live.LiveV2Offer
import si.goat.mobile.features.voice.live.LiveVoiceByokProvider
import si.goat.mobile.features.voice.live.LiveVoiceByokSecret
import si.goat.mobile.features.voice.live.LiveVoiceByokValidationError
import si.goat.mobile.features.voice.live.RustLiveVoiceState
import si.goat.mobile.features.voice.live.RustWave2LiveVoiceAdapter
import si.goat.mobile.features.voice.live.buildLiveV2TargetRef
import java.time.DayOfWeek

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WaveArchAndroidMig0708Test {

    // ---- MIG-07: FilesStoreHandle adapter ----

    @Test
    fun filesStoreAdapter_tracksDirectoryTreeExpansionAndPreviewSlices() {
        val store = RustFilesStoreAdapter.create(maxPreviewBytes = 1024L, maxSliceLines = 200)
        val rootEntries = store.setDirectoryEntries(
            "",
            listOf(
                FileTreeEntryItem("src", "src", FileEntryKind.DIRECTORY, 0, null, false, false, false),
                FileTreeEntryItem("README.md", "README.md", FileEntryKind.FILE, 0, 42L, false, false, false),
            ),
        )
        assertEquals(2, rootEntries.size)
        assertTrue(store.setDirExpanded("src", true))
        store.setDirectoryEntries(
            "src",
            listOf(
                FileTreeEntryItem("src/App.kt", "App.kt", FileEntryKind.FILE, 1, 128L, false, false, false),
            ),
        )

        val visible = store.visibleTree("")
        assertEquals(listOf("src", "src/App.kt", "README.md"), visible.map { it.path })
        assertTrue(visible.first().expanded)

        // Collapse hides children immediately
        assertFalse(store.setDirExpanded("src", false))
        assertEquals(listOf("src", "README.md"), store.visibleTree("").map { it.path })

        // Preview caching + line slicing
        val content = (1..10).joinToString("\n") { "line $it" }
        val meta = store.cacheFilePreview("src/App.kt", content, isBinary = false, totalBytes = content.length.toLong())
        assertEquals(10, meta.totalLines)
        assertFalse(meta.truncated)
        val slice = store.sliceFileLines("src/App.kt", startLine = 3, endLine = 5)
        assertNotNull(slice)
        assertEquals(listOf(3, 4, 5), slice!!.lines.map { it.lineNumber })
        assertTrue(slice.hasMore)

        // Invalidate evicts preview
        assertTrue(store.invalidatePath("src/App.kt"))
        assertNull(store.sliceFileLines("src/App.kt", 1, 5))
    }

    @Test
    fun filesStoreAdapter_rejectsOversizedPreviewAndTraversalPaths() {
        val store = RustFilesStoreAdapter.create(maxPreviewBytes = 16L, maxSliceLines = 50)
        val oversized = runCatching {
            store.cacheFilePreview("big.txt", "0123456789abcdef_extra", isBinary = false, totalBytes = 22L)
        }
        assertTrue("Oversized preview must fail closed", oversized.isFailure)

        val traversal = runCatching {
            store.setDirectoryEntries("../etc", emptyList())
        }
        assertTrue("Path traversal must fail closed", traversal.isFailure)

        // P1-2: Reject leading slash, backslashes, home prefix, Windows drive, control chars, and bad entry paths
        for (bad in listOf("/etc/passwd", "\\etc\\passwd", "a\\b", "~/secret", "C:/Windows", "./C:/Windows", "bad\u0000name")) {
            assertTrue("Must reject bad path `$bad`", runCatching { store.setDirectoryEntries(bad, emptyList()) }.isFailure)
        }
        assertTrue(
            "Must validate every entry.path inside setDirectoryEntries",
            runCatching {
                store.setDirectoryEntries(
                    "src",
                    listOf(FileTreeEntryItem("../escape.kt", "escape.kt", FileEntryKind.FILE, 0, 1L, false, false, false)),
                )
            }.isFailure,
        )
    }

    // ---- MIG-07: TerminalStoreHandle adapter ----

    @Test
    fun terminalStoreAdapter_managesSessionsResizeDebounceAndReconnect() {
        val store = RustTerminalStoreAdapter.create(resizeDebounceMs = 120L)
        val session = store.upsertSession(
            RustTerminalSessionInput(
                sessionId = "term-1",
                environmentId = "env-1",
                threadId = "thr-1",
                cwd = "/repo",
                title = "zsh",
                dimensions = TerminalDimensions(80, 24),
                status = TerminalStatus.RUNNING,
                reconnectGeneration = 1L,
                scrollbackLimit = 500,
            ),
        )
        assertEquals("term-1", session.sessionId)
        assertEquals("term-1", store.setActiveSession("term-1"))

        // Same dimensions -> Unchanged
        assertEquals(
            RustTerminalResizeOutcome.Unchanged,
            store.requestResize("term-1", TerminalDimensions(80, 24), nowMs = 1_000L),
        )
        // New dimensions -> Debounced
        val debounced = store.requestResize("term-1", TerminalDimensions(120, 40), nowMs = 1_000L)
        assertEquals(RustTerminalResizeOutcome.Debounced(1_120L), debounced)
        assertTrue(store.flushDueResizes(nowMs = 1_100L).isEmpty())

        val commits = store.flushDueResizes(nowMs = 1_120L)
        assertEquals(1, commits.size)
        assertEquals(TerminalDimensions(120, 40), commits[0].dimensions)

        // Reconnect bumps generation and transitions status
        val nextGen = store.beginReconnect("term-1", newGeneration = 2L)
        assertEquals(2L, nextGen)
        val reconnected = store.completeReconnect("term-1", generation = 2L, cursorEpoch = 2L, cursorByteOffset = 64L)
        assertEquals(TerminalStatus.RUNNING, reconnected.status)
        assertEquals(2L, reconnected.reconnectGeneration)

        assertTrue(store.closeSession("term-1"))
        assertEquals(TerminalStatus.CLOSED, store.session("term-1")?.status)
    }

    // ---- MIG-07: LiveViewStoreHandle adapter ----

    @Test
    fun liveViewStoreAdapter_enforcesControlLeasePrivacyCurtainAndInputClamping() {
        val store = RustLiveViewStoreAdapter.create(environmentId = "env-1")
        val opened = store.openSession(
            sessionId = "lv-1",
            targetKind = RustLiveViewTargetKind.BROWSER_TAB,
            targetId = "tab-1",
            accessMode = RustLiveViewAccessMode.VIEW_ONLY,
        )
        assertEquals(RustLiveViewSessionStatus.CONNECTING, opened.status)
        // P1-1: Fail-closed defaults (AwaitingVerification curtain + frameRedacted=true)
        assertEquals(RustPrivacyCurtainState.Engaged(RustPrivacyCurtainReason.AWAITING_VERIFICATION), opened.privacyCurtain)
        assertTrue(opened.telemetry.frameRedacted)

        store.setSessionStatus("lv-1", RustLiveViewSessionStatus.STREAMING)
        val telemetry = store.ingestFrameTelemetry(
            "lv-1",
            RustLiveViewFrameTelemetryInput(
                frameWidth = 1280,
                frameHeight = 720,
                viewportWidth = 1280,
                viewportHeight = 720,
                frameSeq = 1L,
                receivedAtMs = 10_000L,
                frameRedacted = false,
            ),
        )
        assertEquals(1L, telemetry.framesReceived)

        // ViewOnly mode & unverified curtain reject input
        assertTrue(
            runCatching {
                store.prepareInputAction("lv-1", RustLiveViewInputAction.Tap(0.5, 0.5), nowMs = 10_100L)
            }.isFailure,
        )

        // Control mode + explicitly cleared curtain + REMOTE_VIEWER (another viewer) must be REJECTED
        store.setAccessMode("lv-1", RustLiveViewAccessMode.CONTROL)
        store.setPrivacyCurtain("lv-1", RustPrivacyCurtainState.Clear)
        store.applyControlLease(
            "lv-1",
            RustControlLease(
                holder = RustControlLeaseHolder.REMOTE_VIEWER,
                leaseId = "lease-remote",
                grantedAtMs = 10_000L,
                expiresAtMs = 20_000L,
            ),
        )
        assertTrue(
            "Another viewer (REMOTE_VIEWER) must never be authorized to send local input",
            runCatching { store.prepareInputAction("lv-1", RustLiveViewInputAction.Tap(0.5, 0.5), nowMs = 10_200L) }.isFailure,
        )

        // LOCAL_OPERATOR (this client) with active lease window allows clamped input
        store.applyControlLease(
            "lv-1",
            RustControlLease(
                holder = RustControlLeaseHolder.LOCAL_OPERATOR,
                leaseId = "lease-1",
                grantedAtMs = 10_000L,
                expiresAtMs = 20_000L,
            ),
        )
        val validated = store.prepareInputAction(
            "lv-1",
            RustLiveViewInputAction.Tap(1.4, -0.2),
            nowMs = 10_200L,
        )
        assertTrue(validated.wasClamped)
        assertEquals(RustLiveViewInputAction.Tap(1.0, 0.0), validated.clampedAction)

        // Expired lease must fail closed and revoke holder
        assertTrue(
            runCatching { store.prepareInputAction("lv-1", RustLiveViewInputAction.Tap(0.5, 0.5), nowMs = 20_000L) }.isFailure,
        )
        assertEquals(RustControlLeaseHolder.NONE, store.session("lv-1")?.controlLease?.holder)

        // Leaving CONTROL revokes LOCAL_OPERATOR lease; leaving OFF does NOT auto-clear curtain
        store.applyControlLease("lv-1", RustControlLease(RustControlLeaseHolder.LOCAL_OPERATOR, "lease-2", 20_000L, 30_000L))
        store.setAccessMode("lv-1", RustLiveViewAccessMode.OFF)
        assertEquals(RustControlLeaseHolder.NONE, store.session("lv-1")?.controlLease?.holder)
        store.setAccessMode("lv-1", RustLiveViewAccessMode.CONTROL)
        assertEquals(RustPrivacyCurtainState.Engaged(RustPrivacyCurtainReason.ACCESS_OFF), store.session("lv-1")?.privacyCurtain)

        // Engaging privacy curtain blocks input fail-closed
        store.setPrivacyCurtain("lv-1", RustPrivacyCurtainState.Engaged(RustPrivacyCurtainReason.SECURE_FIELD))
        assertTrue(
            runCatching {
                store.prepareInputAction("lv-1", RustLiveViewInputAction.Tap(0.5, 0.5), nowMs = 20_300L)
            }.isFailure,
        )
        assertTrue(store.closeSession("lv-1"))
    }

    // ---- MIG-08: BotSessionStoreHandle Wave-2 adapter ----

    @Test
    fun botSessionAdapter_projectsRosterTabsRoutinesApprovalsAndBuildsContractFrames() {
        val adapter = RustWave2BotSessionAdapter.create()
        assertEquals(1, adapter.schemaVersion())
        val now = 1_700_000_000_000L

        val hostEnv = adapter.setHostStateJson(
            JSONObject()
                .put("schemaVersion", 1)
                .put("environmentId", "env-studio")
                .put("machineLabel", "Mac Studio")
                .put("isOnline", true)
                .put("canOperate", true)
                .put("canManageRoutines", true)
                .toString(),
        )
        assertEquals(1, hostEnv.schemaVersion)
        assertTrue(adapter.isBotsSyncing("__all__"))

        val hydrated = adapter.hydrateHotShellBotsJson(
            "__all__",
            JSONObject()
                .put("schemaVersion", 1)
                .put(
                    "bots",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "goat")
                            .put("environmentId", "env-studio")
                            .put("name", "GOAT")
                            .put("isMain", true)
                            .put("sessionThreadId", "thr-goat"),
                    ),
                )
                .toString(),
            now,
        )
        assertEquals(1, JSONObject(hydrated.payloadJson).getInt("hydratedCount"))

        // Ingest bot_roster clears syncing and hydrates open tabs
        adapter.ingestHostFrameJson(
            "env-studio",
            JSONObject()
                .put("type", "bot_roster")
                .put(
                    "bots",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "goat")
                            .put("name", "GOAT")
                            .put("isMain", true)
                            .put("sessionThreadId", "thr-goat")
                            .put(
                                "chatTabs",
                                JSONArray().put(
                                    JSONObject()
                                        .put("tabId", "tab-2")
                                        .put("title", "Research")
                                        .put("threadId", "thr-2"),
                                ),
                            ),
                    ),
                )
                .toString(),
            now + 100L,
        )
        assertFalse(adapter.isBotsSyncing("env-studio"))

        val sessionPayload = JSONObject(adapter.projectBotSession("env-studio", "goat").payloadJson)
        val tabs = sessionPayload.getJSONObject("tabs").getJSONArray("tabs")
        assertEquals(2, tabs.length())
        assertEquals("thr-goat", tabs.getJSONObject(0).getString("threadId"))
        assertEquals("thr-2", tabs.getJSONObject(1).getString("threadId"))

        // Closing primary session thread must fail closed
        val closePrimary = runCatching {
            adapter.buildClientFrameJson(
                JSONObject()
                    .put("schemaVersion", 1)
                    .put("kind", "bot_chat_tab")
                    .put("reqId", "r-close-primary")
                    .put("clientRequestId", "c-1")
                    .put("botId", "goat")
                    .put(
                        "action",
                        JSONObject()
                            .put("op", "close")
                            .put("threadId", "thr-goat")
                            .put("sessionThreadId", "thr-goat"),
                    )
                    .toString(),
            )
        }
        assertTrue("Closing primary session thread must be rejected", closePrimary.isFailure)

        // Explicit JSON nulls survive update_scheduled_task frame building
        val updateEnv = adapter.buildClientFrameJson(
            JSONObject()
                .put("schemaVersion", 1)
                .put("kind", "update_scheduled_task")
                .put("reqId", "r-upd")
                .put("clientRequestId", "c-upd")
                .put("scheduledTaskId", "st-1")
                .put("boundThreadId", JSONObject.NULL)
                .put("gateScript", JSONObject.NULL)
                .put("gateTimeoutMs", JSONObject.NULL)
                .toString(),
        )
        val frameJson = JSONObject(JSONObject(updateEnv.payloadJson).getString("frameJson"))
        assertTrue(frameJson.has("boundThreadId") && frameJson.isNull("boundThreadId"))
        assertTrue(frameJson.has("gateScript") && frameJson.isNull("gateScript"))
        assertTrue(frameJson.has("gateTimeoutMs") && frameJson.isNull("gateTimeoutMs"))

        // Routine parsing through LiveGoatBotFullSupport delegates to adapter
        val routines = LiveGoatBotFullSupport.parseRoutines(
            JSONObject()
                .put(
                    "scheduledTasks",
                    JSONArray().put(
                        JSONObject()
                            .put("scheduledTaskId", "st-morning")
                            .put("title", "Morning")
                            .put("prompt", "Summarize")
                            .put("enabled", true)
                            .put(
                                "schedule",
                                JSONObject()
                                    .put("type", "fixed_time")
                                    .put("timeOfDay", "08:30")
                                    .put("weekdays", JSONArray().put(1).put(5)),
                            ),
                    ),
                )
                .toString(),
        )
        assertEquals(1, routines.size)
        val cal = routines[0].schedule as GoatBotRoutineSchedule.Calendar
        assertEquals(8, cal.hour)
        assertEquals(30, cal.minute)
        assertEquals(setOf(DayOfWeek.MONDAY, DayOfWeek.FRIDAY), cal.weekdays)
    }

    // ---- MIG-08: LiveVoiceSessionHandle Wave-2 adapter ----

    @Test
    fun liveVoiceAdapter_enforcesByokAuthAndOfficialUrlGuardsWithoutLeakingSecrets() {
        val adapter = RustWave2LiveVoiceAdapter.create("env-mobile-1")
        assertEquals(1, adapter.schemaVersion())
        assertEquals(RustLiveVoiceState.IDLE, adapter.state())

        val catalog = JSONObject(adapter.byokProviderCatalogJson().payloadJson)
        assertFalse(catalog.getBoolean("consumerOauthProxyingAllowed"))
        assertEquals(4, catalog.getJSONArray("providers").length())

        val secret = "sk-proj-1234567890abcdefghij"
        val validated = adapter.validateByokKeyJson("openai", secret)
        assertFalse("Envelope must never echo plaintext key", validated.payloadJson.contains(secret))
        assertFalse("Snapshot must never contain plaintext key", adapter.snapshotJson().payloadJson.contains(secret))
        assertEquals("authorization", JSONObject(validated.payloadJson).getString("authHeaderName"))

        // Reject consumer OAuth JWT without echoing token
        val jwt = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturevalue12345"
        val jwtErr = runCatching { adapter.validateByokKeyJson("openai", jwt) }.exceptionOrNull()
        assertNotNull(jwtErr)
        assertFalse("Error message must never echo JWT", jwtErr!!.message.orEmpty().contains(jwt))

        // Official provider URL guard rejects lookalike hosts, query-string secrets, custom ports, traversal, fragments (P1-3)
        assertTrue(runCatching { adapter.validateProviderUrlJson("xai", "wss://api.x.ai/v1/realtime") }.isSuccess)
        assertTrue(runCatching { adapter.validateProviderUrlJson("xai", "wss://api.x.ai.evil.com/v1/realtime") }.isFailure)
        assertTrue(runCatching { adapter.validateProviderUrlJson("openai", "http://api.openai.com/v1/audio/speech") }.isFailure)
        assertTrue(runCatching { adapter.validateProviderUrlJson("openai", "https://api.openai.com:8443/v1/audio/speech") }.isFailure)
        assertTrue(runCatching { adapter.validateProviderUrlJson("openai", "https://api.openai.com/v1/../v2") }.isFailure)
        assertTrue(runCatching { adapter.validateProviderUrlJson("openai", "https://api.openai.com/v1/%2e%2e/secret") }.isFailure)
        assertTrue(runCatching { adapter.validateProviderUrlJson("openai", "https://api.openai.com/v1/audio#frag") }.isFailure)
        val querySecretErr = runCatching {
            adapter.validateProviderUrlJson("gemini", "https://generativelanguage.googleapis.com/v1?key=AIzaSuperSecret1234567890")
        }.exceptionOrNull()
        assertNotNull("Query-string API key must be rejected", querySecretErr)
        assertFalse("Error must never echo secret", querySecretErr!!.message.orEmpty().contains("AIzaSuperSecret"))

        // P1-4: Strict provider prefix validation on Rust FFI contract
        assertTrue(runCatching { adapter.validateByokKeyJson("xai", "xai-1234567890abcdefghij") }.isSuccess)
        assertTrue(runCatching { adapter.validateByokKeyJson("xai", "sk-wrong-prefix-1234567890") }.isFailure)
        assertTrue(runCatching { adapter.validateByokKeyJson("gemini", "AIzaSyValidGeminiKey1234567890") }.isSuccess)
        assertTrue(runCatching { adapter.validateByokKeyJson("elevenlabs", "sk_1234567890abcdefghijklmnop") }.isSuccess)

        // LiveVoiceByokSecret.parse delegates to RustWave2LiveVoiceAdapter rules
        assertTrue(LiveVoiceByokSecret.parse(secret, LiveVoiceByokProvider.OPENAI).isSuccess)
        assertTrue(LiveVoiceByokSecret.parse(secret, null).isSuccess)
        val oauthFail = LiveVoiceByokSecret.parse(jwt, LiveVoiceByokProvider.OPENAI).exceptionOrNull()
        assertTrue(oauthFail is LiveVoiceByokValidationError.ConsumerOAuthRejected)
    }

    @Test
    fun liveVoiceAdapter_drivesFullDuplexBargeInBackgroundTeardownAndHttpRoutes() {
        val adapter = RustWave2LiveVoiceAdapter.create("env-mobile-1")

        // Route normalization & targetRef
        val norm = adapter.buildVoiceHttpRequestJson(
            JSONObject().put("kind", "normalize_route").put("path", "/api/voice/live-v2/sessions").toString(),
        )
        assertEquals("/api/speech/live/v2/sessions", JSONObject(norm.payloadJson).getString("path"))
        assertEquals("bot:goat:thread:thr-1", buildLiveV2TargetRef("thr-1", "goat"))
        assertNull(buildLiveV2TargetRef("bad:id", null))

        // Prewarm & transcribe HTTP response parsing
        val prewarm = adapter.parseVoiceHttpResponseJson("voice_prewarm", 200, """{"ok":true,"ready":true}""")
        assertTrue(JSONObject(prewarm.payloadJson).getJSONObject("prewarm").getBoolean("ready"))
        val transcribe = adapter.parseVoiceHttpResponseJson("voice_transcribe", 200, """{"text":"  hello world  "}""")
        assertEquals("hello world", JSONObject(transcribe.payloadJson).getJSONObject("transcript").getString("text"))

        // Full-duplex FSM: Connect -> Listening -> Speaking -> Barge-in -> AppBackgrounded teardown
        adapter.dispatchEventJson(
            JSONObject()
                .put("type", "begin_connect")
                .put("targetRef", "thread:thr_1")
                .put("provider", "gemini")
                .put("voice", "Kore")
                .toString(),
        )
        assertEquals(RustLiveVoiceState.CONNECTING, adapter.state())

        adapter.dispatchEventJson(
            JSONObject()
                .put("type", "session_started")
                .put(
                    "started",
                    JSONObject()
                        .put("sessionId", "sess-ffi-1")
                        .put("epoch", "ep-ffi-1")
                        .put("scopeRevision", 1)
                        .put(
                            "media",
                            JSONObject()
                                .put("kind", "gemini_pcm")
                                .put("format", "pcm16")
                                .put("sampleRateHz", 16000),
                        )
                        .put("expiresAt", 1_900_000_000_000L),
                )
                .toString(),
        )
        val connected = adapter.dispatchEventJson(JSONObject().put("type", "media_connected").toString())
        assertEquals(RustLiveVoiceState.LISTENING, connected.state)

        val speaking = adapter.ingestServerFrame(
            JSONObject()
                .put("v", 2)
                .put("sessionId", "sess-ffi-1")
                .put("epoch", "ep-ffi-1")
                .put("seq", 1)
                .put("scopeRevision", 1)
                .put(
                    "payload",
                    JSONObject()
                        .put("kind", "phase")
                        .put("turnId", "t-1")
                        .put("outputGeneration", "gen-1")
                        .put("input", "listening")
                        .put("output", "playing"),
                )
                .toString(),
            nowMs = 1_000L,
        )
        assertEquals(RustLiveVoiceState.SPEAKING, speaking.state)

        val barge = adapter.triggerBargeIn("user_spoke")
        assertEquals(RustLiveVoiceState.INTERRUPTED, barge.state)
        assertTrue(barge.payloadJson.contains("cut_local_audio"))

        // P1-6: Canonical Rust LiveVoiceEvent transport_dropped transitions to RECONNECTING
        val dropped = adapter.dispatchEventJson(
            JSONObject().put("type", "transport_dropped").put("recoverable", true).put("retryAfterMs", 500).toString(),
        )
        assertEquals(RustLiveVoiceState.RECONNECTING, dropped.state)
        assertTrue(
            "Unknown non-Rust event type must fail closed",
            runCatching { adapter.dispatchEventJson(JSONObject().put("type", "reconnecting").toString()) }.isFailure,
        )

        val bg = adapter.onAppBackgrounded()
        assertEquals(RustLiveVoiceState.ENDED, bg.state)
        assertTrue(bg.payloadJson.contains("teardown_microphone"))
        assertFalse(JSONObject(adapter.snapshotJson().payloadJson).getBoolean("micActive"))
        assertTrue(adapter.revision() >= 5L)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun allRustAdapters_supportBeta7DirectBindSeamWithoutReflection() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val scope = TestScope(dispatcher)
        scope.advanceUntilIdle()

        // Verify factory seams exist and return clean isolated instances
        val filesA = RustFilesStoreAdapter.create()
        val filesB = RustFilesStoreAdapter.create()
        assertTrue(filesA !== filesB)

        val term = RustTerminalStoreAdapter.create()
        assertEquals(0, term.listSessions().size)

        val lv = RustLiveViewStoreAdapter.create("env-test")
        assertEquals(0, lv.sessions().size)

        val bot = RustWave2BotSessionAdapter.create()
        assertEquals(1, bot.schemaVersion())

        val voice = RustWave2LiveVoiceAdapter.create("env-test")
        assertEquals(RustLiveVoiceState.IDLE, voice.state())
        assertEquals(
            LiveV2Offer.GeminiPcm(LiveV2AudioFormat.PCM16, 16_000),
            LiveV2Offer.GeminiPcm(LiveV2AudioFormat.PCM16, 16_000),
        )
    }
}
