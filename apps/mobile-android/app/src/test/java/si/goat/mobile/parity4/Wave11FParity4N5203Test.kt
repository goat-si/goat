package si.goat.mobile.parity4

import android.os.Looper
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.After
import org.junit.Assert.assertEquals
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
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserFrame
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTab
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabOwner
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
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
 * N5-203: ThreadBrowserPreview carries optional `tabId` and `surface` (browser or desktop) from deep links
 * and in-memory navigation through WorkspaceDestinations and RemoteBrowserDestination into
 * RemoteBrowserControlState (RN BrowserPreviewRouteScreen.tsx:71-108,180-185).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave11FParity4N5203Test {
    @Before fun useAndroidMain() = Dispatchers.resetMain()
    @After fun clearTrace() = ShadowTrace.reset()

    private val ref = GoatThreadRef("env-1", "thr-9")
    private lateinit var root: RootForTest

    private fun allTexts(): List<String> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        return collect(root.semanticsOwner.rootSemanticsNode).flatMap { node ->
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        }
    }

    private fun allDescriptions(): List<String> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        return collect(root.semanticsOwner.rootSemanticsNode).flatMap { node ->
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        }
    }

    private fun mounted(content: @Composable () -> Unit, verify: () -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        fun idle() = shadowOf(Looper.getMainLooper()).idle()
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme { content() }
            }
            idle()
            verify()
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
    }

    private fun recordingSource(onConnect: (String, RemoteBrowserViewModel) -> Unit): RemoteBrowserSource =
        object : RemoteBrowserSource {
            override val client: RemoteBrowserClient = object : RemoteBrowserClient {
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
                onConnect(threadId, viewModel)
                // Avoid an infinite CircularProgressIndicator frame loop in Robolectric while keeping control/tab state intact.
                viewModel.onFrame(RemoteBrowserFrame.Unavailable("windowUnknown"))
                return AutoCloseable {}
            }
        }

    private fun workspaceRegistry(source: RemoteBrowserSource): Pair<GoatDestinationRegistry, GoatNavigator> {
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = UnboundGoatCoreClient(),
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = false,
                remoteBrowserSource = source,
            ) { null }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        return registry to navigator
    }

    @Test
    fun deepLinkParsesDesktopSurfaceTabIdAndDefaults() {
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadBrowserPreview(ref, tabId = null, surface = RemoteBrowserSurface.DESKTOP)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/browser?surface=desktop"),
        )
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadBrowserPreview(ref, tabId = "tab-2", surface = RemoteBrowserSurface.BROWSER)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/browser?tabId=tab-2"),
        )
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadBrowserPreview(ref, tabId = "tab-2", surface = RemoteBrowserSurface.DESKTOP)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/browser?surface=desktop&tabId=tab-2"),
        )
        // RN BrowserPreviewRouteScreen.tsx:87: any value other than "desktop" resolves to "browser".
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadBrowserPreview(ref, tabId = null, surface = RemoteBrowserSurface.BROWSER)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/browser?surface=other"),
        )
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadBrowserPreview(ref)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/browser"),
        )
    }

    @Test
    fun workspaceRegistrationOpensDesktopLiveViewWithoutTabTarget() {
        var connectedVm: RemoteBrowserViewModel? = null
        val (registry, navigator) = workspaceRegistry(recordingSource { _, vm -> connectedVm = vm })
        val route = GoatRoute.ThreadBrowserPreview(ref, tabId = "tab-ignored", surface = RemoteBrowserSurface.DESKTOP)

        mounted({
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                registry.Content(route)
            }
        }) {
            val vm = requireNotNull(connectedVm)
            assertEquals(RemoteBrowserSurface.DESKTOP, vm.uiState.value.control.surface)
            assertNull(vm.uiState.value.control.tabId)
            assertNull(vm.uiState.value.selectedTabId)
            assertTrue("Expected Desktop title", "Desktop" in allTexts())
            assertTrue("Expected Close browser label", "Close browser" in allDescriptions())
        }
    }

    @Test
    fun workspaceRegistrationTargetsSpecificBrowserTab() {
        var connectedVm: RemoteBrowserViewModel? = null
        val (registry, navigator) = workspaceRegistry(recordingSource { _, vm -> connectedVm = vm })
        val route = GoatRoute.ThreadBrowserPreview(ref, tabId = "tab-2", surface = RemoteBrowserSurface.BROWSER)

        mounted({
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                registry.Content(route)
            }
        }) {
            val vm = requireNotNull(connectedVm)
            assertEquals(RemoteBrowserSurface.BROWSER, vm.uiState.value.control.surface)
            assertEquals("tab-2", vm.uiState.value.control.tabId)
            assertEquals("tab-2", vm.uiState.value.selectedTabId)

            vm.onTabs(
                tabs = listOf(
                    RemoteBrowserTab("tab-1", RemoteBrowserTabOwner.AGENT),
                    RemoteBrowserTab("tab-2", RemoteBrowserTabOwner.PERSON),
                ),
                ownersReady = true,
            )
            assertEquals("tab-2", vm.uiState.value.selectedTabId)
        }
    }
}
