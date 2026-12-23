package si.goat.mobile

import android.content.Intent
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ApplicationProvider
import java.time.Duration
import kotlinx.coroutines.flow.MutableStateFlow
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
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTextAppearance
import si.goat.mobile.designsystem.theme.LocalGoatTextAppearance
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DevicePlatform
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewClient
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewHostState
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewSource
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.devicepreview.threadDevicePreviews
import si.goat.mobile.features.liveview.overlay.decodeWave11FRemoteTarget
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.voice.live.LiveVoiceByokProvider
import si.goat.mobile.features.voice.live.LiveVoiceCallEntry
import si.goat.mobile.features.voice.live.LiveVoiceCallHost
import si.goat.mobile.features.voice.live.LiveVoiceCallStore
import si.goat.mobile.features.voice.live.LiveVoiceCallTarget
import si.goat.mobile.features.voice.live.LiveVoiceSessionController
import si.goat.mobile.features.voice.live.LiveVoiceV2SessionState
import si.goat.mobile.features.voice.live.LiveVoiceV2UiSnapshot
import si.goat.mobile.features.voice.live.rememberThreadLiveVoiceEntry
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.liveViewThreadKey
import si.goat.mobile.navigation.registerWorkspaceDestinations
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Android Beta .21: the pieces that join separate slices at the app root, the thread screen and the live views. */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class Beta21IntegratorWiringTest {
    private val cleanups = ArrayDeque<() -> Unit>()

    @Before
    fun setUp() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
    }

    @After
    fun tearDown() {
        LiveVoiceCallStore.Default.end()
        while (cleanups.isNotEmpty()) cleanups.removeLast().invoke()
        idle()
    }

    @Test
    fun theAppRootDrawsTheLiveCallAboveTheNavigationHost() {
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        val activity = Robolectric.buildActivity(MainActivity::class.java, Intent(app, MainActivity::class.java)).setup()
        cleanups.addLast { activity.pause().stop().destroy() }
        idle()
        val call = Controller()
        entry("thr-1") { call }.open()
        idle()
        assertTrue("Minimize call" in windowLabels(activity))

        LiveVoiceCallStore.Default.minimize()
        idle()
        val folded = windowLabels(activity)
        assertTrue("The pill must be on screen: $folded", "Open live voice" in folded)
        assertTrue(call.snapshot.value.isActive)
    }

    @Test
    fun leavingAThreadFoldsItsRunningCallAndNeverEndsIt() {
        val shown = mutableStateOf<String?>("thr-1")
        val client = PreviewGoatCoreClient()
        render { shown.value?.let { rememberThreadLiveVoiceEntry(client, "env-1", it, "Thread") } }
        val call = Controller()
        entry("thr-1") { call }.open()
        assertEquals(true, LiveVoiceCallStore.Default.call.value?.expanded)

        shown.value = "thr-2"
        idle()
        assertEquals("Another conversation folds the call", false, LiveVoiceCallStore.Default.call.value?.expanded)

        LiveVoiceCallStore.Default.expand()
        shown.value = null
        idle()
        assertEquals(false, LiveVoiceCallStore.Default.call.value?.expanded)
        assertEquals(0, call.disposed)
        assertTrue(call.snapshot.value.isActive)
    }

    @Test
    fun backFoldsTheCallBeforeItLeavesAPageWhenBothAppearTogether() {
        // What a recreated activity does: the page and the open card are both there from the first frame.
        val registry = GoatDestinationRegistry().apply { register(GoatRouteName.Decisions) {} }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.navigate(GoatRoute.Decisions)
        entry("thr-1") { Controller() }.open()
        val activity = render {
            LiveVoiceCallHost()
            GoatNavigationHost(navigator = navigator) {}
        }
        repeat(5) { idle(50) } // Short steps let each frame ask for the next one.

        activity.onBackPressedDispatcher.onBackPressed()
        idle()
        assertEquals(false, LiveVoiceCallStore.Default.call.value?.expanded)
        assertEquals(1, navigator.stack.size)
        activity.onBackPressedDispatcher.onBackPressed()
        idle()
        assertEquals(0, navigator.stack.size)
    }

    @Test
    fun dictationAndACallNeverShareTheMicrophone() {
        var dictating = true
        val call = Controller()
        val button = LiveVoiceCallEntry(LiveVoiceCallTarget("env-1", "thread:thr-1", "Thread"), isDictating = { dictating }) { call }
        button.open()
        assertNull("Dictation keeps the microphone", LiveVoiceCallStore.Default.call.value)
        dictating = false
        button.open()
        assertEquals(1, call.started)
    }

    @Test
    fun aNewTitleKeepsTheOpenCard() {
        val title = mutableStateOf("Old")
        val client = PreviewGoatCoreClient()
        render { rememberThreadLiveVoiceEntry(client, "env-1", "thr-1", title.value) }
        entry("thr-1") { Controller() }.open()
        title.value = "New"
        idle()
        assertEquals(true, LiveVoiceCallStore.Default.call.value?.expanded)
    }

    @Test
    fun aSecondEntryShowsTheRunningCallAndStartsNothing() {
        val first = Controller()
        entry("thr-1") { first }.open()
        entry("thr-1") { error("one call per app") }.open()
        LiveVoiceCallStore.Default.minimize()
        entry("thr-2") { error("one call per app") }.open()
        assertEquals("thread:thr-1", LiveVoiceCallStore.Default.call.value?.target?.targetRef)
        assertEquals(true, LiveVoiceCallStore.Default.call.value?.expanded)
        assertEquals(1, first.started)
    }

    @Test
    fun renderMathOffReachesRichContentAndACallerMayStillTurnItOff() {
        assertTrue(mathIn(setting = true, scope = true))
        assertFalse(mathIn(setting = false, scope = true))
        assertFalse(mathIn(setting = true, scope = false))
    }

    @Test
    fun theFullBrowserViewOpensOnTheThreadsOwnMachine() {
        val source = BrowserSource()
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                UnboundGoatCoreClient(), ThreadDraftStore(), isPreviewDemoActive = false, remoteBrowserSource = source,
            ) { null }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        render { GoatNavigationHost(navigator = navigator) {} }
        navigator.navigate(GoatRoute.ThreadBrowserPreview(GoatThreadRef("hub-2", "goat2-remote:node-9:thr-1"), tabId = "tab-1"))
        idle()

        val target = decodeWave11FRemoteTarget(source.connected.single())
        assertEquals("hub-2", target.transportEnvironmentId)
        assertEquals("thr-1", target.rawThreadId)
        assertEquals("node-9", target.machineRefJson?.getString("nodeId"))

        val local = decodeWave11FRemoteTarget(liveViewThreadKey(GoatThreadRef("hub-2", "thr-1"), isPreviewDemoActive = false))
        assertEquals("hub-2", local.transportEnvironmentId)
        assertEquals("thr-1", local.rawThreadId)
        assertNull(local.machineRefJson)
        assertEquals("thr-1", liveViewThreadKey(GoatThreadRef("hub-2", "thr-1"), isPreviewDemoActive = true))
    }

    @Test
    fun theFullDeviceViewOpensOnTheThreadsOwnMachineAndStaysOpen() {
        val source = DeviceSource()
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                UnboundGoatCoreClient(), ThreadDraftStore(), isPreviewDemoActive = false, devicePreviewSource = source,
            ) { null }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        render { GoatNavigationHost(navigator = navigator) {} }
        val route = GoatRoute.ThreadDevicePreview(GoatThreadRef("hub-2", "thr-1"))
        navigator.navigate(route)
        idle()

        val target = decodeWave11FRemoteTarget(source.connected.single())
        assertEquals("hub-2", target.transportEnvironmentId)
        assertEquals("thr-1", target.rawThreadId)
        assertEquals("The device belongs to this thread, so the view must not close itself", route, navigator.topRoute)
    }

    @Test
    fun devicesOfAThreadMatchByMachineWhenBothSidesNameOne() {
        fun device(threadId: String) = DevicePreview("mac", "d-$threadId", threadId, DevicePlatform.ANDROID, physical = false)
        val bare = device("thr-1")
        val here = device(HostScopedThreadId.format("hub-2", "thr-1"))
        val elsewhere = device(HostScopedThreadId.format("hub-3", "thr-1"))
        val all = listOf(bare, here, elsewhere, device("thr-2"))
        assertEquals(listOf(bare, here), threadDevicePreviews(all, HostScopedThreadId.format("hub-2", "thr-1")))
        assertEquals(listOf(bare, here, elsewhere), threadDevicePreviews(all, "thr-1"))
    }

    private fun mathIn(setting: Boolean, scope: Boolean): Boolean {
        var seen: Boolean? = null
        render {
            CompositionLocalProvider(LocalGoatTextAppearance provides GoatTextAppearance(renderMath = setting)) {
                ProvideRichContent(
                    RichContentScope(PreviewGoatCoreClient(), "env-1", "thr-1", "Mac", mathRenderingEnabled = scope),
                ) { seen = LocalRichContentScope.current?.mathRenderingEnabled }
            }
        }
        return checkNotNull(seen)
    }

    private fun entry(threadId: String, create: () -> LiveVoiceSessionController) =
        LiveVoiceCallEntry(LiveVoiceCallTarget("env-1", "thread:$threadId", "Thread")) { create() }

    private fun render(content: @Composable () -> Unit): ComponentActivity {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        cleanups.addLast { activity.pause().stop().destroy() }
        activity.get().setContent { GoatNativeTheme(darkTheme = false) { content() } }
        idle()
        return activity.get()
    }

    private fun windowLabels(activity: ActivityController<MainActivity>): List<String> {
        val content = activity.get().findViewById<android.view.ViewGroup>(android.R.id.content)
        fun roots(view: android.view.View): List<RootForTest> = when (view) {
            is RootForTest -> listOf(view)
            is android.view.ViewGroup -> (0 until view.childCount).flatMap { roots(view.getChildAt(it)) }
            else -> emptyList()
        }
        fun walk(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::walk)
        return roots(content).flatMap { root ->
            repeat(3) {
                root.measureAndLayoutForTest()
                idle(50)
            }
            walk(root.semanticsOwner.rootSemanticsNode)
        }.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
    }

    private fun idle(ms: Long = 250) = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))

    private class Controller : LiveVoiceSessionController {
        override val snapshot = MutableStateFlow(LiveVoiceV2UiSnapshot())
        var started = 0
        var disposed = 0
        override fun start() {
            started++
            snapshot.value = LiveVoiceV2UiSnapshot(sessionState = LiveVoiceV2SessionState.LISTENING)
        }
        override fun stop() = Unit
        override fun toggleMute() = Unit
        override fun bargeIn() = Unit
        override fun retry() = Unit
        override fun selectByokProvider(provider: LiveVoiceByokProvider) = Unit
        override fun saveByokKey(provider: LiveVoiceByokProvider, key: String) = Unit
        override fun removeByokKey(provider: LiveVoiceByokProvider) = Unit
        override fun dispose() {
            disposed++
        }
    }

    private class BrowserSource : RemoteBrowserSource {
        val connected = mutableListOf<String>()
        override val client = object : RemoteBrowserClient {
            override suspend fun takeControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) =
                RemoteBrowserControlState(threadId, surface, tabId)
            override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) = Unit
            override suspend fun sendInput(
                threadId: String,
                surface: RemoteBrowserSurface,
                tabId: String?,
                generation: Long,
                input: RemoteBrowserInput,
            ) = Unit
            override suspend fun openAddress(threadId: String, tabId: String?, url: String) =
                RemoteBrowserOpenResult(RemoteBrowserControlState(threadId, RemoteBrowserSurface.BROWSER, tabId))
            override suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String) = Unit
        }
        override fun connect(threadId: String, viewModel: RemoteBrowserViewModel): AutoCloseable {
            connected += threadId
            return AutoCloseable {}
        }
    }

    private class DeviceSource : DevicePreviewSource {
        val connected = mutableListOf<String>()
        override val devices = MutableStateFlow<List<DevicePreview>?>(
            listOf(DevicePreview("mac", "emulator-5554", "thr-1", DevicePlatform.ANDROID, physical = false)),
        )
        override val loadError = MutableStateFlow<si.goat.mobile.features.liveview.overlay.Wave11FText?>(null)
        override val hostState = MutableStateFlow(DevicePreviewHostState())
        override val client = object : DevicePreviewClient {
            override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) = Unit
            override suspend fun shutdown(key: DevicePreviewKey) = Unit
            override suspend fun retryHost(hostId: String) = Unit
            override suspend fun inspectDeviceTools() = Unit
        }
        override fun retryLoad() = Unit
        override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
            connected += threadId
            viewModel.onFrame(viewModel.uiState.value.selectedKey, viewModel.uiState.value.streamGeneration, byteArrayOf(1), 10, 10)
            return AutoCloseable {}
        }
    }
}
