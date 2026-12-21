package si.goat.mobile.features.liveview

import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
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
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.R
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.devicepreview.DEVICE_PREVIEW_COLLAPSED_BAR_TAG
import si.goat.mobile.features.liveview.devicepreview.DEVICE_PREVIEW_EXPANDED_BAR_TAG
import si.goat.mobile.features.liveview.devicepreview.DEVICE_PREVIEW_FRAME_TAG
import si.goat.mobile.features.liveview.devicepreview.DeviceHardwareButton
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DeviceOrientation
import si.goat.mobile.features.liveview.devicepreview.DevicePlatform
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewClient
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewLiveInput
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewScreen
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.devicepreview.DeviceTouchGestureSynthesizer
import si.goat.mobile.features.liveview.devicepreview.DeviceTouchPhase
import si.goat.mobile.features.liveview.devicepreview.HUB_STREAM_POLL_INTERVAL_MS
import si.goat.mobile.features.liveview.devicepreview.NormalizedDevicePoint
import si.goat.mobile.features.liveview.devicepreview.remapIosTouch
import si.goat.mobile.features.liveview.devicepreview.unmapIosTouch
import si.goat.mobile.features.liveview.overlay.LiveDevicePreviewSource
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.io.File
import java.util.Base64

@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
class Beta18DevicePreviewTest {

    @Before fun resetMainDispatcher() = Dispatchers.resetMain()
    @After fun clearTrace() = ShadowTrace.reset()

    private class RecordingDeviceClient : DevicePreviewClient {
        val inputs = mutableListOf<Pair<DevicePreviewKey, DeviceInput>>()
        val keys = mutableListOf<Triple<DevicePreviewKey, String, Boolean>>()
        val texts = mutableListOf<Pair<DevicePreviewKey, String>>()
        val releases = mutableListOf<DevicePreviewKey>()

        override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) {
            inputs += key to input
        }

        override suspend fun shutdown(key: DevicePreviewKey) = Unit
        override suspend fun retryHost(hostId: String) = Unit
        override suspend fun inspectDeviceTools() = Unit

        override suspend fun sendKey(key: DevicePreviewKey, domKey: String, isDown: Boolean) {
            keys += Triple(key, domKey, isDown)
        }

        override suspend fun sendText(key: DevicePreviewKey, text: String) {
            texts += key to text
        }

        override suspend fun releaseHid(key: DevicePreviewKey) {
            releases += key
        }
    }

    private class FakeDeviceRpcClient(
        override val liveViewDispatcher: CoroutineDispatcher,
        var rpcHandler: (envId: String?, method: String, params: JSONObject) -> CoreValueResult<String> = { _, _, _ ->
            CoreValueResult.Success("""{"ok":true}""")
        },
        var httpGetHandler: (envId: String?, path: String) -> CoreValueResult<String> = { _, _ ->
            CoreValueResult.Failure("not mocked", isUnavailable = true)
        },
        var httpPostHandler: (envId: String?, path: String, body: String) -> CoreValueResult<String> = { _, _, _ ->
            CoreValueResult.Success("""{"ok":true}""")
        },
        var httpBytesHandler: (envId: String?, path: String) -> CoreValueResult<Pair<ByteArray, String>> = { _, _ ->
            CoreValueResult.Failure("not mocked", isUnavailable = true)
        },
    ) : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
        val rpcCalls = mutableListOf<Triple<String?, String, JSONObject>>()
        val httpGets = mutableListOf<Pair<String?, String>>()
        val httpPosts = mutableListOf<Triple<String?, String, String>>()
        val httpBytesCalls = mutableListOf<Pair<String?, String>>()

        override suspend fun performLiveViewRpc(
            environmentId: String?,
            method: String,
            params: JSONObject,
            clientRequestId: String?,
        ): CoreValueResult<String> {
            rpcCalls += Triple(environmentId, method, JSONObject(params.toString()))
            return rpcHandler(environmentId, method, params)
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

        override suspend fun performDeviceHttpGet(environmentId: String?, path: String): CoreValueResult<String> {
            httpGets += environmentId to path
            return httpGetHandler(environmentId, path)
        }

        override suspend fun performDeviceHttpPost(
            environmentId: String?,
            path: String,
            bodyJson: String,
        ): CoreValueResult<String> {
            httpPosts += Triple(environmentId, path, bodyJson)
            return httpPostHandler(environmentId, path, bodyJson)
        }

        override suspend fun fetchDeviceHttpBytes(
            environmentId: String?,
            path: String,
        ): CoreValueResult<Pair<ByteArray, String>> {
            httpBytesCalls += environmentId to path
            return httpBytesHandler(environmentId, path)
        }
    }

    private fun pump() = repeat(32) { shadowOf(Looper.getMainLooper()).runOneTask() }

    private fun pumpAndLayout(activity: MainActivity) {
        pump()
        rootsOf(activity).forEach { it.measureAndLayoutForTest() }
        pump()
    }

    private fun rootsOf(activity: MainActivity): List<RootForTest> {
        val roots = mutableListOf<RootForTest>()
        fun walk(view: View) {
            if (view is RootForTest) roots += view
            if (view is ViewGroup) {
                for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
        }
        walk(activity.window.decorView)
        return roots
    }

    private fun nodesOf(activity: MainActivity): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        return rootsOf(activity).flatMap { collect(it.semanticsOwner.rootSemanticsNode) }
    }

    private fun findByTag(activity: MainActivity, tag: String): SemanticsNode? =
        nodesOf(activity).firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == tag }

    private fun findByDesc(activity: MainActivity, desc: String): SemanticsNode? =
        nodesOf(activity).firstOrNull { desc in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }

    private fun clickByDesc(activity: MainActivity, desc: String) {
        val node = requireNotNull(findByDesc(activity, desc)) {
            "Expected node with contentDescription='$desc'"
        }
        val action = requireNotNull(node.config.getOrNull(SemanticsActions.OnClick)?.action) {
            "Expected node '$desc' to be clickable"
        }
        action()
        pumpAndLayout(activity)
    }

    private fun dispatchCutoutInsets(activity: MainActivity, statusBarTopPx: Int, cutoutTopPx: Int, cutoutLeftPx: Int = 0) {
        val insets = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, statusBarTopPx, 0, 0))
            .setInsets(WindowInsetsCompat.Type.displayCutout(), Insets.of(cutoutLeftPx, cutoutTopPx, 0, 0))
            .build()
        ViewCompat.dispatchApplyWindowInsets(activity.window.decorView, insets)
        for (root in rootsOf(activity)) {
            val view = root as? View ?: continue
            (view.parent as? View)?.let { parent ->
                ViewCompat.dispatchApplyWindowInsets(parent, insets)
            }
            ViewCompat.dispatchApplyWindowInsets(view, insets)
            view.requestLayout()
        }
        pumpAndLayout(activity)
    }

    private fun minimalPng(width: Int = 390, height: Int = 844): ByteArray = byteArrayOf(
        0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
        0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
        ((width ushr 24) and 0xFF).toByte(),
        ((width ushr 16) and 0xFF).toByte(),
        ((width ushr 8) and 0xFF).toByte(),
        (width and 0xFF).toByte(),
        ((height ushr 24) and 0xFF).toByte(),
        ((height ushr 16) and 0xFF).toByte(),
        ((height ushr 8) and 0xFF).toByte(),
        (height and 0xFF).toByte(),
    )

    // ---- Deliverable 1: Cutout Safe-Area & Visible, Hittable Controls ----

    @Test
    fun devicePreviewScreen_controlsBarRespectsStatusBarsAndCutoutAndControlsAreHittable() {
        val client = RecordingDeviceClient()
        val emu = DevicePreview(
            hostId = "local",
            deviceId = "emulator-5554",
            threadId = "thr-1",
            platform = DevicePlatform.ANDROID,
            physical = false,
            name = "Pixel 9",
        )
        val vm = DevicePreviewViewModel(client, "thr-1")
        vm.setDevices(listOf(emu))
        vm.onFrame(emu.key, vm.uiState.value.streamGeneration, minimalPng(), 390, 844)
        var closeCount = 0

        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        val activity = controller.get()
        try {
            activity.setContent {
                GoatNativeTheme {
                    DevicePreviewScreen(viewModel = vm, onClose = { closeCount++ })
                }
            }
            pump()
            // Simulate punch-hole camera cutout (96px top, 32px left) taller than status bar (48px).
            dispatchCutoutInsets(activity, statusBarTopPx = 48, cutoutTopPx = 96, cutoutLeftPx = 32)

            val closeLabel = activity.getString(R.string.w11f_device_close_preview)
            val backLabel = activity.getString(R.string.w11f_device_back)
            val homeLabel = activity.getString(R.string.w11f_device_home)
            val optionsLabel = activity.getString(R.string.w11f_device_options)
            val hideLabel = activity.getString(R.string.w11f_device_hide_controls)
            val showLabel = activity.getString(R.string.w11f_device_show_controls)

            val expandedBar = requireNotNull(findByTag(activity, DEVICE_PREVIEW_EXPANDED_BAR_TAG))
            assertTrue(
                "Expanded bar top (${expandedBar.boundsInRoot.top}) must sit below 96px display cutout",
                expandedBar.boundsInRoot.top >= 96f,
            )
            assertTrue(
                "Expanded bar left (${expandedBar.boundsInRoot.left}) must clear 32px horizontal cutout",
                expandedBar.boundsInRoot.left >= 32f,
            )

            // Every control button is visible, >= 48dp (96px at xhdpi), and below the cutout.
            for (label in listOf(closeLabel, backLabel, homeLabel, optionsLabel)) {
                val btn = requireNotNull(findByDesc(activity, label)) { "Missing control '$label'" }
                assertTrue("Control '$label' must sit below cutout (top=${btn.boundsInRoot.top})", btn.boundsInRoot.top >= 96f)
                assertTrue("Control '$label' width >= 96px (48dp @ xhdpi)", btn.boundsInRoot.width >= 96f)
                assertTrue("Control '$label' height >= 96px (48dp @ xhdpi)", btn.boundsInRoot.height >= 96f)
                assertNull("Control '$label' must be enabled", btn.config.getOrNull(SemanticsProperties.Disabled))
            }

            clickByDesc(activity, backLabel)
            clickByDesc(activity, homeLabel)
            assertEquals(
                listOf(
                    emu.key to DeviceInput.Button(DeviceHardwareButton.BACK),
                    emu.key to DeviceInput.Button(DeviceHardwareButton.HOME),
                ),
                client.inputs,
            )

            // Hide controls -> collapsed pill ALSO stays below the 96px cutout (mirroring iOS CAE4EBE5 fix).
            clickByDesc(activity, hideLabel)
            val collapsedBar = requireNotNull(findByTag(activity, DEVICE_PREVIEW_COLLAPSED_BAR_TAG))
            assertTrue(
                "Collapsed bar top (${collapsedBar.boundsInRoot.top}) must sit below 96px display cutout",
                collapsedBar.boundsInRoot.top >= 96f,
            )
            val showBtn = requireNotNull(findByDesc(activity, showLabel))
            assertTrue("Show controls button must sit below cutout", showBtn.boundsInRoot.top >= 96f)

            clickByDesc(activity, showLabel)
            assertNotNull(findByTag(activity, DEVICE_PREVIEW_EXPANDED_BAR_TAG))

            clickByDesc(activity, closeLabel)
            assertEquals(1, closeCount)
        } finally {
            controller.pause().stop().destroy()
            pump()
        }
    }

    @Test
    fun devicePreviewScreen_iosSimulatorOmitsBackBarButtonWhileKeepingCloseHomeOptions() {
        val sim = DevicePreview(
            hostId = "local",
            deviceId = "sim-iphone-17",
            threadId = "thr-2",
            platform = DevicePlatform.IOS,
            physical = false,
            name = "iPhone 17",
        )
        val vm = DevicePreviewViewModel(RecordingDeviceClient(), "thr-2")
        vm.setDevices(listOf(sim))
        vm.onFrame(sim.key, vm.uiState.value.streamGeneration, minimalPng(), 390, 844)

        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        val activity = controller.get()
        try {
            activity.setContent {
                GoatNativeTheme {
                    DevicePreviewScreen(viewModel = vm, onClose = {})
                }
            }
            pump()
            assertNotNull(findByDesc(activity, activity.getString(R.string.w11f_device_close_preview)))
            assertNotNull(findByDesc(activity, activity.getString(R.string.w11f_device_home)))
            assertNotNull(findByDesc(activity, activity.getString(R.string.w11f_device_options)))
            assertNull(findByDesc(activity, activity.getString(R.string.w11f_device_back)))
        } finally {
            controller.pause().stop().destroy()
            pump()
        }
    }

    @Test
    fun devicePreviewAndRemoteBrowser_sourceContractRespectsStatusBarsAndDisplayCutout() {
        val projectRoot = File(System.getProperty("user.dir") ?: ".")
        val baseDir = if (File(projectRoot, "src/main/java").exists()) projectRoot else File(projectRoot, "app")
        val devicePreviewSrc = File(
            baseDir,
            "src/main/java/si/goat/mobile/features/liveview/devicepreview/DevicePreviewScreen.kt",
        ).readText()
        val remoteBrowserSrc = File(
            baseDir,
            "src/main/java/si/goat/mobile/features/liveview/remotebrowser/RemoteBrowserScreen.kt",
        ).readText()

        assertTrue(
            "DevicePreviewScreen must apply statusBarsPadding() on the floating control bar",
            devicePreviewSrc.contains(".statusBarsPadding()"),
        )
        assertTrue(
            "DevicePreviewScreen must apply displayCutoutPadding() on the floating control bar",
            devicePreviewSrc.contains(".displayCutoutPadding()"),
        )
        assertTrue(
            "DevicePreviewScreen must wrap floating controls in persistent devicePreviewFloatingBarInsets()",
            devicePreviewSrc.contains(".devicePreviewFloatingBarInsets()"),
        )
        assertTrue(
            "DevicePreviewScreen must tag expanded and collapsed floating bars inside the safe-area container",
            devicePreviewSrc.contains("DEVICE_PREVIEW_EXPANDED_BAR_TAG") &&
                devicePreviewSrc.contains("DEVICE_PREVIEW_COLLAPSED_BAR_TAG"),
        )
        assertTrue(
            "RemoteBrowserScreen must keep WindowInsets.safeDrawing (statusBars + displayCutout + navigationBars + ime)",
            remoteBrowserSrc.contains("WindowInsets.safeDrawing"),
        )
    }

    // ---- Deliverable 2: seq 802 P0-C7 Live Input Synthesis, Codecs, & Simulator/Emulator Wiring ----

    @Test
    fun touchGestureSynthesizer_distinguishesTapFromSwipeAndClearsOnCancel() {
        val synth = DeviceTouchGestureSynthesizer()
        val key = DevicePreviewKey("local", "sim-1")

        // Short movement -> Tap
        assertNull(synth.ingest(key, DeviceTouchPhase.BEGIN, 0.50, 0.50, nowMs = 1_000L))
        assertNull(synth.ingest(key, DeviceTouchPhase.MOVE, 0.51, 0.51, nowMs = 1_040L))
        assertEquals(
            DeviceInput.Tap(0.51, 0.51),
            synth.ingest(key, DeviceTouchPhase.END, 0.51, 0.51, nowMs = 1_080L),
        )

        // Long drag -> Swipe with clamped duration
        assertNull(synth.ingest(key, DeviceTouchPhase.BEGIN, 0.20, 0.80, nowMs = 2_000L))
        assertNull(synth.ingest(key, DeviceTouchPhase.MOVE, 0.20, 0.50, nowMs = 2_120L))
        assertEquals(
            DeviceInput.Swipe(0.20, 0.80, 0.20, 0.20, 260L),
            synth.ingest(key, DeviceTouchPhase.END, 0.20, 0.20, nowMs = 2_260L),
        )

        // Clear drops interrupted gesture so a subsequent lone END becomes a Tap at its own point
        assertNull(synth.ingest(key, DeviceTouchPhase.BEGIN, 0.10, 0.90, nowMs = 3_000L))
        synth.clear(key)
        assertEquals(
            DeviceInput.Tap(0.80, 0.10),
            synth.ingest(key, DeviceTouchPhase.END, 0.80, 0.10, nowMs = 3_200L),
        )
    }

    @Test
    fun liveInputCodecs_matchCanonicalRustPhoneRelayAndRnStreamProtocols() {
        val tap = DevicePreviewLiveInput.encodePhoneRelayInput(DeviceInput.Tap(0.5, 0.25))!!
        assertEquals("tap", tap.getString("type"))
        assertEquals(5000, tap.getInt("x"))
        assertEquals(2500, tap.getInt("y"))

        val swipe = DevicePreviewLiveInput.encodePhoneRelayInput(DeviceInput.Swipe(0.1, 0.9, 0.1, 0.2, 320L))!!
        assertEquals("swipe", swipe.getString("type"))
        assertEquals(1000, swipe.getInt("x1"))
        assertEquals(9000, swipe.getInt("y1"))
        assertEquals(1000, swipe.getInt("x2"))
        assertEquals(2000, swipe.getInt("y2"))
        assertEquals(320L, swipe.getLong("durationMs"))

        assertEquals(
            "back",
            DevicePreviewLiveInput.encodePhoneRelayInput(
                DeviceInput.Button(DeviceHardwareButton.BACK),
                DevicePlatform.ANDROID,
            )!!.getString("name"),
        )
        assertNull(
            DevicePreviewLiveInput.encodePhoneRelayInput(
                DeviceInput.Button(DeviceHardwareButton.BACK),
                DevicePlatform.IOS,
            ),
        )
        assertEquals("Enter", DevicePreviewLiveInput.domKeyFromAndroidKeyEvent(KeyEvent.KEYCODE_ENTER, 0))
        assertEquals("a", DevicePreviewLiveInput.domKeyFromAndroidKeyEvent(KeyEvent.KEYCODE_A, 'a'.code))
        assertEquals("back", DevicePreviewLiveInput.encodeServeEmuKeyMessage("Escape")!!.getString("type"))
        assertEquals(66, DevicePreviewLiveInput.encodeServeEmuKeyMessage("Enter")!!.getInt("keycode"))
        assertEquals(0x28, DevicePreviewLiveInput.iosHidUsageForKey("Enter"))
        assertEquals(0x04, DevicePreviewLiveInput.iosHidUsageForKey("a"))
    }

    @Test
    fun liveDevicePreviewSource_wiresRealSimulatorAndEmulatorTapSwipeKeyButtonWithoutDropping() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        var nowMs = 10_000L
        val png = minimalPng(390, 844)
        val client = FakeDeviceRpcClient(
            liveViewDispatcher = dispatcher,
            httpGetHandler = { _, path ->
                assertEquals("/api/device/state", path)
                CoreValueResult.Success(
                    """{"hosts":[{"id":"local","label":"Mac Studio"}],
                        "devices":[
                            {"hostId":"local","id":"sim-iphone-17","platform":"ios","name":"iPhone 17","physical":false},
                            {"hostId":"local","id":"emulator-5554","platform":"android","name":"Pixel 9","physical":false}
                        ],
                        "sessions":[
                            {"threadId":"thr-1","hostId":"local","deviceId":"sim-iphone-17","platform":"ios"},
                            {"threadId":"thr-1","hostId":"local","deviceId":"emulator-5554","platform":"android"}
                        ]}""",
                )
            },
            httpBytesHandler = { _, _ -> CoreValueResult.Success(png to "image/png") },
        )
        val source = LiveDevicePreviewSource(coreClient = client, clockMs = { nowMs })
        val vm = DevicePreviewViewModel(client = source.client, threadId = "env-1::thr-1")
        val handle = source.connect("env-1::thr-1", vm)
        try {
            runCurrent()
            val simKey = DevicePreviewKey("local", "sim-iphone-17")
            val emuKey = DevicePreviewKey("local", "emulator-5554")

            source.client.sendInput(simKey, DeviceInput.Tap(0.5, 0.25))
            source.client.sendInput(simKey, DeviceInput.Touch(DeviceTouchPhase.BEGIN, 0.2, 0.8))
            nowMs += 100L
            source.client.sendInput(simKey, DeviceInput.Touch(DeviceTouchPhase.MOVE, 0.2, 0.5))
            nowMs += 150L
            source.client.sendInput(simKey, DeviceInput.Touch(DeviceTouchPhase.END, 0.2, 0.2))
            source.client.sendInput(simKey, DeviceInput.Button(DeviceHardwareButton.HOME))
            source.client.sendInput(simKey, DeviceInput.Button(DeviceHardwareButton.APP_SWITCHER))
            source.client.sendInput(emuKey, DeviceInput.Button(DeviceHardwareButton.BACK))
            source.client.sendKey(emuKey, "Enter", isDown = true)
            source.client.sendText(emuKey, "go")
            source.client.releaseHid(emuKey)

            assertTrue("Simulator/emulator touch/key/button must never post invalid /api/device/action", client.httpPosts.isEmpty())
            assertNull("Successful phoneInput calls must clear any stale action notice", vm.uiState.value.errorMessage)

            val phoneInputs = client.rpcCalls
                .filter { it.second == "device_settings" }
                .map { it.third.getJSONObject("request") }
            assertEquals(9, phoneInputs.size)

            assertEquals("phoneInput", phoneInputs[0].getString("kind"))
            assertEquals("sim-iphone-17", phoneInputs[0].getString("deviceId"))
            assertEquals("tap", phoneInputs[0].getJSONObject("input").getString("type"))
            assertEquals(5000, phoneInputs[0].getJSONObject("input").getInt("x"))
            assertEquals(2500, phoneInputs[0].getJSONObject("input").getInt("y"))

            val swipeInput = phoneInputs[1].getJSONObject("input")
            assertEquals("swipe", swipeInput.getString("type"))
            assertEquals(2000, swipeInput.getInt("x1"))
            assertEquals(8000, swipeInput.getInt("y1"))
            assertEquals(2000, swipeInput.getInt("x2"))
            assertEquals(2000, swipeInput.getInt("y2"))
            assertEquals(250L, swipeInput.getLong("durationMs"))

            assertEquals("home", phoneInputs[2].getJSONObject("input").getString("name"))
            assertEquals("appSwitcher", phoneInputs[3].getJSONObject("input").getString("name"))
            assertEquals("emulator-5554", phoneInputs[4].getString("deviceId"))
            assertEquals("back", phoneInputs[4].getJSONObject("input").getString("name"))
            assertEquals("pressKey", phoneInputs[5].getJSONObject("input").getString("type"))
            assertEquals("Enter", phoneInputs[5].getJSONObject("input").getString("key"))
            assertEquals("g", phoneInputs[6].getJSONObject("input").getString("key"))
            assertEquals("o", phoneInputs[7].getJSONObject("input").getString("key"))
            assertEquals("releaseHid", phoneInputs[8].getJSONObject("input").getString("type"))
        } finally {
            handle.close()
        }
    }

    @Test
    fun liveDevicePreviewSource_fallsBackToPhoneFrameRpcAndOmitsNonLocalHostIdOnHttpScreenshot() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val png = minimalPng(412, 915)
        val pngB64 = Base64.getEncoder().encodeToString(png)
        val client = FakeDeviceRpcClient(
            liveViewDispatcher = dispatcher,
            httpGetHandler = { _, _ ->
                CoreValueResult.Success(
                    """{"hosts":[{"id":"ssh-mac","label":"Remote Mac"}],
                        "devices":[{"hostId":"ssh-mac","id":"sim-remote-1","platform":"ios","name":"Remote Sim","physical":false}],
                        "sessions":[{"threadId":"thr-r","hostId":"ssh-mac","deviceId":"sim-remote-1","platform":"ios"}]}""",
                )
            },
            httpBytesHandler = { _, _ ->
                CoreValueResult.Failure("HTTP 404 screenshot unavailable", isUnavailable = true)
            },
            rpcHandler = { _, method, params ->
                val req = params.getJSONObject("request")
                if (method == "device_settings" && req.getString("kind") == "phoneFrame") {
                    CoreValueResult.Success(
                        JSONObject()
                            .put(
                                "deviceSettings",
                                JSONObject()
                                    .put("secureScreen", false)
                                    .put(
                                        "frame",
                                        JSONObject()
                                            .put("mimeType", "image/png")
                                            .put("width", 412)
                                            .put("height", 915)
                                            .put("dataBase64", pngB64),
                                    ),
                            )
                            .toString(),
                    )
                } else {
                    CoreValueResult.Failure("unexpected rpc", isUnavailable = true)
                }
            },
        )
        val source = LiveDevicePreviewSource(coreClient = client)
        val vm = DevicePreviewViewModel(client = source.client, threadId = "env-1::thr-r")
        val handle = source.connect("env-1::thr-r", vm)
        try {
            runCurrent()
            val httpPath = client.httpBytesCalls.first().second
            assertEquals("/api/device-hub/vendor/serve-sim/api/screenshot?device=sim-remote-1", httpPath)
            assertTrue(client.rpcCalls.any { it.second == "device_settings" && it.third.getJSONObject("request").getString("kind") == "phoneFrame" })
            assertNotNull(vm.uiState.value.frame)
            assertEquals(412, vm.uiState.value.frameWidth)
            assertEquals(915, vm.uiState.value.frameHeight)
            assertEquals(412, vm.uiState.value.screenWidth)
            assertEquals(915, vm.uiState.value.screenHeight)
        } finally {
            handle.close()
        }
    }

    @Test
    fun liveDevicePreviewSource_surfacesHonestNoticeOnLocalUiOnlyAndClearsOnceControlSucceeds() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        var allowRelay = false
        val client = FakeDeviceRpcClient(
            liveViewDispatcher = dispatcher,
            httpGetHandler = { _, _ ->
                CoreValueResult.Success(
                    """{"devices":[{"hostId":"local","id":"sim-1","platform":"ios","name":"iPhone 17","physical":false}],
                        "sessions":[{"threadId":"thr-3","hostId":"local","deviceId":"sim-1","platform":"ios"}]}""",
                )
            },
            httpBytesHandler = { _, _ -> CoreValueResult.Success(minimalPng() to "image/png") },
            rpcHandler = { _, _, _ ->
                if (allowRelay) {
                    CoreValueResult.Success("""{"accepted":true}""")
                } else {
                    CoreValueResult.Failure("local_ui_only: Settings > Devices is desktop-only")
                }
            },
        )
        val source = LiveDevicePreviewSource(coreClient = client)
        val vm = DevicePreviewViewModel(client = source.client, threadId = "env-1::thr-3")
        val handle = source.connect("env-1::thr-3", vm)
        try {
            runCurrent()
            val key = DevicePreviewKey("local", "sim-1")
            source.client.sendInput(key, DeviceInput.Tap(0.5, 0.5))
            val notice = (vm.uiState.value.errorMessage as? Wave11FText.Raw)?.text
            assertNotNull(notice)
            assertTrue("Must surface honest device-hub notice on local_ui_only", notice!!.contains("device-hub", ignoreCase = true))

            allowRelay = true
            source.client.sendInput(key, DeviceInput.Tap(0.5, 0.5))
            assertNull("Successful input must clear prior notice", vm.uiState.value.errorMessage)
        } finally {
            handle.close()
        }
    }

    // ---- C-Gate R1 P1/P2/P3 Regression Tests ----

    @Test
    fun deviceFrame_requestsFocusAndDispatchesHardwareKeyEventsToClient() {
        val client = RecordingDeviceClient()
        val emu = DevicePreview(
            hostId = "local",
            deviceId = "emulator-5554",
            threadId = "thr-kbd",
            platform = DevicePlatform.ANDROID,
            physical = false,
            name = "Pixel 9",
        )
        val vm = DevicePreviewViewModel(client, "thr-kbd")
        vm.setDevices(listOf(emu))
        vm.onFrame(emu.key, vm.uiState.value.streamGeneration, minimalPng(), 390, 844)
        vm.toggleControls()

        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        val activity = controller.get()
        try {
            activity.setContent {
                GoatNativeTheme {
                    DevicePreviewScreen(viewModel = vm, onClose = {})
                }
            }
            pumpAndLayout(activity)
            val frameNode = requireNotNull(findByTag(activity, DEVICE_PREVIEW_FRAME_TAG))
            assertEquals(true, frameNode.config.getOrNull(SemanticsProperties.Focused))

            val rootView = rootsOf(activity).first() as View
            rootView.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER))
            pump()
            assertEquals(listOf(Triple(emu.key, "Enter", true)), client.keys)
        } finally {
            controller.pause().stop().destroy()
            pump()
        }
    }

    @Test
    fun actionNotice_persistsAcrossSubsequentPolledFramesUntilInputSucceeds() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        var allowRelay = false
        var frameFetches = 0
        val client = FakeDeviceRpcClient(
            liveViewDispatcher = dispatcher,
            httpGetHandler = { _, _ ->
                CoreValueResult.Success(
                    """{"devices":[{"hostId":"local","id":"sim-1","platform":"ios","name":"iPhone 17","physical":false}],
                        "sessions":[{"threadId":"thr-notice","hostId":"local","deviceId":"sim-1","platform":"ios"}]}""",
                )
            },
            httpBytesHandler = { _, _ ->
                frameFetches++
                CoreValueResult.Success(minimalPng() to "image/png")
            },
            rpcHandler = { _, _, _ ->
                if (allowRelay) CoreValueResult.Success("""{"accepted":true}""")
                else CoreValueResult.Failure("local_ui_only: desktop-only")
            },
        )
        val source = LiveDevicePreviewSource(coreClient = client)
        val vm = DevicePreviewViewModel(client = source.client, threadId = "env-1::thr-notice")
        val handle = source.connect("env-1::thr-notice", vm)
        try {
            runCurrent()
            assertEquals(1, frameFetches)
            val key = DevicePreviewKey("local", "sim-1")
            source.client.sendInput(key, DeviceInput.Tap(0.5, 0.5))
            assertTrue(
                "Action notice must be surfaced immediately",
                (vm.uiState.value.errorMessage as? Wave11FText.Raw)?.text?.contains("device-hub", ignoreCase = true) == true,
            )

            // Advance past multiple 200ms poll cycles -> onFrame() MUST NOT wipe out the action notice.
            advanceTimeBy(HUB_STREAM_POLL_INTERVAL_MS * 3 + 50L)
            runCurrent()
            assertTrue("Multiple frames must have polled ($frameFetches)", frameFetches >= 3)
            assertTrue(
                "Action notice must persist across healthy polled frames",
                (vm.uiState.value.errorMessage as? Wave11FText.Raw)?.text?.contains("device-hub", ignoreCase = true) == true,
            )

            // Successful input clears the notice and immediately wakes the poll loop for a fresh frame.
            val fetchesBeforeSuccess = frameFetches
            allowRelay = true
            source.client.sendInput(key, DeviceInput.Tap(0.5, 0.5))
            runCurrent()
            assertNull("Successful input must clear action notice", vm.uiState.value.errorMessage)
            assertTrue("Successful input must wake frame poll immediately", frameFetches > fetchesBeforeSuccess)
        } finally {
            // Closing while poll loop is active must not throw ClosedReceiveChannelException.
            handle.close()
            runCurrent()
        }
    }

    @Test
    fun rotatedIosSimulatorTouch_emitsCanonicalPictureCoordinatesWithoutDoubleRemap() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val client = FakeDeviceRpcClient(
            liveViewDispatcher = dispatcher,
            httpGetHandler = { _, _ ->
                CoreValueResult.Success(
                    """{"devices":[{"hostId":"local","id":"sim-rot","platform":"ios","name":"iPhone 17","physical":false}],
                        "sessions":[{"threadId":"thr-rot","hostId":"local","deviceId":"sim-rot","platform":"ios"}]}""",
                )
            },
            httpBytesHandler = { _, _ -> CoreValueResult.Success(minimalPng(390, 844) to "image/png") },
        )
        val source = LiveDevicePreviewSource(coreClient = client)
        val vm = DevicePreviewViewModel(client = source.client, threadId = "env-1::thr-rot")
        val handle = source.connect("env-1::thr-rot", vm)
        try {
            runCurrent()
            // Verify mathematical inverse across all 4 orientations first.
            val sample = NormalizedDevicePoint(0.25, 0.75)
            for (orientation in DeviceOrientation.entries) {
                val remapped = remapIosTouch(sample, orientation, portraitFramebuffer = true)
                val restored = unmapIosTouch(remapped, orientation, portraitFramebuffer = true)
                assertEquals(sample.x, restored.x, 1e-9)
                assertEquals(sample.y, restored.y, 1e-9)
            }

            // Drive ViewModel.touch() -> LiveDevicePreviewSource -> PhoneRelayInput in all 3 rotated modes.
            for (orientation in listOf(
                DeviceOrientation.LANDSCAPE_LEFT,
                DeviceOrientation.LANDSCAPE_RIGHT,
                DeviceOrientation.PORTRAIT_UPSIDE_DOWN,
            )) {
                client.rpcCalls.clear()
                vm.onOrientation(orientation)
                vm.touch(DeviceTouchPhase.BEGIN, 0.0, 0.0, 100.0, 100.0, 25.0, 75.0)
                vm.touch(DeviceTouchPhase.END, 0.0, 0.0, 100.0, 100.0, 25.0, 75.0)
                runCurrent()
                val req = client.rpcCalls.single().third.getJSONObject("request").getJSONObject("input")
                assertEquals("tap", req.getString("type"))
                assertEquals("Picture x must not be double-remapped in $orientation", 2500, req.getInt("x"))
                assertEquals("Picture y must not be double-remapped in $orientation", 7500, req.getInt("y"))
            }
        } finally {
            handle.close()
        }
    }

    @Test
    fun deviceSwitchReleasesPreviousKeyAndJpegFillBytesParseDimensions() = runTest {
        val client = RecordingDeviceClient()
        val first = DevicePreview("local", "sim-1", "thr-sw", DevicePlatform.IOS, physical = false, name = "Sim 1")
        val second = DevicePreview("local", "emu-2", "thr-sw", DevicePlatform.ANDROID, physical = false, name = "Emu 2")
        val vm = DevicePreviewViewModel(client, "thr-sw")
        vm.setDevices(listOf(first, second))
        vm.onFrame(first.key, vm.uiState.value.streamGeneration, minimalPng(), 100, 200)

        // Switching devices mid-gesture releases the starting key (first.key), not the newly selected key.
        vm.selectDevice(second.key)
        vm.cancelTouch(first.key)
        runCurrent()
        assertTrue(client.releases.isNotEmpty())
        assertTrue("Releases must target starting key first.key", client.releases.all { it == first.key })

        // Spec-legal JPEG 0xFF 0xFF fill bytes before SOF0 marker must parse exact dimensions (480x800).
        val jpegWithFill = byteArrayOf(
            0xFF.toByte(), 0xD8.toByte(), // SOI
            0xFF.toByte(), 0xFF.toByte(), 0xC0.toByte(), // 0xFF fill byte + SOF0
            0x00, 0x0B, // length = 11
            0x08, // precision
            0x03, 0x20, // height = 800
            0x01, 0xE0.toByte(), // width = 480
            0x01, 0x01, 0x11, 0x00,
        )
        assertEquals(480 to 800, DevicePreviewLiveInput.parsePreviewImageDimensions(jpegWithFill))
    }
}
