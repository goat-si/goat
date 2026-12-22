package si.goat.mobile

import android.graphics.Bitmap
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.features.bots.LiveBotRosterFrames
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.bots.botPlainLine
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotProposal
import si.goat.mobile.features.bots.chat.GoatBotProposalStatus
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.media.studio.MediaDiskLruCache
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.media.studio.botAvatarBitmapCacheKey
import si.goat.mobile.features.media.studio.decodeBoundedAndroidBitmapFromFile
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.media.DecodedMedia
import si.goat.mobile.features.richcontent.media.LocalMediaDecodeDispatcher
import si.goat.mobile.features.richcontent.media.MarkdownImageRef
import si.goat.mobile.features.richcontent.media.MessageAttachmentList
import si.goat.mobile.features.richcontent.media.RichMarkdownImage
import si.goat.mobile.features.richcontent.media.loadAndDecodeMedia
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.liveview.overlay.decodeBase64Strict
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import java.io.ByteArrayOutputStream
import java.io.File
import java.time.Duration
import java.util.concurrent.atomic.AtomicInteger

/**
 * Red-first verification suite for Android-Perf-F (Bots, Images, MediaStudio & Preview Frames):
 * 1. Isolate streaming / composer / nowMillis from GoatBotTranscript.
 * 2. Parallelize 4-RPC bot open waterfall (read_page + list_bot_notes + list_bot_work + list_scheduled_tasks).
 * 3. WhileSubscribed LiveBotRoster + O(B) workspace bot publish in LiveBotRosterFrames.
 * 4. LazyColumn bot roster + hoisted 5x Regex in botPlainLine.
 * 5. Kill 3 sync main-thread BitmapFactory screens (DevicePreviewFrame, RemoteBrowserScreen, BotLibrary).
 * 6. Unified decoded LruCache + disk cache (zero scroll-back re-RPCs, zero LivePenHttp temp-file double I/O,
 *    zero raw ByteArray retention in DecodedMedia.Raster).
 * 7. Draw-phase MediaStudio shimmer & ON_STOP poll pause.
 * 8. Hoist decodeBase64Strict IntArray(128) lookup table out of per-frame call.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class PerfFBotsAndImagesTest {

    private fun mainSource(relativeUnderMobile: String): String {
        val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
        val file = listOf(
            File(relative),
            File("app/$relative"),
            File("apps/mobile-android/app/$relative"),
        ).firstOrNull { it.isFile } ?: error("Missing source file: $relative")
        return file.readText()
    }

    private fun samplePngBytes(w: Int = 8, h: Int = 8): ByteArray {
        val bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
        val out = ByteArrayOutputStream()
        bmp.compress(Bitmap.CompressFormat.PNG, 100, out)
        bmp.recycle()
        return out.toByteArray()
    }

    @Test
    fun perfF_1_isolateComposerAndNowMillisFromGoatBotTranscriptRows() = runTest {
        var nowMs = 1_770_000_000_000L
        val seedEntries = listOf(
            GoatBotEntry.User("u-1", "Hello bot", nowMs - 10_000L, GoatBotDelivery.SENT),
            GoatBotEntry.Bot("b-1", "Hi there!", nowMs - 5_000L),
        )
        val service = PreviewGoatBotFullService(
            initial = GoatBotFullSnapshot(
                botName = "GOAT",
                machineName = "Mac Studio",
                isOnline = true,
                entries = seedEntries,
                routines = emptyList(),
            ),
        )
        val vm = GoatBotFullViewModel(service = service, clock = { nowMs })
        vm.load()
        advanceTimeBy(100)
        runCurrent()

        val rowsBefore = vm.uiState.value.rows
        val transcriptBefore = vm.transcriptState.value
        assertTrue("Expected non-empty rows after load", rowsBefore.isNotEmpty())

        // Typing into the composer while wall clock ticks forward must NOT rebuild timeline rows
        // or mutate transcriptState.
        nowMs += 5_000L
        vm.updateComposer("typing fast")
        nowMs += 5_000L
        vm.updateComposer("typing faster")
        val rowsAfter = vm.uiState.value.rows
        assertSame(
            "Composer keystrokes and sub-day clock ticks must reuse identical rows reference",
            rowsBefore,
            rowsAfter,
        )
        assertEquals(transcriptBefore, vm.transcriptState.value)

        // Streaming delta updates must isolate into streamingEntry without changing transcriptState.
        val streamingSnap1 = GoatBotFullSnapshot(
            botName = "GOAT",
            machineName = "Mac Studio",
            isOnline = true,
            entries = seedEntries + GoatBotEntry.Bot("streaming-thr-1", "Hel", nowMs + 100L),
            routines = emptyList(),
        )
        val streamingSnap2 = streamingSnap1.copy(
            entries = seedEntries + GoatBotEntry.Bot("streaming-thr-1", "Hello world", nowMs + 200L),
        )
        val streamSvc = object : si.goat.mobile.features.bots.chat.GoatBotFullService by PreviewGoatBotFullService(streamingSnap1) {
            var current = streamingSnap1
            override suspend fun loadSnapshot() = M4CResult.Success(current)
            override suspend fun refreshFromLocalState() = M4CResult.Success(current)
        }
        val streamVm = GoatBotFullViewModel(service = streamSvc, clock = { nowMs })
        streamVm.load()
        advanceTimeBy(50)
        runCurrent()
        val settledAtToken1 = streamVm.transcriptState.value
        assertEquals("Hel", streamVm.streamingEntry.value?.text)

        streamSvc.current = streamingSnap2
        streamVm.load()
        advanceTimeBy(50)
        runCurrent()
        assertEquals("Hello world", streamVm.streamingEntry.value?.text)
        assertEquals(
            "Token deltas in streaming entry must not invalidate settled transcriptState",
            settledAtToken1,
            streamVm.transcriptState.value,
        )

        val chatSrc = mainSource("features/bots/chat/GoatBotChatScreen.kt")
        assertFalse(
            "GoatBotTranscript must not take the entire GoatBotFullUiState (leaks composer/streaming/nowMillis)",
            Regex("""private\s+fun\s+GoatBotTranscript\s*\([^)]*\bstate:\s*GoatBotFullUiState\b""").containsMatchIn(chatSrc),
        )

        // Exact proposal expiry semantics without wall-clock churn: a proposal expired 500 ms ago
        // must evaluate as expired (not floored down to the prior minute), and ticks before expiry
        // must not mutate transcriptState.
        val expiryMs = 1_770_000_120_500L
        val proposal = GoatBotProposal(
            proposalId = "prop-1",
            name = "Nightly check",
            purpose = "Summarize PRs",
            why = "Save time",
            instructions = "Check open PRs",
            status = GoatBotProposalStatus.PENDING,
            expiresAtMillis = expiryMs,
        )
        var propClock = expiryMs - 10_000L
        val propSnap = GoatBotFullSnapshot(
            botName = "GOAT",
            machineName = "Mac Studio",
            isOnline = true,
            entries = listOf(GoatBotEntry.Proposal("p-1", propClock - 1_000L, proposal)),
            routines = emptyList(),
        )
        val propVm = GoatBotFullViewModel(service = PreviewGoatBotFullService(propSnap), clock = { propClock })
        propVm.load()
        advanceTimeBy(50)
        runCurrent()
        val openTranscript = propVm.transcriptState.value
        assertTrue("Proposal must be open before expiry", proposal.isOpen(openTranscript.proposalNowMillis))

        propClock = expiryMs - 1_000L
        propVm.load()
        advanceTimeBy(50)
        runCurrent()
        assertEquals(
            "Sub-expiry wall-clock ticks must not churn transcriptState",
            openTranscript,
            propVm.transcriptState.value,
        )

        propClock = expiryMs + 500L
        propVm.load()
        advanceTimeBy(50)
        runCurrent()
        assertFalse(
            "Proposal expired 500ms ago must evaluate as expired immediately (never floored to previous minute)",
            proposal.isOpen(propVm.transcriptState.value.proposalNowMillis),
        )
    }

    @Test
    fun perfF_2_parallelizeFourRpcBotOpenWaterfall() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            ioDispatcher = dispatcher,
        )
        val envId = "env-hub-1"
        val socketId = "pen-$envId-1"
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", envId)
                .put("label", "Mac Studio")
                .put("scopes", JSONArray().put("orchestration:operate").put("orchestration:read"))
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "cards-1")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT")
                        .put("sessionThreadId", "thr-bot-main")
                        .put("face", JSONObject().put("shape", "goat").put("goat", true)),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            envId,
            socketId,
            JSONObject().put("type", "cards_caught_up").put("subId", "cards-1").toString(),
        )
        runCurrent()

        // Leave rpcResponder = null so RPCs remain in-flight until we explicitly resolve them.
        bridge.sentRpcs.clear()
        val svc = live.goatBotFull(botId = null, rosterEnvironmentId = envId)
        val loadDeferred = async { svc.loadSnapshot() }
        runCurrent()

        val inFlightMethods = bridge.sentRpcs.map { it.method }.toSet()
        val expected = setOf("read_page", "list_bot_notes", "list_bot_work", "list_scheduled_tasks")
        assertEquals(
            "All 4 bot-open RPCs must be dispatched concurrently before any single RPC resolves (inFlight=$inFlightMethods)",
            expected,
            inFlightMethods.intersect(expected),
        )

        // Resolve all 4 in-flight RPCs and verify loadSnapshot completes cleanly.
        for (rpc in bridge.sentRpcs.toList()) {
            val payload = when (rpc.method) {
                "read_page" -> JSONObject().put("lines", JSONArray()).toString()
                "list_bot_notes" -> JSONObject().put(
                    "notes",
                    JSONArray().put(JSONObject().put("id", "n1").put("text", "Remember style")),
                ).toString()
                "list_bot_work" -> JSONObject().put(
                    "tasks",
                    JSONArray().put(JSONObject().put("taskId", "t1").put("title", "Build APK").put("done", false)),
                ).toString()
                "list_scheduled_tasks" -> JSONObject().put(
                    "tasks",
                    JSONArray().put(JSONObject().put("id", "r1").put("title", "Morning brief").put("prompt", "Brief me")),
                ).toString()
                else -> JSONObject().put("ok", true).toString()
            }
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                    environmentId = rpc.environmentId,
                    requestId = rpc.requestId,
                    method = rpc.method,
                    ok = true,
                    resultJson = payload,
                ),
            )
        }
        runCurrent()

        val result = loadDeferred.await() as M4CResult.Success
        assertEquals(1, result.value.memoryNotes.size)
        assertEquals(1, result.value.workTasks.size)
        assertEquals(1, result.value.routines.size)
    }

    @Test
    fun perfF_3_liveBotRosterWhileSubscribedAndLinearPublish() = runTest {
        val workspace = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected,
                activeEnvironmentName = null,
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
            ),
        )
        val frames = LiveBotRosterFrames(workspace)
        val emissions = AtomicInteger(0)
        val collectJob = launch(UnconfinedTestDispatcher(testScheduler)) {
            workspace.collect { emissions.incrementAndGet() }
        }
        // Reset after initial StateFlow emission.
        emissions.set(0)

        frames.connect("env-1", "sock-1", "Mac Studio")
        frames.accept("env-1", "sock-1", JSONObject("""{"type":"phone_hello","scopes":["orchestration:operate"]}"""))
        frames.accept("env-1", "sock-1", JSONObject("""{"type":"cards_reset","subId":"sub-1"}"""))
        for (i in 0 until 50) {
            frames.accept(
                "env-1",
                "sock-1",
                JSONObject(
                    """{"type":"bot_changed","subId":"sub-1","bot":{"botId":"bot-$i","role":"${if (i == 0) "main" else "member"}","name":"Bot $i","sessionThreadId":"thr-$i","face":{"shape":"round"}}}""",
                ),
            )
        }
        val emissionsBeforeCaughtUp = emissions.get()
        frames.accept("env-1", "sock-1", JSONObject("""{"type":"cards_caught_up","subId":"sub-1"}"""))
        collectJob.cancel()

        // Bots show as they arrive, so one slow computer cannot hold back the roster (Beta10RealPhoneFixesTest bug2).
        assertEquals("Each arriving bot publishes once", 50, emissionsBeforeCaughtUp)
        assertEquals(50, workspace.value.bots.size)
        assertEquals("cards_caught_up publishes nothing when no bot changed", 50, emissions.get())

        val rosterSrc = mainSource("features/bots/LiveBotRoster.kt")
        assertTrue(
            "LiveBotRoster.botRoster must use SharingStarted.WhileSubscribed",
            rosterSrc.contains("SharingStarted.WhileSubscribed"),
        )
        assertFalse(
            "LiveBotRoster.botRoster must not use SharingStarted.Eagerly",
            rosterSrc.contains("SharingStarted.Eagerly"),
        )
    }

    @Test
    fun perfF_4_botsRosterUsesLazyColumnAndHoistsFiveRegexes() {
        val sample = "```kotlin\nval x = 1\n```\n## **Hello** [GOAT](https://goat.si) | `world`"
        assertEquals("val x = 1 Hello GOAT world", botPlainLine(sample))
        assertEquals("Quoted line", botPlainLine("> Quoted line"))
        assertEquals("Item one", botPlainLine("- Item one"))

        val modelsSrc = mainSource("features/bots/BotRosterModels.kt")
        val botPlainBody = modelsSrc.substringAfter("fun botPlainLine(").substringBefore("fun generatedBotName(")
        assertFalse(
            "botPlainLine must hoist all 5 Regex instances instead of compiling Regex(...) per call",
            botPlainBody.contains("Regex("),
        )

        val botsScreenSrc = mainSource("features/bots/tab/BotsScreen.kt")
        assertTrue(
            "BotsScreen must virtualize roster with LazyColumn",
            botsScreenSrc.contains("LazyColumn("),
        )
        assertFalse(
            "BotsScreen must not eagerly lay out all bots in Column.verticalScroll",
            botsScreenSrc.contains(".verticalScroll("),
        )
    }

    @Test
    fun perfF_5_noSyncMainThreadBitmapFactoryOnPreviewBrowserOrLibrary() {
        val files = listOf(
            "features/liveview/devicepreview/DevicePreviewFrame.kt",
            "features/liveview/remotebrowser/RemoteBrowserScreen.kt",
            "features/library/memory/BotLibrary.kt",
        )
        val syncDecodeInRemember = Regex("""remember\s*\([^)]*\)\s*\{[^}]*BitmapFactory\.decodeByteArray""", RegexOption.DOT_MATCHES_ALL)
        for (path in files) {
            val src = mainSource(path)
            assertFalse(
                "$path must not call BitmapFactory.decodeByteArray synchronously inside remember(...)",
                syncDecodeInRemember.containsMatchIn(src),
            )
        }
    }

    @Test
    fun perfF_6_unifiedCacheStopsScrollBackReRpcsAndDropsRawBytes() {
        UnifiedMediaCache.clearAll()
        val png = samplePngBytes(16, 16)
        val attachmentLoads = AtomicInteger(0)
        val markdownLoads = AtomicInteger(0)
        val host = object : GoatRichContentHost {
            override suspend fun loadThreadAttachment(
                environmentId: String,
                threadId: String?,
                attachmentId: String,
            ): HostCallResult<HostMediaPayload> {
                attachmentLoads.incrementAndGet()
                return HostCallResult.Success(HostMediaPayload("photo.png", "image/png", png))
            }

            override suspend fun loadThreadImage(
                environmentId: String,
                threadId: String?,
                source: String,
            ): HostCallResult<HostMediaPayload> {
                markdownLoads.incrementAndGet()
                return HostCallResult.Success(HostMediaPayload("diagram.png", "image/png", png))
            }
        }
        val scope = RichContentScope(
            environmentId = "env-perf-f",
            machineLabel = "Mac Studio",
            threadId = "thr-perf-f",
            host = host,
        )
        val attachment = MessageAttachmentRef(
            attachmentId = "att-scrollback-1",
            name = "photo.png",
            mimeType = "image/png",
            sizeBytes = png.size.toLong(),
        )
        val mdRef = MarkdownImageRef(source = "/api/assets/tok/diagram.png", alt = "Diagram", title = null)

        var mounted by mutableStateOf(true)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val composeHost = IsolatedComposeHost(controller.get())
        try {
            composeHost.setContent {
                GoatNativeTheme {
                    CompositionLocalProvider(
                        LocalRichContentScope provides scope,
                        LocalMediaDecodeDispatcher provides Dispatchers.Unconfined,
                    ) {
                        Column {
                            if (mounted) {
                                MessageAttachmentList(attachments = listOf(attachment))
                                RichMarkdownImage(image = mdRef)
                            }
                        }
                    }
                }
            }
            composeHost.pumpFrames(8)
            assertEquals(1, attachmentLoads.get())
            assertEquals(1, markdownLoads.get())

            // Simulate LazyColumn scroll-off and scroll-back.
            mounted = false
            composeHost.pumpFrames(6)

            mounted = true
            composeHost.pumpFrames(8)

            assertEquals("Scroll-back must hit unified cache without re-fetching attachment RPC", 1, attachmentLoads.get())
            assertEquals("Scroll-back must hit unified cache without re-fetching markdown image RPC", 1, markdownLoads.get())
        } finally {
            composeHost.close()
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idle()
        }

        // Avatar cache keys must separate decode size buckets and isolate per-ViewModel loaders.
        val smallKey = botAvatarBitmapCacheKey("env-1", "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png", 64)
        val largeKey = botAvatarBitmapCacheKey("env-1", "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png", 192)
        assertFalse("Small and large avatar sizes must not share one L1 cache key", smallKey == largeKey)
        val sheetSrc = mainSource("features/bots/chat/GoatBotHomeSheet.kt")
        assertTrue(
            "GoatBotFaceMark must scope cache key by loader identity (not FunctionReference.hashCode)",
            sheetSrc.contains("System.identityHashCode(loadAvatarImage)"),
        )

        // Verify DecodedMedia.Raster does not retain raw ByteArray fields on the data class when decoded via loadAndDecodeMedia.
        val gallerySrc = mainSource("features/richcontent/media/MediaImageGalleryDialog.kt")
        val rasterDecl = gallerySrc.substringAfter("data class Raster(").substringBefore(") : DecodedMedia")
        assertFalse(
            "DecodedMedia.Raster must not retain raw bytes: ByteArray property in memory",
            Regex("""\bval\s+bytes\s*:\s*ByteArray\b""").containsMatchIn(rasterDecl),
        )

        // Verify LivePenHttp.fetchToFile writes directly into the destination sink file with zero temp-file double I/O.
        val penHttpSrc = mainSource("core/ffi/LivePenHttp.kt")
        assertTrue(
            "LivePenHttp must support direct fetchToFile without temp-file double I/O",
            penHttpSrc.contains("fun fetchToFile("),
        )
        runBlocking {
            val cacheDir = kotlin.io.path.createTempDirectory("perf-f-disk-cache").toFile()
            try {
                val diskCache = MediaDiskLruCache(cacheDir, maxDiskBytes = 1024L * 1024L, maxEntries = 16)
                val stageFile = diskCache.prepareStagingFile("att-direct-1")
                val pairedHost = PersistedPairedHost(
                    environmentId = "env-direct",
                    label = "Mac Studio",
                    nodeId = "node-1",
                    remoteNoisePubB64 = "pub",
                    deviceId = "dev-1",
                    relays = listOf("wss://relay.example"),
                    direct = emptyList(),
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                )
                var capturedSinkPath: String? = null
                val penHttp = LivePenHttp(
                    channel = PenChannel.DEV,
                    hostFor = { id -> if (id == "env-direct") pairedHost else null },
                    identityFor = { PenPhoneIdentityRecord("phone-1", "p", "s", "k") },
                    socketFor = { "sock-1" },
                    ioDispatcher = Dispatchers.Unconfined,
                    execute = { req, _ ->
                        capturedSinkPath = req.getString("sinkPath")
                        File(capturedSinkPath!!).writeBytes(png)
                        JSONObject().put("status", 200).put("contentType", "image/png").put("bytesWritten", png.size)
                    },
                )
                val mime = penHttp.fetchToFile("env-direct", "/api/assets/tok/img.png", stageFile)
                assertEquals("image/png", mime)
                assertEquals("Pen HTTP must write directly to staging file (zero temp double I/O)", stageFile.absolutePath, capturedSinkPath)
                val committed = diskCache.commitStagingFile("att-direct-1", stageFile, mimeType = mime, name = "img.png")
                assertNotNull(committed)
                assertFalse("Staging file must be atomically renamed into cache entry", stageFile.exists())
                val fromDisk = decodeBoundedAndroidBitmapFromFile(committed!!)
                assertNotNull("Committed disk cache file must decode directly via decodeFile", fromDisk)
                fromDisk!!.recycle()
            } finally {
                cacheDir.deleteRecursively()
            }

            // Sanity: loadAndDecodeMedia produces DecodedMedia.Raster without retaining raw ByteArray in memory.
            val decoded = loadAndDecodeMedia("shot.png", "image/png", dispatcher = Dispatchers.Unconfined) {
                HostCallResult.Success(HostMediaPayload("shot.png", "image/png", png))
            }
            assertTrue(decoded is DecodedMedia.Raster)
            val raster = decoded as DecodedMedia.Raster
            assertFalse("DecodedMedia.Raster must not retain raw ByteArray in RAM", raster.hasRetainedRawBytes())
            assertTrue("Lazy bytes accessor must still yield PNG bytes for share/copy actions", raster.bytes.isNotEmpty())
            raster.bitmap.recycle()
        }
        UnifiedMediaCache.clearAll()
    }

    @Test
    fun perfF_7_mediaStudioDrawPhaseShimmerAndOnStopPollPause() {
        val tilesSrc = mainSource("features/media/studio/MediaStudioTiles.kt")
        assertTrue(
            "MediaStudioTiles shimmer must read animated alpha in draw phase (drawBehind / graphicsLayer)",
            tilesSrc.contains("drawBehind"),
        )
        assertFalse(
            "MediaStudioTiles must not return raw Float from rememberShimmerAlpha() and recompose on every frame",
            tilesSrc.contains("private fun rememberShimmerAlpha(): Float"),
        )

        val screenSrc = mainSource("features/media/studio/MediaStudioScreen.kt")
        assertTrue(
            "MediaStudioScreen polling must pause on ON_STOP via repeatOnLifecycle(Lifecycle.State.STARTED)",
            screenSrc.contains("repeatOnLifecycle(Lifecycle.State.STARTED)"),
        )
    }

    @Test
    fun perfF_8_decodeBase64StrictHoistsLookupTable() {
        val waveSrc = mainSource("features/liveview/overlay/LiveWave11FServices.kt")
        val fnBody = waveSrc.substringAfter("fun decodeBase64Strict(").substringBefore("private class LiveWave11FThreadServices")
        assertFalse(
            "decodeBase64Strict must not allocate IntArray(128) on every preview frame",
            fnBody.contains("IntArray(128)"),
        )
        assertArrayEquals("hello world".toByteArray(), decodeBase64Strict("aGVsbG8gd29ybGQ="))
        assertArrayEquals("hello world".toByteArray(), decodeBase64Strict(" aGVs\nbG8g d29ybGQ= "))
        assertArrayEquals(byteArrayOf(0xFB.toByte(), 0xFF.toByte(), 0xBF.toByte()), decodeBase64Strict("-_-_"))
        assertNull(decodeBase64Strict(""))
        assertNull(decodeBase64Strict("abcde"))
        assertNull(decodeBase64Strict("!!!!"))
    }

    private class IsolatedComposeHost(val activity: ComponentActivity) {
        private val frameClock = BroadcastFrameClock()
        private val parentJob = Job()
        private val scope = CoroutineScope(parentJob + Dispatchers.Unconfined + frameClock)
        private val recomposer = Recomposer(scope.coroutineContext)
        private var frameTimeNanos = 0L

        init {
            scope.launch(start = CoroutineStart.UNDISPATCHED) {
                recomposer.runRecomposeAndApplyChanges()
            }
        }

        fun setContent(content: @Composable () -> Unit) {
            val view = ComposeView(activity).apply {
                setParentCompositionContext(recomposer)
                setContent(content)
            }
            activity.setContentView(view)
            pumpFrames()
        }

        fun pumpFrames(count: Int = 6) {
            val looper = shadowOf(Looper.getMainLooper())
            repeat(count) {
                Snapshot.sendApplyNotifications()
                frameTimeNanos += 16_000_000L
                frameClock.sendFrame(frameTimeNanos)
                looper.idle()
            }
        }

        fun close() {
            recomposer.cancel()
            parentJob.cancel()
        }
    }
}
