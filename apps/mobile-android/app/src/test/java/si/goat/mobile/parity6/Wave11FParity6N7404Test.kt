package si.goat.mobile.parity6

import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorManager
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowSensor
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.liveview.devicepreview.AccelerationSample
import si.goat.mobile.features.liveview.devicepreview.DEFAULT_SHAKE_COOLDOWN_MS
import si.goat.mobile.features.liveview.devicepreview.DEFAULT_SHAKE_THRESHOLD_G
import si.goat.mobile.features.liveview.devicepreview.DEFAULT_SHAKE_WINDOW_MS
import si.goat.mobile.features.liveview.devicepreview.DeviceHostStatus
import si.goat.mobile.features.liveview.devicepreview.DeviceHostStatusEntry
import si.goat.mobile.features.liveview.devicepreview.DeviceHostSummary
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DevicePlatform
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewClient
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewDestination
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewHostState
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewScreen
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewSource
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.devicepreview.DeviceToolVersion
import si.goat.mobile.features.liveview.devicepreview.DeviceToolVersions
import si.goat.mobile.features.liveview.devicepreview.STANDARD_GRAVITY_MPS2
import si.goat.mobile.features.liveview.devicepreview.ShakeDetectorState
import si.goat.mobile.features.liveview.devicepreview.buildDeviceToolVersionsReport
import si.goat.mobile.features.liveview.devicepreview.evaluateShakeSample
import si.goat.mobile.features.liveview.devicepreview.shouldAutoCloseDevicePreview
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/**
 * N7-404 (RN DevicePreviewRouteScreen.tsx:132-145,167-225, shakeDetector.ts:1-25,
 * packages/client-runtime/src/state/device.ts:96-125):
 * - Device options gains Reload stream, Device tool versions (inspection result), Check device tool
 *   versions, and Retry {label} for each failed host, each with RN's conditions and states.
 * - Fullscreen controls toggle on a shake via SensorManager accelerometer registered only while shown,
 *   backed by a pure threshold + window + cooldown debounce function.
 * - Empty-list auto-close in DevicePreviewDestination fires only while the screen is focused.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave11FParity6N7404Test {
    @Before fun useAndroidMain() = Dispatchers.resetMain()
    @After fun clearTrace() = ShadowTrace.reset()

    private val sim = DevicePreview(
        hostId = "local",
        deviceId = "A1B2-SIM",
        threadId = "thr-9",
        platform = DevicePlatform.IOS,
        physical = false,
        name = "iPhone 17",
    )

    private class RecordingDevicePreviewClient : DevicePreviewClient {
        val inputs = mutableListOf<Pair<DevicePreviewKey, DeviceInput>>()
        val shutdowns = mutableListOf<DevicePreviewKey>()
        val retriedHosts = mutableListOf<String>()
        var inspectCalls = 0
        var shutdownGate: CompletableDeferred<Unit>? = null
        var retryError: Throwable? = null
        var inspectError: Throwable? = null

        override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) {
            inputs += key to input
        }

        override suspend fun shutdown(key: DevicePreviewKey) {
            shutdowns += key
            shutdownGate?.await()
        }

        override suspend fun retryHost(hostId: String) {
            retriedHosts += hostId
            retryError?.let { throw it }
        }

        override suspend fun inspectDeviceTools() {
            inspectCalls += 1
            inspectError?.let { throw it }
        }
    }

    private fun pump() = repeat(32) { shadowOf(Looper.getMainLooper()).runOneTask() }

    @Suppress("UNCHECKED_CAST")
    private fun allRoots(): List<RootForTest> {
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        val views = (global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>).toList()
        val roots = mutableListOf<RootForTest>()
        fun walk(view: View) {
            if (view is RootForTest) roots += view
            if (view is ViewGroup) {
                for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
        }
        views.forEach(::walk)
        return roots
    }

    private fun allNodes(): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        return allRoots().flatMap { collect(it.semanticsOwner.rootSemanticsNode) }
    }

    private fun allTexts(): List<String> = allNodes().flatMap { node ->
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
    }

    private fun allContentDescriptions(): List<String> = allNodes().flatMap { node ->
        node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
    }

    private fun findNodeByLabel(label: String): SemanticsNode? = allNodes().firstOrNull { n ->
        label in n.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() ||
            label in n.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
    }

    private fun clickNode(label: String) {
        val node = requireNotNull(findNodeByLabel(label)) {
            "Expected node '$label', saw texts=${allTexts()}, descs=${allContentDescriptions()}"
        }
        val action = requireNotNull(node.config.getOrNull(SemanticsActions.OnClick)?.action) {
            "Expected node '$label' to be clickable"
        }
        action()
        pump()
    }

    private fun makeSensorEvent(sensor: Sensor, values: FloatArray, timestampNs: Long): SensorEvent {
        val ctor = SensorEvent::class.java.getDeclaredConstructor(Int::class.javaPrimitiveType).apply {
            isAccessible = true
        }
        val event = ctor.newInstance(values.size)
        event.sensor = sensor
        event.timestamp = timestampNs
        System.arraycopy(values, 0, event.values, 0, values.size)
        return event
    }

    // --- Pure shake detector tests (RN shakeDetector.ts:1-25) ---

    @Test
    fun shakeDetectorRequiresTwoJoltsAboveThresholdWithinWindowAndRespectsCooldown() {
        var state = ShakeDetectorState()

        // Resting gravity (1.0g) and just below threshold (1.79g) never trigger.
        var res = evaluateShakeSample(state, AccelerationSample(0.0, 0.0, 1.0, 1_000L))
        assertFalse(res.triggered)
        state = res.nextState

        res = evaluateShakeSample(state, AccelerationSample(1.79, 0.0, 0.0, 1_100L))
        assertFalse(res.triggered)
        state = res.nextState

        // Single jolt >= 1.8g records one jolt without triggering.
        res = evaluateShakeSample(state, AccelerationSample(DEFAULT_SHAKE_THRESHOLD_G, 0.0, 0.0, 2_000L))
        assertFalse(res.triggered)
        state = res.nextState

        // Second jolt AFTER the 600ms window expires the first jolt and does not trigger.
        res = evaluateShakeSample(state, AccelerationSample(2.2, 0.0, 0.0, 2_000L + DEFAULT_SHAKE_WINDOW_MS + 1L))
        assertFalse(res.triggered)
        state = res.nextState

        // Next jolt within 600ms of the previous jolt triggers a shake.
        val shakeTime = 2_000L + DEFAULT_SHAKE_WINDOW_MS + 101L
        res = evaluateShakeSample(state, AccelerationSample(0.0, 2.1, 0.0, shakeTime))
        assertTrue(res.triggered)
        state = res.nextState

        // Jolts within the 1000ms cooldown debounce are ignored.
        res = evaluateShakeSample(state, AccelerationSample(3.0, 0.0, 0.0, shakeTime + 200L))
        assertFalse(res.triggered)
        state = res.nextState
        res = evaluateShakeSample(state, AccelerationSample(3.0, 0.0, 0.0, shakeTime + DEFAULT_SHAKE_COOLDOWN_MS - 1L))
        assertFalse(res.triggered)
        state = res.nextState

        // At/after cooldown, two jolts within window trigger again.
        res = evaluateShakeSample(state, AccelerationSample(2.0, 0.0, 0.0, shakeTime + DEFAULT_SHAKE_COOLDOWN_MS))
        assertFalse(res.triggered)
        state = res.nextState
        res = evaluateShakeSample(state, AccelerationSample(0.0, 0.0, 2.0, shakeTime + DEFAULT_SHAKE_COOLDOWN_MS + 150L))
        assertTrue(res.triggered)
    }

    @Test
    fun shakeDetectorConvertsMetersPerSecondSquaredAndIgnoresNonFinite() {
        val resting = AccelerationSample.fromMetersPerSecondSquared(
            x = 0f,
            y = 0f,
            z = STANDARD_GRAVITY_MPS2.toFloat(),
            timestampMs = 100L,
        )
        assertEquals(1.0, resting.zG, 1e-4)

        val nonFinite = evaluateShakeSample(
            ShakeDetectorState(),
            AccelerationSample(Double.NaN, 0.0, 0.0, 200L),
        )
        assertFalse(nonFinite.triggered)
        assertEquals(ShakeDetectorState(), nonFinite.nextState)
    }

    // --- Tool versions formatting & report tests (RN packages/client-runtime/src/state/device.ts:96-125) ---

    @Test
    fun toolVersionsReportMatchesRnFormattingAcrossAllStates() {
        val resources = RuntimeEnvironment.getApplication().resources
        val expectedOwnership =
            "This environment's GOAT server chooses device tool versions for itself and its SSH hosts. " +
                "Update that server to receive newer tool versions; updating only your browser or mobile app does not update a remote server."

        // 1. Unchecked tools fall back to hostStatuses[hostId].detail.
        val uncheckedState = DevicePreviewHostState(
            hosts = listOf(DeviceHostSummary(id = "local", label = "mac-studio", tools = null)),
            hostStatuses = mapOf("local" to DeviceHostStatusEntry(DeviceHostStatus.FAILED, detail = "Host unreachable")),
        )
        assertEquals(
            expectedOwnership + "\n\n" +
                "Versions have not been checked. Reconnect the host and check versions.\n\n" +
                "Device tool versions have not been checked.\n" +
                "Host unreachable",
            buildDeviceToolVersionsReport(uncheckedState, "local").format(resources),
        )

        // 2. Up-to-date hub with empty agent slot omits agent line.
        val upToDateTools = DeviceToolVersions(
            hub = DeviceToolVersion(
                requiredVersion = "0.19.1",
                installedVersions = listOf("0.19.1"),
                runningVersion = "0.19.1",
            ),
            agent = DeviceToolVersion(requiredVersion = "", installedVersions = emptyList(), runningVersion = null),
        )
        val upToDateState = DevicePreviewHostState(
            hosts = listOf(DeviceHostSummary(id = "local", label = "mac-studio", tools = upToDateTools)),
        )
        assertEquals(
            expectedOwnership + "\n\n" +
                "Required tools are installed automatically when needed. Checking versions does not install or start anything.\n\n" +
                "Device hub: installed 0.19.1; required 0.19.1; running 0.19.1.\n",
            buildDeviceToolVersionsReport(upToDateState, "local").format(resources),
        )

        // 3. Outdated hub + mixed-version peer agent + toolInspectionError winning over hostStatuses detail.
        val outdatedTools = DeviceToolVersions(
            hub = DeviceToolVersion(
                requiredVersion = "0.20.0",
                installedVersions = listOf("0.19.1"),
                runningVersion = null,
            ),
            agent = DeviceToolVersion(
                requiredVersion = "0.21.0",
                installedVersions = listOf("0.21.0"),
                runningVersion = null,
            ),
        )
        val outdatedState = DevicePreviewHostState(
            hosts = listOf(
                DeviceHostSummary(
                    id = "ssh-1",
                    label = "linux-box",
                    tools = outdatedTools,
                    toolInspectionError = "ssh: timeout",
                ),
            ),
            hostStatuses = mapOf("ssh-1" to DeviceHostStatusEntry(DeviceHostStatus.READY, detail = "ignored")),
        )
        assertEquals(
            expectedOwnership + "\n\n" +
                "Update pending. Required tools will install automatically when next used. The host needs network access; an older install is not used as a fallback.\n\n" +
                "Device hub: installed 0.19.1; required 0.20.0.\n" +
                "Agent tools: installed 0.21.0; required 0.21.0.\n" +
                "ssh: timeout",
            buildDeviceToolVersionsReport(outdatedState, "ssh-1").format(resources),
        )

        // 4. Empty installedVersions renders "none" and does NOT report update pending.
        val notInstalledTools = DeviceToolVersions(
            hub = DeviceToolVersion(requiredVersion = "0.20.0", installedVersions = emptyList(), runningVersion = null),
        )
        val notInstalledState = DevicePreviewHostState(
            hosts = listOf(DeviceHostSummary(id = "local", label = "mac-studio", tools = notInstalledTools)),
        )
        val notInstalledFormatted = buildDeviceToolVersionsReport(notInstalledState, "local").format(resources)
        assertTrue(notInstalledFormatted.contains("Required tools are installed automatically when needed."))
        assertTrue(notInstalledFormatted.contains("Device hub: installed none; required 0.20.0."))
    }

    // --- ViewModel actions & states for Device options (RN DevicePreviewRouteScreen.tsx:167-225) ---

    @Test
    fun viewModelGatingForReloadRetryHostInspectToolsAndDialog() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        try {
            val client = RecordingDevicePreviewClient()
            val vm = DevicePreviewViewModel(client, "thr-9")

            // Without a preview, Reload stream is disabled and reloadStream() is a no-op.
            assertFalse(vm.uiState.value.canReloadStream)
            vm.reloadStream()
            assertEquals(0L, vm.uiState.value.reloadAttempt)

            // With a preview, Reload stream disconnects input, clears frame, bumps generation & reloadAttempt,
            // and invalidates frames from the old generation.
            vm.setDevices(listOf(sim))
            val genBefore = vm.uiState.value.streamGeneration
            vm.onFrame(sim.key, genBefore, byteArrayOf(7), 10, 20)
            assertTrue(vm.uiState.value.inputConnected)
            assertTrue(vm.uiState.value.canReloadStream)

            vm.reloadStream()
            assertFalse(vm.uiState.value.inputConnected)
            assertNull(vm.uiState.value.frame)
            assertEquals(1L, vm.uiState.value.reloadAttempt)
            assertEquals(genBefore + 1L, vm.uiState.value.streamGeneration)
            vm.onFrame(sim.key, genBefore, byteArrayOf(9), 10, 20)
            assertFalse("Stale frame from old generation must be dropped", vm.uiState.value.inputConnected)

            // While shutting down, Reload stream is disabled and no-ops.
            client.shutdownGate = CompletableDeferred()
            vm.shutdown()
            assertTrue(vm.uiState.value.shuttingDown)
            assertFalse(vm.uiState.value.canReloadStream)
            vm.reloadStream()
            assertEquals(1L, vm.uiState.value.reloadAttempt)
            client.shutdownGate?.complete(Unit)
            assertFalse(vm.uiState.value.shuttingDown)

            // Retry host and tool inspection obey supportsHostRetry / supportsToolInspection and status == FAILED.
            val hostA = DeviceHostSummary(id = "local", label = "mac-studio")
            val hostB = DeviceHostSummary(id = "ssh-1", label = "build-linux")
            val hostC = DeviceHostSummary(id = "ssh-2", label = "mac-mini")
            vm.setHostState(
                DevicePreviewHostState(
                    supportsHostRetry = false,
                    supportsToolInspection = false,
                    hosts = listOf(hostA, hostB, hostC),
                    hostStatuses = mapOf(
                        "local" to DeviceHostStatusEntry(DeviceHostStatus.READY),
                        "ssh-1" to DeviceHostStatusEntry(DeviceHostStatus.FAILED),
                        "ssh-2" to DeviceHostStatusEntry(DeviceHostStatus.FAILED),
                    ),
                ),
            )
            assertTrue(vm.uiState.value.failedHostsToRetry.isEmpty())
            assertFalse(vm.uiState.value.canCheckDeviceToolVersions)
            vm.retryHost("ssh-1")
            vm.checkDeviceToolVersions()
            assertTrue(client.retriedHosts.isEmpty())
            assertEquals(0, client.inspectCalls)

            vm.setHostState(
                vm.uiState.value.hostState.copy(supportsHostRetry = true, supportsToolInspection = true),
            )
            assertEquals(listOf("ssh-1", "ssh-2"), vm.uiState.value.failedHostsToRetry.map { it.id })
            assertTrue(vm.uiState.value.canCheckDeviceToolVersions)

            vm.retryHost("local") // READY host is ignored.
            vm.retryHost("ssh-1")
            vm.checkDeviceToolVersions()
            assertEquals(listOf("ssh-1"), client.retriedHosts)
            assertEquals(1, client.inspectCalls)

            // Failure in retryHost surfaces errorMessage cleanly.
            client.retryError = IllegalStateException("host down")
            vm.retryHost("ssh-2")
            assertEquals(Wave11FText.Raw("host down"), vm.uiState.value.errorMessage)

            // Tool versions dialog open/dismiss.
            assertFalse(vm.uiState.value.showToolVersionsDialog)
            vm.openToolVersions()
            assertTrue(vm.uiState.value.showToolVersionsDialog)
            vm.dismissToolVersions()
            assertFalse(vm.uiState.value.showToolVersionsDialog)
        } finally {
            Dispatchers.resetMain()
        }
    }

    // --- Focus-gated empty-list auto-close (RN DevicePreviewRouteScreen.tsx:132-134) ---

    @Test
    fun shouldAutoCloseTruthTableMatchesRn() {
        assertFalse(shouldAutoCloseDevicePreview(isFocused = false, hasLoadedDevices = true, threadPreviewCount = 0))
        assertFalse(shouldAutoCloseDevicePreview(isFocused = true, hasLoadedDevices = false, threadPreviewCount = 0))
        assertFalse(shouldAutoCloseDevicePreview(isFocused = true, hasLoadedDevices = true, threadPreviewCount = 1))
        assertTrue(shouldAutoCloseDevicePreview(isFocused = true, hasLoadedDevices = true, threadPreviewCount = 0))
    }

    @Test
    fun emptyListDoesNotAutoCloseWhileUnfocusedAndClosesOnceRefocused() {
        val devicesFlow = MutableStateFlow<List<DevicePreview>?>(listOf(sim))
        val client = RecordingDevicePreviewClient()
        var closeCount = 0
        val source = object : DevicePreviewSource {
            override val devices = devicesFlow
            override val loadError = MutableStateFlow<si.goat.mobile.features.liveview.overlay.Wave11FText?>(null)
            override val hostState = MutableStateFlow(DevicePreviewHostState())
            override val client = client
            override fun retryLoad() = Unit
            override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
                viewModel.onFrame(
                    viewModel.uiState.value.selectedKey,
                    viewModel.uiState.value.streamGeneration,
                    byteArrayOf(1),
                    10,
                    10,
                )
                return AutoCloseable {}
            }
        }
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    DevicePreviewDestination(
                        threadId = "thr-9",
                        source = source,
                        onClose = { closeCount += 1 },
                    )
                }
            }
            pump()
            assertEquals(0, closeCount)

            // Unfocus (pause/stop), then empty devices: must NOT close while unfocused.
            controller.pause().stop()
            pump()
            devicesFlow.value = emptyList()
            pump()
            assertEquals("Auto-close must not fire while unfocused", 0, closeCount)

            // Refocus while list is still empty: now auto-close fires (RN line 132-134).
            controller.start().resume()
            pump()
            assertEquals("Auto-close must fire once screen regains focus with empty list", 1, closeCount)
        } finally {
            controller.pause().stop().destroy()
            pump()
        }
    }

    // --- Device options UI + Reload reconnect + Tool versions AlertDialog ---

    @Test
    fun deviceOptionsMenuActionsAndToolVersionsDialogWorkEndToEnd() {
        val client = RecordingDevicePreviewClient()
        val devicesFlow = MutableStateFlow<List<DevicePreview>?>(listOf(sim))
        val hostStateFlow = MutableStateFlow(
            DevicePreviewHostState(
                supportsHostRetry = true,
                supportsToolInspection = true,
                hosts = listOf(
                    DeviceHostSummary(
                        id = "local",
                        label = "mac-studio",
                        tools = DeviceToolVersions(
                            hub = DeviceToolVersion("0.19.1", listOf("0.19.1"), "0.19.1"),
                        ),
                    ),
                    DeviceHostSummary(id = "ssh-1", label = "build-linux"),
                ),
                hostStatuses = mapOf(
                    "local" to DeviceHostStatusEntry(DeviceHostStatus.READY),
                    "ssh-1" to DeviceHostStatusEntry(DeviceHostStatus.FAILED, detail = "SSH failed"),
                ),
            ),
        )
        var connectCount = 0
        var closedFeedCount = 0
        val source = object : DevicePreviewSource {
            override val devices = devicesFlow
            override val loadError = MutableStateFlow<si.goat.mobile.features.liveview.overlay.Wave11FText?>(null)
            override val hostState = hostStateFlow
            override val client = client
            override fun retryLoad() = Unit
            override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
                connectCount += 1
                viewModel.onFrame(
                    viewModel.uiState.value.selectedKey,
                    viewModel.uiState.value.streamGeneration,
                    byteArrayOf(1),
                    10,
                    10,
                )
                return AutoCloseable { closedFeedCount += 1 }
            }
        }
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    DevicePreviewDestination(
                        threadId = "thr-9",
                        source = source,
                        onClose = {},
                    )
                }
            }
            pump()
            assertEquals(1, connectCount)

            // Open Device options and verify all 4 RN items are present (and READY host is not in Retry list).
            clickNode("Device options")
            val menuTexts = allTexts() + allContentDescriptions()
            assertTrue("Expected Retry build-linux, saw $menuTexts", "Retry build-linux" in menuTexts)
            assertFalse("READY host must not appear in Retry list", "Retry mac-studio" in menuTexts)
            assertTrue("Expected Check device tool versions, saw $menuTexts", "Check device tool versions" in menuTexts)
            assertTrue("Expected Device tool versions, saw $menuTexts", "Device tool versions" in menuTexts)
            assertTrue("Expected Reload stream, saw $menuTexts", "Reload stream" in menuTexts)

            // Tap Retry build-linux.
            clickNode("Retry build-linux")
            assertEquals(listOf("ssh-1"), client.retriedHosts)

            // Tap Check device tool versions.
            clickNode("Device options")
            clickNode("Check device tool versions")
            assertEquals(1, client.inspectCalls)

            // Tap Device tool versions -> opens AlertDialog with formatted inspection result -> tap OK dismisses.
            clickNode("Device options")
            clickNode("Device tool versions")
            val dialogTexts = allTexts()
            assertTrue("Expected AlertDialog title", "Device tool versions" in dialogTexts)
            assertTrue(
                "Expected hub version line in AlertDialog, saw $dialogTexts",
                dialogTexts.any { it.contains("Device hub: installed 0.19.1; required 0.19.1; running 0.19.1.") },
            )
            clickNode("OK")
            assertFalse(
                "AlertDialog should dismiss after OK",
                allTexts().any { it.contains("Device hub: installed 0.19.1; required 0.19.1; running 0.19.1.") },
            )

            // Tap Reload stream -> closes previous feed and reconnects.
            clickNode("Device options")
            clickNode("Reload stream")
            assertEquals(1, closedFeedCount)
            assertEquals(2, connectCount)
        } finally {
            controller.pause().stop().destroy()
            pump()
        }
    }

    // --- SensorManager registration lifecycle and live shake toggling ---

    @Test
    fun accelerometerListenerRegistersOnlyWhileShownAndTogglesControlsOnShake() {
        val client = RecordingDevicePreviewClient()
        val vm = DevicePreviewViewModel(client, "thr-9")
        vm.setDevices(listOf(sim))
        vm.onFrame(sim.key, vm.uiState.value.streamGeneration, byteArrayOf(1), 10, 10)

        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        val sensorManager = controller.get().getSystemService(Context.SENSOR_SERVICE) as SensorManager
        val shadowSm = shadowOf(sensorManager)
        val accelerometer = ShadowSensor.newInstance(Sensor.TYPE_ACCELEROMETER)
        shadowSm.addSensor(accelerometer)
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    DevicePreviewScreen(viewModel = vm, onClose = {})
                }
            }
            pump()
            assertEquals("Expected one accelerometer listener while shown", 1, shadowSm.listeners.size)
            assertTrue(vm.uiState.value.controlsVisible)

            // Deliver two strong jolts (~2.5g) within 600ms -> hides controls.
            val strongMps2 = (2.5 * STANDARD_GRAVITY_MPS2).toFloat()
            shadowSm.sendSensorEventToListeners(
                makeSensorEvent(accelerometer, floatArrayOf(strongMps2, 0f, 0f), 10_000L * 1_000_000L),
            )
            shadowSm.sendSensorEventToListeners(
                makeSensorEvent(accelerometer, floatArrayOf(0f, strongMps2, 0f), 10_200L * 1_000_000L),
            )
            pump()
            assertFalse("Shake must toggle fullscreen controls off", vm.uiState.value.controlsVisible)

            // Another jolt pair during 1000ms cooldown is debounced.
            shadowSm.sendSensorEventToListeners(
                makeSensorEvent(accelerometer, floatArrayOf(strongMps2, 0f, 0f), 10_400L * 1_000_000L),
            )
            shadowSm.sendSensorEventToListeners(
                makeSensorEvent(accelerometer, floatArrayOf(strongMps2, 0f, 0f), 10_600L * 1_000_000L),
            )
            pump()
            assertFalse("Cooldown must ignore rapid repeat jolts", vm.uiState.value.controlsVisible)

            // After 1000ms cooldown, another shake toggles controls back on.
            shadowSm.sendSensorEventToListeners(
                makeSensorEvent(accelerometer, floatArrayOf(strongMps2, 0f, 0f), 11_300L * 1_000_000L),
            )
            shadowSm.sendSensorEventToListeners(
                makeSensorEvent(accelerometer, floatArrayOf(0f, 0f, strongMps2), 11_500L * 1_000_000L),
            )
            pump()
            assertTrue("Shake after cooldown must toggle controls back on", vm.uiState.value.controlsVisible)

            // Stopping the screen unregisters the listener; resuming re-registers it.
            controller.pause().stop()
            pump()
            assertTrue("Listener must unregister when screen is stopped", shadowSm.listeners.isEmpty())

            controller.start().resume()
            pump()
            assertEquals("Listener must re-register when screen resumes", 1, shadowSm.listeners.size)
        } finally {
            controller.pause().stop().destroy()
            pump()
        }
        assertTrue("Listener must unregister on destroy", shadowSm.listeners.isEmpty())
    }

    @Test
    fun embeddedPreviewDoesNotRegisterAccelerometerListener() {
        val vm = DevicePreviewViewModel(RecordingDevicePreviewClient(), "thr-9")
        vm.setDevices(listOf(sim))
        vm.onFrame(sim.key, vm.uiState.value.streamGeneration, byteArrayOf(1), 10, 10)

        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        val sensorManager = controller.get().getSystemService(Context.SENSOR_SERVICE) as SensorManager
        val shadowSm = shadowOf(sensorManager)
        shadowSm.addSensor(ShadowSensor.newInstance(Sensor.TYPE_ACCELEROMETER))
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    DevicePreviewScreen(viewModel = vm, onClose = {}, embedded = true)
                }
            }
            pump()
            assertTrue("Embedded preview must not register shake listener", shadowSm.listeners.isEmpty())
        } finally {
            controller.pause().stop().destroy()
            pump()
        }
    }
}
