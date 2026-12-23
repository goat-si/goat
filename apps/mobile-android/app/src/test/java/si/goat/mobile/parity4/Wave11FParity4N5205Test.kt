package si.goat.mobile.parity4

import android.os.Looper
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.resetMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DeviceLiveAccess
import si.goat.mobile.features.liveview.devicepreview.DevicePlatform
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewClient
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewHostState
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewSource
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.registerWorkspaceDestinations

/**
 * N5-205: ThreadDevicePreview carries optional `deviceKey` (RN DevicePreviewRouteScreen.tsx:61-83,107)
 * through links and workspace registration as the initial device selection, and DeviceStreamPane renders
 * RN's device-list load failure message with a Retry button (DevicePreviewRouteScreen.tsx:322-330).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave11FParity4N5205Test {
    @Before fun useAndroidMain() = Dispatchers.resetMain()
    @After fun clearTrace() = ShadowTrace.reset()

    private val ref = GoatThreadRef("env-1", "thr-9")
    private val sim = DevicePreview(
        hostId = "local",
        deviceId = "A1B2-SIM",
        threadId = "thr-9",
        platform = DevicePlatform.IOS,
        physical = false,
        name = "iPhone 17",
    )
    private val emulator = DevicePreview(
        hostId = "mbp",
        deviceId = "emulator-5554",
        threadId = "thr-9",
        platform = DevicePlatform.ANDROID,
        physical = false,
        name = "Pixel 9",
    )
    private val emulatorRouteKey = """["mbp","emulator-5554"]"""

    private val noopClient = object : DevicePreviewClient {
        override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) = Unit
        override suspend fun shutdown(key: DevicePreviewKey) = Unit
        override suspend fun retryHost(hostId: String) = Unit
        override suspend fun inspectDeviceTools() = Unit
    }

    private lateinit var root: RootForTest

    private fun allNodes(): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        return collect(root.semanticsOwner.rootSemanticsNode)
    }

    private fun allTexts(): List<String> = allNodes().flatMap { node ->
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
    }

    private fun mounted(content: @Composable () -> Unit, verify: () -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        // Bounded task pump: DeviceStreamPane renders an infinite CircularProgressIndicator while loading,
        // so unbounded Looper.idle() can spin Choreographer frames in Robolectric.
        fun pump() = repeat(32) { shadowOf(Looper.getMainLooper()).runOneTask() }
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme { content() }
            }
            pump()
            verify()
        } finally {
            controller.pause().stop().destroy()
            pump()
        }
    }

    private fun workspaceRegistry(source: DevicePreviewSource): Pair<GoatDestinationRegistry, GoatNavigator> {
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = UnboundGoatCoreClient(),
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = false,
                devicePreviewSource = source,
            ) { null }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        return registry to navigator
    }

    @Test
    fun deepLinkParsesDeviceKeyAndDefaultsToNull() {
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadDevicePreview(ref, deviceKey = emulatorRouteKey)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/devices?deviceKey=%5B%22mbp%22%2C%22emulator-5554%22%5D"),
        )
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadDevicePreview(ref)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/devices"),
        )
    }

    @Test
    fun initialDeviceKeySelectsMatchingPreviewAndFallsBackWhenMissing() {
        val targeted = DevicePreviewViewModel(noopClient, "thr-9", initialDeviceKey = emulatorRouteKey)
        targeted.setDevices(listOf(sim, emulator))
        assertEquals(emulator.key, targeted.uiState.value.selected?.key)
        assertEquals(Wave11FText.Raw("Pixel 9"), targeted.uiState.value.selected?.displayName)

        // Unknown key falls back to the first preview (RN selectedThreadDevicePreview).
        val missing = DevicePreviewViewModel(noopClient, "thr-9", initialDeviceKey = """["mbp","gone"]""")
        missing.setDevices(listOf(sim, emulator))
        assertEquals(sim.key, missing.uiState.value.selected?.key)
    }

    @Test
    fun workspaceRegistrationPassesInitialDeviceKeyToDestination() {
        var connectedVm: DevicePreviewViewModel? = null
        val devicesFlow = MutableStateFlow<List<DevicePreview>?>(listOf(sim, emulator))
        val source = object : DevicePreviewSource {
            override val devices = devicesFlow
            override val loadError = MutableStateFlow<si.goat.mobile.features.liveview.overlay.Wave11FText?>(null)
            override val hostState = MutableStateFlow(DevicePreviewHostState())
            override val client = noopClient
            override fun retryLoad() = Unit
            override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
                connectedVm = viewModel
                // Prevent CircularProgressIndicator spin while proving selection and title.
                viewModel.onFrame(viewModel.uiState.value.selectedKey, viewModel.uiState.value.streamGeneration, byteArrayOf(1), 10, 10)
                return AutoCloseable {}
            }
        }
        val (registry, navigator) = workspaceRegistry(source)
        val route = GoatRoute.ThreadDevicePreview(ref, deviceKey = emulatorRouteKey)

        mounted({
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                registry.Content(route)
            }
        }) {
            val vm = requireNotNull(connectedVm)
            assertEquals(emulator.key, vm.uiState.value.selected?.key)
            assertTrue("Expected Pixel 9 title", "Pixel 9" in allTexts())
        }
    }

    @Test
    fun deviceLoadFailureRendersRnErrorMessageAndRetryCallsSourceRetry() {
        var retryCalls = 0
        val devicesFlow = MutableStateFlow<List<DevicePreview>?>(null)
        val loadErrorFlow = MutableStateFlow<si.goat.mobile.features.liveview.overlay.Wave11FText?>(si.goat.mobile.features.liveview.overlay.Wave11FText.Raw("Could not reach device host"))
        val source = object : DevicePreviewSource {
            override val devices = devicesFlow
            override val loadError = loadErrorFlow
            override val hostState = MutableStateFlow(DevicePreviewHostState())
            override val client = noopClient
            override fun retryLoad() {
                retryCalls += 1
            }
            override fun connect(threadId: String, viewModel: DevicePreviewViewModel) = AutoCloseable {}
        }
        val (registry, navigator) = workspaceRegistry(source)
        val route = GoatRoute.ThreadDevicePreview(ref)

        mounted({
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                registry.Content(route)
            }
        }) {
            assertTrue("Expected host error message", "Could not reach device host" in allTexts())
            val retryButton = allNodes().firstOrNull { node ->
                "Retry" in node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() ||
                    "Retry" in node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
            }
            requireNotNull(retryButton) { "Expected Retry button in DeviceStreamPane" }
            val onClick = requireNotNull(retryButton.config.getOrNull(SemanticsActions.OnClick)?.action) {
                "Expected Retry button to be clickable"
            }
            onClick()
            assertEquals(1, retryCalls)
        }
    }

    @Test
    fun liveAccessOffTakesPrecedenceOverDeviceLoadFailure() {
        var connectedVm: DevicePreviewViewModel? = null
        val source = object : DevicePreviewSource {
            override val devices = MutableStateFlow<List<DevicePreview>?>(null)
            override val loadError = MutableStateFlow<si.goat.mobile.features.liveview.overlay.Wave11FText?>(si.goat.mobile.features.liveview.overlay.Wave11FText.Raw("Could not reach device host"))
            override val hostState = MutableStateFlow(DevicePreviewHostState())
            override val client = noopClient
            override fun retryLoad() = Unit
            override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
                connectedVm = viewModel
                viewModel.setLiveAccess(DeviceLiveAccess.OFF)
                return AutoCloseable {}
            }
        }
        val (registry, navigator) = workspaceRegistry(source)

        mounted({
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                registry.Content(GoatRoute.ThreadDevicePreview(ref))
            }
        }) {
            requireNotNull(connectedVm)
            assertFalse("Privacy curtain must win over loadError", "Could not reach device host" in allTexts())
            assertTrue(
                "This machine does not share its phones and simulators with other devices." in allTexts(),
            )
        }
    }

    @Test
    fun devicePreviewKeyRouteSerializationMatchesRnJsonTuple() {
        val plain = DevicePreviewKey("local", "A1B2-SIM")
        assertEquals("""["local","A1B2-SIM"]""", plain.toRouteKey())
        assertEquals(plain, DevicePreviewKey.parse(plain.toRouteKey()))

        val special = DevicePreviewKey("a/b", "x\"y\\z")
        assertEquals("""["a/b","x\"y\\z"]""", special.toRouteKey())
        assertEquals(special, DevicePreviewKey.parse(special.toRouteKey()))
        assertEquals(DevicePreviewKey("a/b", "c"), DevicePreviewKey.parse("""["a\/b","c"]"""))

        assertEquals(null, DevicePreviewKey.parse(null))
        assertEquals(null, DevicePreviewKey.parse(""))
        assertEquals(null, DevicePreviewKey.parse("not-json"))
        assertEquals(null, DevicePreviewKey.parse("""["only-one"]"""))
        assertEquals(null, DevicePreviewKey.parse("""["a","b","c"]"""))
    }
}
