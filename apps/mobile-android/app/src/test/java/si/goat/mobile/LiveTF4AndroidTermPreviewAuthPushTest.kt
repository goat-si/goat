package si.goat.mobile

import si.goat.mobile.testsupport.InMemorySecretStore
import android.app.Application
import android.app.NotificationManager
import android.content.Context
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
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
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.core.auth.CloudAuthHttpTransport
import si.goat.mobile.core.auth.CloudHttpResponse
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.DEVICE_ROUTE_MISSING
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.push.LivePushGateway
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.core.auth.MobileOAuthContract
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.auth.OAuthCallbackClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.push.PhoneAlertGroups
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.push.PushRegistrationClient
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.pairing.pairing.AccountBrowserFlow
import si.goat.mobile.features.pairing.pairing.AccountSessionStatus
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.library.projects.ApproveQrPayload
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.CloudAccountStatus
import si.goat.mobile.features.library.projects.MeshApprovalRequest
import si.goat.mobile.features.library.projects.TempWebApprovalRequest
import si.goat.mobile.features.library.projects.TempWebGrant
import si.goat.mobile.features.liveview.devicepreview.DeviceHardwareButton
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabOwner
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTab
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.richcontent.markdown.InlineMarkdownColors
import si.goat.mobile.features.richcontent.markdown.LINK_TAG
import si.goat.mobile.features.richcontent.markdown.inlineMarkdown
import si.goat.mobile.features.devtools.terminal.TerminalAnsiParser
import si.goat.mobile.features.devtools.terminal.TerminalViewModel
import si.goat.mobile.features.liveview.overlay.liveWave11FServices
import java.net.URI
import java.net.URLDecoder
import java.security.MessageDigest
import java.util.Base64
import si.goat.mobile.app.CutoverMigrationState

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = Application::class)
class LiveTF4AndroidTermPreviewAuthPushTest {

    private val context = ApplicationProvider.getApplicationContext<Context>()


    private fun seedPairedHost(store: InMemorySecretStore, envId: String = "env-1", nodeId: String = "node-1") {
        val hosts = JSONArray().put(
            JSONObject()
                .put("environmentId", envId)
                .put("label", "Mac Studio")
                .put("nodeId", nodeId)
                .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 }))
                .put("deviceId", "phone-dev-1")
                .put("relays", JSONArray().put("wss://relay.example"))
                .put("direct", JSONArray()),
        )
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, hosts.toString())
    }

    private fun pubKeyHash(signPub: String, noisePub: String): String {
        val sign = ApprovalCodec.decode(signPub)
        val noise = ApprovalCodec.decode(noisePub)
        val input = ByteArray(65)
        sign.copyInto(input, 0)
        input[32] = 0
        noise.copyInto(input, 33)
        return ApprovalCodec.encode(MessageDigest.getInstance("SHA-256").digest(input))
    }

    // ---- 1. Terminal Live WS, VT100/PTY Parity & ThreadsTerminalClient ----

    @Before
    fun forgetEarlierAlerts() = PhoneAlertGroups.forgetForTests()

    @Test
    fun liveAndCutoverGatedClientsImplementThreadsTerminalClientAndLoadTerminals() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { sent ->
            if (sent.method == "terminal_list") {
                true to JSONObject().put(
                    "terminals",
                    JSONArray().put(
                        JSONObject()
                            .put("terminalId", "term-live-1")
                            .put("threadId", "t-1")
                            .put("title", "zsh · goat")
                            .put("cwd", "/Users/jun/goat")
                            .put("status", "running")
                            .put("needsYou", true)
                            .put("programState", "blocked")
                            .put("programStateMessage", "Awaiting confirmation"),
                    ),
                ).toString()
            } else {
                true to "{}"
            }
        }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            alertContext = context,
        )
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        assertNotNull("LiveGoatCoreClient must implement ThreadsTerminalClient", live as? ThreadsTerminalClient)
        assertNotNull("CutoverGatedGoatCoreClient must implement ThreadsTerminalClient", gated as? ThreadsTerminalClient)
        assertNotNull("CutoverGatedGoatCoreClient must implement LiveTerminalStreamClient", gated as? LiveTerminalStreamClient)

        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"card_changed","card":{"id":"t-1","title":"Build","canOpenTerminal":true,"status":"idle"}}""")
        advanceUntilIdle()

        val result = (gated as ThreadsTerminalClient).loadThreadsTerminals()
        assertTrue("loadThreadsTerminals must succeed", result is CoreValueResult.Success)
        val summaries = (result as CoreValueResult.Success).value
        assertEquals(1, summaries.size)
        assertEquals("term-live-1", summaries[0].sessionId)
        assertEquals("env-1", summaries[0].environmentId)
        assertTrue(summaries[0].needsYou)
        assertEquals("blocked", summaries[0].programState)
    }

    @Test
    fun terminalWsFramesVt100CarriageReturnAndResizeRpcUpdateTerminalViewModelLive() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { sent ->
            if (sent.method == "terminal_list") {
                true to JSONObject().put(
                    "terminals",
                    JSONArray().put(
                        JSONObject()
                            .put("terminalId", "term-1")
                            .put("threadId", "t-1")
                            .put("title", "zsh")
                            .put("cwd", "/srv/goat")
                            .put("status", "starting"),
                    ),
                ).toString()
            } else {
                true to "{}"
            }
        }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            alertContext = context,
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        runCurrent()

        val vm = TerminalViewModel(threadId = "env-1::t-1", coreClient = live, scope = backgroundScope)
        vm.load()
        runCurrent()

        assertEquals(1, vm.uiState.value.sessions.size)
        assertEquals("term-1", vm.uiState.value.activeSession?.sessionId)

        // 1) terminal_output with ANSI SGR + split \r carriage return overwrite
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "terminal_output")
                .put("subId", "sub-t")
                .put("terminalId", "term-1")
                .put("cursor", JSONObject().put("epoch", 2).put("byteOffset", 32))
                .put("data", "\u001B[32mBuilding 10%\u001B[0m\r")
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "terminal_output")
                .put("subId", "sub-t")
                .put("terminalId", "term-1")
                .put("cursor", JSONObject().put("epoch", 2).put("position", 64))
                .put("data", "\u001B[32mBuilding 100%\u001B[0m\nDone\n")
                .toString(),
        )
        runCurrent()

        val lines = vm.uiState.value.activeSession?.outputLines.orEmpty()
        assertEquals(2, lines.size)
        assertEquals("Building 100%", TerminalAnsiParser.stripAnsi(lines[0].text))
        assertEquals("Done", TerminalAnsiParser.stripAnsi(lines[1].text))
        assertEquals(TerminalStatus.RUNNING, vm.uiState.value.activeSession?.status)
        assertEquals(2L, vm.uiState.value.activeSession?.cursor?.epoch)
        assertEquals(64L, vm.uiState.value.activeSession?.cursor?.byteOffset)

        // Sending input preserves existing scrollback output instead of wiping it!
        vm.updateCommandInput("ls")
        vm.submitCommand()
        runCurrent()
        assertEquals(2, vm.uiState.value.activeSession?.outputLines?.size)
        assertTrue(
            bridge.sentRawTextFrames.any { (_, raw) ->
                val obj = JSONObject(raw)
                obj.optString("type") == "terminal_input" && obj.optString("terminalId") == "term-1" && obj.optString("data") == "ls\r"
            },
        )

        // 2) terminal_resize RPC from viewport resize
        vm.resizeActiveSession(cols = 112, rows = 36)
        advanceTimeBy(200L)
        runCurrent()
        assertTrue(
            bridge.sentRawTextFrames.any { (_, raw) ->
                val obj = JSONObject(raw)
                obj.optString("type") == "terminal_resize" &&
                    obj.optString("terminalId") == "term-1" &&
                    obj.optInt("cols") == 112 &&
                    obj.optInt("rows") == 36
            },
        )
        assertEquals(112, vm.uiState.value.activeSession?.dimensions?.cols)
        assertEquals(36, vm.uiState.value.activeSession?.dimensions?.rows)

        // 3) terminal_resized frame from host
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"terminal_resized","subId":"sub-t","terminalId":"term-1","cols":132,"rows":40,"leads":true}""")
        runCurrent()
        assertEquals(132, vm.uiState.value.activeSession?.dimensions?.cols)
        assertEquals(40, vm.uiState.value.activeSession?.dimensions?.rows)

        // 4) terminal_status frame
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"terminal_status","subId":"sub-t","terminalId":"term-1","status":"reconnecting","live":false}""")
        runCurrent()
        assertEquals(TerminalStatus.RECONNECTING, vm.uiState.value.activeSession?.status)

        // 5) terminal_exited frame
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"terminal_exited","subId":"sub-t","terminalId":"term-1","reason":"exited","exitCode":0}""")
        runCurrent()
        assertEquals(TerminalStatus.EXITED, vm.uiState.value.activeSession?.status)
        assertEquals(0, vm.uiState.value.activeSession?.exitCode)
    }

    // ---- 2. Live Browser & Device Preview ----

    @Test
    fun liveRemoteBrowserPreviewReceivesIncomingPreviewFramesAndControlUpdates() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge().apply { numbersSubscriptions = true }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            alertContext = context,
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        runCurrent()

        val services = liveWave11FServices(live)
        val browserSource = services.remoteBrowserSource!!
        val vm = RemoteBrowserViewModel(
            client = browserSource.client,
            initialControl = RemoteBrowserControlState(
                threadId = "env-1::t-1",
                surface = RemoteBrowserSurface.BROWSER,
            ),
        )
        val handle = browserSource.connect("env-1::t-1", vm)
        try {
            val sub = bridge.sentSubscriptions.last { it.topic == "subscribe_preview_frames" }
            val subParams = JSONObject(sub.paramsJson!!)
            assertFalse("subscribe_preview_frames params must NOT contain reserved key 'subId'", subParams.has("subId"))
            assertEquals("t-1", subParams.getString("threadId"))
            assertEquals("browser", subParams.getString("surface"))
            val assignedSubId = "sub-${bridge.sentSubscriptions.indexOf(sub) + 1}"
            val jpegBytes = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0x01, 0x02)
            val jpegB64 = Base64.getEncoder().encodeToString(jpegBytes)
            fun preview(socket: String, subId: String, event: JSONObject) =
                bridge.emitInboundFrame("env-1", socket, JSONObject().put("type", "preview_frame").put("subId", subId).put("threadId", "t-1").put("event", event).toString())
            fun picture(seq: Int) = JSONObject().put("type", "frame").put("seq", seq).put("width", 320).put("height", 240)
                .put("viewportWidth", 1280).put("viewportHeight", 960).put("mime", "image/jpeg").put("data", jpegB64)
                .put("cursor", JSONObject().put("windowId", 1).put("point", JSONObject().put("fx", 0.5).put("fy", 0.25)).put("phase", "acting"))
            preview("sock-1", assignedSubId, picture(7))
            val image = vm.uiState.value.frame
            assertNotNull("preview_frame must populate RemoteBrowserViewModel.frame", image)
            assertEquals(7L, image?.seq)
            assertEquals(320, image?.width)
            assertEquals(240, image?.height)
            assertEquals(1280, image?.viewportWidth)
            assertTrue(jpegBytes.contentEquals(image!!.bytes))
            assertEquals(0.5, image.cursor!!.fx, 0.0001)
            assertEquals(0.25, image.cursor!!.fy, 0.0001)
            assertEquals("acting", image.cursor!!.phase)

            // Another machine goes away. A page at rest is not sent again, so its picture has to stay.
            bridge.emitInboundFrame("env-2", "sock-2", """{"type":"phone_hello","environmentId":"env-2","label":"Mini"}""")
            runCurrent()
            assertTrue(live.workspace.value.hosts.any { it.id == "env-2" && it.isOnline })
            bridge.emitChange(NativeClientChange(NativeChangeKind.SOCKET_STATE_CHANGED, "env-2", socketId = "sock-2", connected = false, closeCode = 1006, revision = 9L))
            runCurrent()
            assertFalse(live.workspace.value.hosts.any { it.id == "env-2" && it.isOnline })
            assertEquals(7L, vm.uiState.value.frame?.seq)

            // live_view_control_changed updates controller state
            val control = JSONObject().put("threadId", "t-1").put("controller", "you").put("canOperate", true).put("generation", 4)
            bridge.emitInboundFrame("env-1", "sock-1", JSONObject().put("type", "live_view_control_changed").put("control", control).toString())
            assertEquals(RemoteBrowserController.YOU, vm.uiState.value.control.controller)
            assertEquals(4L, vm.uiState.value.control.generation)

            // unavailable event clears frame and records reason
            preview("sock-1", assignedSubId, JSONObject().put("type", "unavailable").put("reason", "privacy_curtain"))
            assertNull(vm.uiState.value.frame)
            assertEquals("privacy_curtain", vm.uiState.value.streamUnavailableReason)

            // A second connection takes the place of the first without a break. The view goes on with one stream over the new one.
            bridge.emitChange(NativeClientChange(NativeChangeKind.SOCKET_STATE_CHANGED, "env-1", socketId = "sock-4", connected = true, revision = 10L))
            runCurrent()
            assertTrue(bridge.closedSocketIds.any { it.first == "sock-1" } && live.workspace.value.hosts.any { it.id == "env-1" && it.isOnline })
            val taken = bridge.sentSubscriptions.withIndex().filter { it.value.topic == "subscribe_preview_frames" }
            assertEquals(listOf("sock-1", "sock-4"), taken.map { it.value.socketId })
            assertEquals(listOf("sub-${taken.last().index + 1}"), taken.map { "sub-${it.index + 1}" } - bridge.unsubscribedIds.toSet())
            preview("sock-4", "sub-${taken.last().index + 1}", picture(8))
            assertEquals(8L, vm.uiState.value.frame?.seq)

            // Its own machine goes away and comes back on a new connection.
            bridge.emitChange(NativeClientChange(NativeChangeKind.SOCKET_STATE_CHANGED, "env-1", socketId = "sock-4", connected = false, closeCode = 1006, revision = 11L))
            runCurrent()
            assertEquals("disconnected", vm.uiState.value.streamUnavailableReason)
            bridge.emitInboundFrame("env-1", "sock-3", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
            runCurrent()

            // Another one takes over while the stream of a newly picked tab is asked for.
            vm.onTabs(listOf("tab-1", "tab-2").map { RemoteBrowserTab(it, RemoteBrowserTabOwner.AGENT) }, ownersReady = true)
            runCurrent()
            bridge.onSubscribe = {
                bridge.onSubscribe = null
                LiveGoatCoreClientRuntimeSocketLifecycle.attachCurrent(live.runtime, "env-1", "sock-5", 0L) // At once, not queued.
            }
            vm.selectTab("tab-2")
            runCurrent()
        } finally {
            handle.close()
        }
        val streams = bridge.sentSubscriptions.withIndex().filter { it.value.topic == "subscribe_preview_frames" }
        assertEquals(listOf("sock-3", "sock-5"), streams.takeLast(2).map { it.value.socketId })
        assertEquals("a stream still runs", emptyList<String>(), streams.map { "sub-${it.index + 1}" } - bridge.unsubscribedIds.toSet())
        assertTrue(bridge.sentRawTextFrames.any { (socket, raw) -> socket == "sock-5" && JSONObject(raw).optString("type") == "unsubscribe" })
    }

    @Test
    fun liveDevicePreviewSourcePopulatesDevicesAndPollsScreenshotsOverPenHttp() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedPairedHost(store, envId = "env-1", nodeId = "node-1")

        // Minimal valid PNG header carrying 120x260 dimensions in IHDR
        val pngBytes = byteArrayOf(
            0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
            0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
            0x00, 0x00, 0x00, 120, 0x00, 0x00, 0x01, 0x04, // width=120, height=260
        )
        val penCalls = mutableListOf<Triple<String, String, String>>()
        val penExecutor: suspend (JSONObject, ByteArray?) -> JSONObject = { req, bodyBytes ->
            val path = req.getString("path")
            val nodeId = req.getString("nodeId")
            val bodyStr = bodyBytes?.toString(Charsets.UTF_8).orEmpty()
            penCalls.add(Triple(nodeId, path, bodyStr))
            val sink = req.optString("sinkPath")
            when {
                path == "/api/device/state" -> {
                    if (sink.isNotBlank()) {
                        java.io.File(sink).writeText(
                            JSONObject()
                                .put("supportsHostRetry", true)
                                .put("supportsToolInspection", true)
                                .put(
                                    "hosts",
                                    JSONArray().put(JSONObject().put("id", "mbp").put("label", "MacBook Pro")),
                                )
                                .put(
                                    "devices",
                                    JSONArray().put(
                                        JSONObject()
                                            .put("hostId", "mbp")
                                            .put("id", "sim-1")
                                            .put("platform", "ios")
                                            .put("physical", false)
                                            .put("name", "GOAT Dev iPhone"),
                                    ),
                                )
                                .put(
                                    "sessions",
                                    JSONArray().put(
                                        JSONObject()
                                            .put("hostId", "mbp")
                                            .put("deviceId", "sim-1")
                                            .put("threadId", "env-1::t-1")
                                            .put("platform", "ios"),
                                    ),
                                )
                                .toString(),
                        )
                    }
                    JSONObject().put("status", 200)
                }
                path.startsWith("/api/device-hub/vendor/serve-sim/api/screenshot") -> {
                    if (sink.isNotBlank()) java.io.File(sink).writeBytes(pngBytes)
                    JSONObject().put("status", 200).put("contentType", "image/png")
                }
                path == "/api/device/action" || path == "/api/device/shutdown" || path == "/api/device/list" -> {
                    JSONObject().put("status", 200).put("body", """{"ok":true}""")
                }
                else -> JSONObject().put("status", 404).put("body", "{}")
            }
        }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            alertContext = context,
            penHttpExecutor = penExecutor,
        )
        runCurrent()
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitInboundFrame("env-1", socketId, """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        runCurrent()

        val services = liveWave11FServices(live)
        val deviceSource = services.devicePreviewSource!!
        val vm = DevicePreviewViewModel(
            client = deviceSource.client,
            threadId = "env-1::t-1",
        )
        val handle = deviceSource.connect("env-1::t-1", vm)
        try {
            runCurrent()
            assertTrue("Must NOT send LocalUiOnly device_settings over WS", bridge.sentRpcs.none { it.method == "device_settings" })
            assertTrue("Must fetch state via Pen HTTP /api/device/state", penCalls.any { it.second == "/api/device/state" })
            assertTrue("Must fetch screenshot via Pen HTTP serve-sim", penCalls.any { it.second.startsWith("/api/device-hub/vendor/serve-sim/api/screenshot") })
            assertEquals("LiveDevicePreviewSource must join sessions and devices", 1, vm.uiState.value.previews.size)
            assertEquals("MacBook Pro", vm.uiState.value.previews.single().hostLabel)
            assertTrue(vm.uiState.value.hostState.supportsHostRetry)
            assertTrue(vm.uiState.value.hostState.supportsToolInspection)
            assertNotNull("LiveDevicePreviewSource must deliver screenshot bytes", vm.uiState.value.frame)
            assertTrue(pngBytes.contentEquals(vm.uiState.value.frame!!))
            assertEquals(120, vm.uiState.value.frameWidth)
            assertEquals(260, vm.uiState.value.frameHeight)

            // ROTATE sends canonical Rust DeviceActionInput::SetOrientation to paired env-1 (even when key.hostId = "mbp")
            val devKey = DevicePreviewKey("mbp", "sim-1")
            deviceSource.client.sendInput(devKey, DeviceInput.Button(DeviceHardwareButton.ROTATE))
            val actionCall = penCalls.last { it.second == "/api/device/action" }
            assertEquals("node-1", actionCall.first)
            val actionBody = JSONObject(actionCall.third)
            assertEquals("setOrientation", actionBody.getString("type"))
            assertEquals("mbp", actionBody.getString("hostId"))
            assertEquals("sim-1", actionBody.getString("deviceId"))
            assertEquals("landscape_left", actionBody.getString("value"))
            assertFalse("Must NOT send invalid nested 'action' wrapper", actionBody.has("action"))

            // Simulator tap must fail honestly without crashing or sending invalid JSON to /api/device/action
            val actionCountBeforeTap = penCalls.count { it.second == "/api/device/action" }
            deviceSource.client.sendInput(devKey, DeviceInput.Tap(0.5, 0.5))
            assertEquals(actionCountBeforeTap, penCalls.count { it.second == "/api/device/action" })
            assertNotNull("Simulator tap must surface non-crashing device-hub notice", vm.uiState.value.errorMessage)

            // Shutdown routes to paired env-1 while sending hostId="mbp" in JSON body
            deviceSource.client.shutdown(devKey)
            val shutdownCall = penCalls.last { it.second == "/api/device/shutdown" }
            assertEquals("node-1", shutdownCall.first)
            val shutdownBody = JSONObject(shutdownCall.third)
            assertEquals("mbp", shutdownBody.getString("hostId"))
            assertEquals("sim-1", shutdownBody.getString("deviceId"))
            assertEquals("ios", shutdownBody.getString("platform"))
        } finally {
            handle.close()
        }
    }

    @Test
    fun liveDevicePreviewSourceHandles404PhoneTunnelGracefullyWithoutPollingStorm() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedPairedHost(store, envId = "env-1", nodeId = "node-1")
        val penPaths = mutableListOf<String>()
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            alertContext = context,
            penHttpExecutor = { req, _ ->
                penPaths.add(req.getString("path"))
                JSONObject().put("status", 404).put("body", "")
            },
        )
        runCurrent()
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitInboundFrame("env-1", socketId, """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        runCurrent()

        val deviceSource = liveWave11FServices(live).devicePreviewSource!!
        val vm = DevicePreviewViewModel(client = deviceSource.client, threadId = "env-1::t-1")
        val handle = deviceSource.connect("env-1::t-1", vm)
        try {
            runCurrent()
            advanceTimeBy(5_000L)
            runCurrent()
            assertEquals(listOf("/api/device/state"), penPaths)
            assertTrue(vm.uiState.value.previews.isEmpty())
            assertNotNull("404 tunnel must surface clear unavailable loadError", vm.uiState.value.loadError)
            val remove = live.performDeviceHttpPost("env-1", "/api/device/close", "{}") as CoreValueResult.Failure
            assertEquals("a missing route differs from an unreachable computer", DEVICE_ROUTE_MISSING, remove.errorCode)
        } finally {
            handle.close()
        }
    }

    // ---- 3. Real Cloud Auth & QR Approval ----

    @Test
    fun cloudAuthUsesPenPairingServiceSignedLoginAndAccountAdmitAndWipesOnSignOut() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val openedUrls = mutableListOf<String>()
        val postedCalls = mutableListOf<Pair<String, JSONObject>>()
        var pollCalls = 0
        var admitReturnBlankCode = false

        bridge.deviceLoginStartHandler = { _, _, provider, _ ->
            JSONObject()
                .put("provider", provider)
                .put("deviceCode", "dev-code-secret-1")
                .put("userCode", "ABCD-1234")
                .put("verificationUri", "https://auth.trygoat.ai/verify")
                .put("expiresInSec", 600)
                .put("intervalSec", 5)
                .toString()
        }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            pollCalls += 1
            if (pollCalls == 1) {
                JSONObject().put("pending", true).put("slowDown", false).toString()
            } else {
                JSONObject()
                    .put("pending", false)
                    .put("accountId", "acct-99")
                    .put("email", "jun@trygoat.ai")
                    .put("provider", "google")
                    .put("assertionJson", """{"body":"verified-body","sig":"verified-sig"}""")
                    .put("entitlement", "ent-token-1")
                    .put("meshId", "mesh-99")
                    .put(
                        "members",
                        JSONArray().put(
                            JSONObject()
                                .put("nodeId", "node-cloud-1")
                                .put("name", "Mac Studio")
                                .put("noisePub", ApprovalCodec.encode(ByteArray(32) { 0x33 }))
                                .put("relays", JSONArray().put("wss://relay.example"))
                                .put("online", true),
                        ),
                    )
                    .toString()
            }
        }
        bridge.accountPhoneAdmitHandler = { dial, assertionJson, _, platform ->
            assertEquals("node-cloud-1", dial.nodeId)
            assertEquals("android", platform)
            assertTrue(assertionJson.contains("verified-sig"))
            JSONObject()
                .put("requestId", "admit-1")
                .put("code", if (admitReturnBlankCode) "" else "482910")
                .put("machineName", "Mac Studio")
                .put("nodeId", "node-cloud-1")
                .toString()
        }

        val fakeCloudHttp = object : CloudAuthHttpTransport {
            override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?): CloudHttpResponse {
                postedCalls.add(url to JSONObject(bodyJson))
                return if (url.endsWith("/v1/device/complete-handoff")) {
                    CloudHttpResponse(status = 200, body = """{"ok":true}""")
                } else {
                    CloudHttpResponse(status = 404, body = "{}")
                }
            }
            override suspend fun getJson(url: String, bearerToken: String?) = CloudHttpResponse(404, "{}")
        }

        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            alertContext = context,
            cloudHttpTransport = fakeCloudHttp,
            browserLauncher = { url -> openedUrls.add(url); true },
        )
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        assertNotNull("CutoverGatedGoatCoreClient must expose OAuthCallbackClient", gated as? OAuthCallbackClient)
        assertTrue(MobileOAuthContract.isOAuthCallbackUrl("goat2-dev://oauth/callback?state=s1&handoff=h1"))
        assertFalse(MobileOAuthContract.isOAuthCallbackUrl("https://evil.example/oauth/callback?state=s1&handoff=h1"))

        // 1) Begin Google OAuth sign-in via Rust PenPairingService.startDeviceLogin
        val started = live.pairingHost.beginAccountSignIn()
        assertEquals(CoreActionResult.Accepted, started)
        assertEquals(AccountSessionStatus.SIGNING_IN, live.pairingHost.accountSession.value.status)
        assertEquals(AccountBrowserFlow.OPEN, live.pairingHost.accountSession.value.browserFlow)
        assertEquals(1, openedUrls.size)

        val authUri = URI(openedUrls.single())
        assertEquals("https", authUri.scheme)
        assertEquals("auth.trygoat.ai", authUri.host)
        assertEquals("/v1/oauth/google/start", authUri.path)
        val queryMap = authUri.rawQuery.split('&').associate {
            val idx = it.indexOf('=')
            URLDecoder.decode(it.substring(0, idx), "UTF-8") to URLDecoder.decode(it.substring(idx + 1), "UTF-8")
        }
        assertEquals("S256", queryMap["code_challenge_method"])
        assertEquals("select_account", queryMap["prompt"])
        assertEquals("ABCD-1234", queryMap["code"])
        val state = queryMap["state"]!!
        val redirectUri = queryMap["callback"]!!
        assertEquals("${BuildConfig.RN_APP_SCHEME}://oauth/callback", redirectUri)
        assertTrue(MobileOAuthContract.isAllowedRedirectUri(redirectUri))

        // 2) Continue sign-in reopens the exact same in-flight URL
        assertEquals(CoreActionResult.Accepted, live.pairingHost.continueAccountSignIn())
        assertEquals(2, openedUrls.size)
        assertEquals(openedUrls[0], openedUrls[1])

        // 3) Mismatched OAuth state must fail closed AND reset SIGNING_IN so retry/cancel remain available (P0-1)
        val badCb = (gated as OAuthCallbackClient).handleOAuthCallback("$redirectUri?state=wrong-state-value-12345&handoff=h-1")
        assertTrue("Mismatched OAuth state must fail closed", badCb is CoreValueResult.Failure)
        assertNotEquals("InvalidCallback must not leave status wedged at SIGNING_IN", AccountSessionStatus.SIGNING_IN, live.pairingHost.accountSession.value.status)
        assertEquals(AccountSessionStatus.SIGNED_OUT, live.pairingHost.accountSession.value.status)
        assertEquals(AccountBrowserFlow.NONE, live.pairingHost.accountSession.value.browserFlow)
        assertFalse(live.pairingHost.accountSession.value.error.isNullOrBlank())

        // 4) Bounded token poll retries RFC 8628 pending -> signs in & persists on second poll (P1-3)
        val goodCb = (gated as OAuthCallbackClient).handleOAuthCallback("$redirectUri?state=$state&handoff=handoff-xyz")
        assertTrue("Bounded poll must retry pending and complete sign-in: $goodCb", goodCb is CoreValueResult.Success)
        assertEquals(2, pollCalls)
        val signedIn = (goodCb as CoreValueResult.Success).value
        assertEquals(CloudAccountStatus.SIGNED_IN, signedIn.status)
        assertEquals("acct-99", signedIn.account?.accountId)
        assertEquals("jun@trygoat.ai", signedIn.account?.email)
        assertEquals(1, signedIn.account?.machines?.size)
        assertTrue(store.contains(MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY))
        assertTrue(store.contains(MobileOAuthContract.CLOUD_META_SECRET_KEY))

        val handoffCall = postedCalls.last { it.first.endsWith("/v1/device/complete-handoff") }.second
        assertEquals("dev-code-secret-1", handoffCall.getString("deviceCode"))
        assertEquals("handoff-xyz", handoffCall.getString("handoffCode"))
        assertTrue(handoffCall.getString("codeVerifier").length >= 32)

        // 6) Blank SAS code from admit must FAIL CLOSED (never fabricate "000000")
        admitReturnBlankCode = true
        val blankCodeRes = live.requestCloudMachineApproval("node-cloud-1")
        assertTrue("Blank SAS code must fail closed", blankCodeRes is CoreValueResult.Failure)

        // 7) Valid Pen 0x04 account admit transitions cleanly to AWAITING_APPROVAL with real 6-digit SAS code
        admitReturnBlankCode = false
        val admitRes = live.requestCloudMachineApproval("node-cloud-1")
        assertTrue(admitRes is CoreValueResult.Success)
        assertEquals(CloudAccountStatus.AWAITING_APPROVAL, (admitRes as CoreValueResult.Success).value.status)
        assertEquals("482910", admitRes.value.pendingApproval?.code)

        // 8) Sign out wipes SecureSecretStore tokens & meta and resets state
        val signOut = live.pairingHost.signOutAccount()
        assertEquals(CoreActionResult.Accepted, signOut)
        assertFalse(store.contains(MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY))
        assertFalse(store.contains(MobileOAuthContract.CLOUD_META_SECRET_KEY))
        assertEquals(AccountSessionStatus.SIGNED_OUT, live.pairingHost.accountSession.value.status)

        // 9) refreshCloudAccount returns real signed-out snapshot
        val refreshed = live.refreshCloudAccount()
        assertTrue(refreshed is CoreValueResult.Success)
        assertEquals(CloudAccountStatus.SIGNED_OUT, (refreshed as CoreValueResult.Success).value.status)
    }

    @Test
    fun qrApprovalEndpointsUseCanonicalSignedRequestsAndVerifyPubKeyHash() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedPairedHost(store, envId = "env-1", nodeId = "node-approver-1")

        val signPub = ApprovalCodec.encode(ByteArray(32) { 0x55 })
        val noisePub = ApprovalCodec.encode(ByteArray(32) { 0x66 })
        val validHash = pubKeyHash(signPub, noisePub)
        val penCalls = mutableListOf<Pair<String, String>>()
        val webCalls = mutableListOf<Pair<String, JSONObject>>()

        val penExecutor: suspend (JSONObject, ByteArray?) -> JSONObject = { req, bodyBytes ->
            val path = req.getString("path")
            val bodyStr = bodyBytes?.toString(Charsets.UTF_8).orEmpty()
            penCalls.add(path to bodyStr)
            when (path) {
                "/api/account/qr/mesh-join/inspect" -> JSONObject()
                    .put("status", 200)
                    .put(
                        "body",
                        JSONObject()
                            .put("requestId", "mesh-req-1")
                            .put("meshId", "mesh-1")
                            .put("accountId", "acct-1")
                            .put("approverNodeId", "node-approver-1")
                            .put("deviceName", "Mac Mini")
                            .put("hostFingerprint", "SHA256:abcd")
                            .put("devicePubKeyHash", validHash)
                            .put("newDeviceSignPub", signPub)
                            .put("newDeviceNoisePub", noisePub)
                            .put("qrExpiresAtMs", 1_900_000_000_000L)
                            .toString(),
                    )
                "/api/account/qr/mesh-join/approve" -> JSONObject()
                    .put("status", 200)
                    .put("body", """{"state":"approved","requestId":"mesh-req-1"}""")
                "/api/account/phone/bind-sign-key" -> JSONObject()
                    .put("status", 200)
                    .put("body", """{"state":"already_bound_same_key","phoneId":"phone-dev-1"}""")
                "/api/account/status" -> {
                    val sink = req.optString("sinkPath")
                    if (sink.isNotBlank()) {
                        java.io.File(sink).writeText("""{"accountId":"acct-1","meshId":"mesh-1","phoneId":"phone-dev-1"}""")
                    }
                    JSONObject().put("status", 200)
                }
                else -> JSONObject().put("status", 404).put("body", "{}")
            }
        }

        val webHttp = object : CloudAuthHttpTransport {
            override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?): CloudHttpResponse {
                val body = JSONObject(bodyJson)
                webCalls.add(url to body)
                return when {
                    url.endsWith("/v1/web/qr/inspect") -> CloudHttpResponse(
                        status = 200,
                        body = JSONObject()
                            .put("qrSessionId", "web-sess-1")
                            .put("origin", "https://app.trygoat.ai")
                            .put("browserLabel", "Chrome")
                            .put("webSignPub", signPub)
                            .put("webNoisePub", noisePub)
                            .put("webPubKeyHash", validHash)
                            .put("expiresAtMs", 1_900_000_000_000L)
                            .toString(),
                    )
                    url.endsWith("/v1/web/qr/approve") -> CloudHttpResponse(
                        status = 200,
                        body = """{"ok":true,"grantId":"g-1","sessionId":"web-sess-1"}""",
                    )
                    else -> CloudHttpResponse(status = 404, body = "{}")
                }
            }
            override suspend fun getJson(url: String, bearerToken: String?) = CloudHttpResponse(404, "{}")
        }

        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            alertContext = context,
            cloudHttpTransport = webHttp,
            penHttpExecutor = penExecutor,
        )
        runCurrent()
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitInboundFrame("env-1", socketId, """{"type":"phone_hello","environmentId":"env-1","label":"Mac Studio"}""")
        runCurrent()

        val meshPayload = ApproveQrPayload.MeshJoin(
            requestId = "mesh-req-1",
            meshId = "mesh-1",
            approverNodeId = "node-approver-1",
            joinChallenge = "chal-1",
            pubKeyHash = validHash,
            expSec = 1_900_000_000L,
        )
        val meshInspect = live.inspectMeshJoinQr(meshPayload)
        assertTrue("inspectMeshJoinQr must succeed over Pen HTTP", meshInspect is CoreValueResult.Success)
        assertEquals("Mac Mini", (meshInspect as CoreValueResult.Success).value.deviceName)

        // Tampered hash must fail closed
        val badMeshInspect = live.inspectMeshJoinQr(meshPayload.copy(pubKeyHash = "tampered-hash-value"))
        assertTrue("Mismatched pubKeyHash must fail closed", badMeshInspect is CoreValueResult.Failure)

        // Full signed MeshApprovalRequest body sent over /api/account/qr/mesh-join/approve
        val meshApprove = live.approveMeshJoinQr(
            "node-approver-1",
            MeshApprovalRequest("mesh-req-1", "chal-1", "123 456", validHash, "sig-ed25519", 1_700_000_000_000L),
        )
        assertEquals(CoreActionResult.Accepted, meshApprove)
        val approveBody = JSONObject(penCalls.last { it.first == "/api/account/qr/mesh-join/approve" }.second)
        assertEquals("sig-ed25519", approveBody.getString("signature"))
        assertEquals("123 456", approveBody.getString("verifyCode"))

        // Key binding + phone approval context
        val bindRes = live.requestApprovalKeyBinding(
            "node-approver-1",
            BindApprovalKeyRequest("mesh-1", 1L, signPub, "bind-proof-1"),
        )
        assertTrue(bindRes is CoreValueResult.Success && bindRes.value.alreadyBoundSameKey)

        val ctxRes = live.resolvePhoneApprovalContext("node-approver-1")
        assertTrue(ctxRes is CoreValueResult.Success)
        assertEquals("acct-1", (ctxRes as CoreValueResult.Success).value.accountId)
        assertEquals("mesh-1", ctxRes.value.meshId)
        assertEquals("phone-dev-1", ctxRes.value.phoneId)

        // Temporary web QR inspect + approve over HTTPS broker
        val webPayload = ApproveQrPayload.TempWeb(
            session = "web-sess-1",
            nonce = "nonce-1",
            origin = "https://app.trygoat.ai",
            pubKeyHash = validHash,
            expSec = 1_900_000_000L,
        )
        val webInspect = live.inspectTempWebQr(webPayload)
        assertTrue(webInspect is CoreValueResult.Success)
        assertEquals(1, (webInspect as CoreValueResult.Success).value.computers.size)

        val grant = TempWebGrant(
            grantId = "g-1",
            accountId = "acct-1",
            meshId = "mesh-1",
            targetNodeId = "node-approver-1",
            sessionId = "web-sess-1",
            nonce = "nonce-1",
            origin = "https://app.trygoat.ai",
            webSignPub = signPub,
            webNoisePub = noisePub,
            issuedAtMs = 1_700_000_000_000L,
            expiresAtMs = 1_700_007_200_000L,
            idleTimeoutMs = 1_800_000L,
            approverPhoneId = "phone-dev-1",
            approverSignPub = signPub,
            browserLabel = "Chrome",
            ipRegion = null,
            sig = "web-grant-sig",
        )
        val webApprove = live.approveTempWebQr(TempWebApprovalRequest("web-sess-1", "nonce-1", "42", grant))
        assertEquals(CoreActionResult.Accepted, webApprove)
        val sentWebGrant = webCalls.last { it.first.endsWith("/v1/web/qr/approve") }.second.getJSONObject("grant")
        assertEquals("web-grant-sig", sentWebGrant.getString("sig"))
        assertEquals("temporary_web_session", sentWebGrant.getString("scope"))
    }

    // ---- 4. FCM Push, PendingIntent Collision, Presence & notification_dismissed ----

    @Test
    fun phoneAlertPosterUsesUniquePendingIntentRequestCodesPerNotification() {
        val manager = context.getSystemService(NotificationManager::class.java)!!
        manager.cancelAll()
        val poster = PhoneAlertPoster(context, foreground = { false })
        poster.onFrame(
            "env-1",
            """{"type":"phone_alert","eventId":"ev-1","threadId":"t-1","requestId":"req-1","kind":"needs_you","preview":"First","viaPush":false}""",
            NotificationPrivacyMode.FULL,
        )
        poster.onFrame(
            "env-1",
            """{"type":"phone_alert","eventId":"ev-2","threadId":"t-2","requestId":"req-2","kind":"needs_you","preview":"Second","viaPush":false}""",
            NotificationPrivacyMode.FULL,
        )
        val first = manager.alertOf("ev-1").notification.contentIntent
        val second = manager.alertOf("ev-2").notification.contentIntent
        val code1 = shadowOf(first).requestCode
        val code2 = shadowOf(second).requestCode
        assertNotEquals("PendingIntent requestCode must not collide at 0", 0, code1)
        assertNotEquals("PendingIntent requestCode must not collide at 0", 0, code2)
        assertNotEquals("Each notification must receive a unique PendingIntent requestCode", code1, code2)
    }

    @Test
    fun fcmPushRegistrationPresenceActiveThreadsAndNotificationDismissedAreWired() = runTest {
        val manager = context.getSystemService(NotificationManager::class.java)!!
        manager.cancelAll()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        // Pre-seed persisted cloud entitlement to verify cold-start hydration without opening Cloud UI
        store.putString(
            MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY,
            JSONObject()
                .put("accountId", "acct-push-1")
                .put("assertionJson", """{"sig":"stored"}""")
                .put("entitlement", "ent-cold-start-jwt")
                .toString(),
        )
        val registeredCalls = mutableListOf<String>()
        bridge.pushRegisterHandler = { _, baseUrl, accountId, deviceId, platform, pushToken, _, entitlement ->
            registeredCalls.add("$baseUrl|$accountId|$deviceId|$platform|$pushToken|$entitlement")
            true
        }
        bridge.pushUnregisterHandler = { _, _, _, _, _ ->
            registeredCalls.clear()
        }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            alertContext = context,
        )
        // Before phone_hello advertises a push relay target, registration must fail closed
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        runCurrent()
        val noTarget = (live as PushRegistrationClient).registerFcmPushToken("fcm-secret-token-abc")
        assertTrue("Registration without phone_hello.push must fail closed", noTarget is CoreActionResult.Unavailable)

        // Once phone_hello advertises push target + phoneId, PenPairingService.registerPushDevice succeeds
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            """{"type":"phone_hello","environmentId":"env-1","label":"Mac","phoneId":"phone-42","push":{"baseUrl":"https://push.trygoat.ai","accountId":"acct-push-1"}}""",
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"card_changed","card":{"id":"t-1","title":"Deploy","unread":true,"openAsks":1,"status":"needs_you"}}""")
        runCurrent()

        // Observing a thread publishes activeThreadIds; leaving clears it via ClientPresenceClient
        live.observeThread("env-1::t-1")
        val presenceFrames = bridge.sentRawTextFrames
            .map { JSONObject(it.second) }
            .filter { it.optString("type") == "set_client_presence" }
        assertTrue(
            "set_client_presence must include activeThreadIds for observed thread",
            presenceFrames.any { f ->
                val arr = f.optJSONArray("activeThreadIds")
                arr != null && arr.length() == 1 && arr.optString(0) == "t-1"
            },
        )
        // Clearing a different thread must NOT clear active t-1
        (live as ClientPresenceClient).clearActiveThreadPresence("env-1", "t-other")
        // Clearing t-1 emits an empty activeThreadIds set_client_presence frame
        live.clearActiveThreadPresence("env-1", "t-1")
        val latestPresence = bridge.sentRawTextFrames
            .map { JSONObject(it.second) }
            .last { it.optString("type") == "set_client_presence" }
        assertEquals(0, latestPresence.optJSONArray("activeThreadIds")?.length())

        // Register FCM token via PenRelayPushGateway: hydrates persisted entitlement, never exposes raw token
        val regResult = (live as PushRegistrationClient).registerFcmPushToken("fcm-secret-token-abc")
        assertEquals(CoreActionResult.Accepted, regResult)
        assertTrue(live.pushRegistrationState.value.registered)
        assertFalse(live.pushRegistrationState.value.tokenFingerprint.orEmpty().contains("fcm-secret-token-abc"))
        assertEquals(
            listOf("https://push.trygoat.ai|acct-push-1|phone-42|android|fcm-secret-token-abc|ent-cold-start-jwt"),
            registeredCalls,
        )

        live.didEnterBackground()
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_alert","eventId":"ev-push-1","threadId":"t-1","kind":"bot_reply","preview":"Hi","viaPush":true}""")
        assertTrue("viaPush=true alert must be suppressed while FCM push is registered", manager.activeNotifications.isEmpty())

        // Unregister FCM token via PenPairingService.unregisterPushDevice: local WS alert resumes
        assertEquals(CoreActionResult.Accepted, live.unregisterFcmPushToken())
        assertFalse(live.pushRegistrationState.value.registered)
        assertTrue(registeredCalls.isEmpty())
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_alert","eventId":"ev-push-2","threadId":"t-1","kind":"bot_reply","preview":"Fallback","viaPush":true}""")
        assertEquals(1, manager.activeNotifications.size)

        // notification_dismissed updates badgeCount (needsYouCount) and clears unread/needsAttention
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"notification_dismissed","sequence":4,"threadId":"t-1","reason":"thread_read","threadOpenAsks":0,"badgeCount":0}""")
        assertEquals(0, live.workspace.value.needsYouCount)
        assertEquals(0, live.workspace.value.threads.single { it.id == "env-1::t-1" }.unreadCount)
    }

    // ---- 5. Inline Code Backticks & Dead UI Callbacks ----

    @Test
    fun richMarkdownInlineRespectsInlineCodeBackticksInsideEmphasisAndLinks() {
        val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)
        val boldWithCode = inlineMarkdown("**bold `code ** inside` still bold**", colors)
        assertEquals("bold code ** inside still bold", boldWithCode.text)
        val boldSpans = boldWithCode.spanStyles.filter { it.item.fontWeight == FontWeight.SemiBold }
        assertEquals("Outer **bold** must wrap the entire span across backtick code", boldWithCode.text.indices.toList(),
            boldWithCode.text.indices.filter { i -> boldSpans.any { i in it.start until it.end } })
        val codeSpans = boldWithCode.spanStyles.filter { it.item.fontFamily == FontFamily.Monospace }
        assertEquals("code ** inside", codeSpans.single().let { boldWithCode.text.substring(it.start, it.end) })

        val emWithCode = inlineMarkdown("*em `a*b` end*", colors)
        assertEquals("em a*b end", emWithCode.text)
        val emSpans = emWithCode.spanStyles.filter { it.item.fontStyle == FontStyle.Italic }
        assertEquals("Outer *em* must wrap across `a*b`", emWithCode.text.indices.toList(),
            emWithCode.text.indices.filter { i -> emSpans.any { i in it.start until it.end } })

        val strikeWithCode = inlineMarkdown("~~old `a~~b` text~~", colors)
        assertEquals("old a~~b text", strikeWithCode.text)
        val strikeSpans = strikeWithCode.spanStyles.filter { it.item.textDecoration == TextDecoration.LineThrough }
        assertEquals(strikeWithCode.text.indices.toList(), strikeWithCode.text.indices.filter { i -> strikeSpans.any { i in it.start until it.end } })

        val doubleBacktick = inlineMarkdown("Use ``code with ` tick`` here", colors)
        assertEquals("Use code with ` tick here", doubleBacktick.text)
        assertEquals(
            "code with ` tick",
            doubleBacktick.spanStyles.single { it.item.fontFamily == FontFamily.Monospace }
                .let { doubleBacktick.text.substring(it.start, it.end) },
        )

        val linkWithCodeBracket = inlineMarkdown("[`arr[0]` doc](https://example.com/ref)", colors)
        assertEquals("arr[0] doc", linkWithCodeBracket.text)
        assertEquals("https://example.com/ref", linkWithCodeBracket.getStringAnnotations(LINK_TAG, 0, linkWithCodeBracket.length).single().item)
    }

    @Test
    fun p0TerminalScanGuardrailsEnforceCapCooldownAndNeverFloodOnCardsCaughtUp() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        var nowMs = 1_766_200_000_000L
        bridge.rpcResponder = { sent ->
            if (sent.method == "terminal_list") {
                true to """{"terminals":[]}"""
            } else {
                true to "{}"
            }
        }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { nowMs },
            alertContext = context,
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        val cards = JSONArray()
        for (i in 1..30) {
            cards.put(
                JSONObject()
                    .put("id", "t-$i")
                    .put("title", "Thread $i")
                    .put("canOpenTerminal", true)
                    .put("status", "idle"),
            )
        }
        bridge.emitInboundFrame("env-1", "sock-1", JSONObject().put("type", "cards_changed").put("cards", cards).toString())
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"cards_caught_up","subId":"sc"}""")
        advanceUntilIdle()

        // 1. The first cards_caught_up runs one capped cold-start scan (LiveThreadsTerminalsStore); a repeat adds nothing.
        val coldStartScans = bridge.sentRpcs.count { it.method == "terminal_list" }
        assertTrue("Cold start must scan at most 12 of 30 threads (got $coldStartScans)", coldStartScans in 1..12)
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"cards_caught_up","subId":"sc"}""")
        advanceUntilIdle()
        assertEquals("A repeated cards_caught_up must not scan again", coldStartScans, bridge.sentRpcs.count { it.method == "terminal_list" })

        // 2. Explicit loadThreadsTerminals caps total targets at <= 12
        fun explicitScans() = bridge.sentRpcs.count { it.method == "terminal_list" } - coldStartScans
        live.loadThreadsTerminals()
        val firstScanCount = explicitScans()
        assertTrue("First terminal scan must cap at <= 12 targets (got $firstScanCount)", firstScanCount in 1..12)

        // 3. Immediate repeat within 15s cooldown sends 0 extra terminal_list RPCs
        nowMs += 5_000L
        live.loadThreadsTerminals()
        assertEquals(
            "Repeat scan inside 15s cooldown must be skipped",
            firstScanCount,
            explicitScans(),
        )

        // 4. After 15s cooldown expires, a fresh bounded scan runs
        nowMs += 15_001L
        live.loadThreadsTerminals()
        val secondScanCount = explicitScans()
        assertEquals(firstScanCount * 2, secondScanCount)
    }
}
