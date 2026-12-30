package si.goat.mobile.contactsheet

import android.content.ClipboardManager
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import java.net.URLDecoder
import kotlinx.coroutines.Dispatchers
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.LocalGoatHaptics
import si.goat.mobile.designsystem.components.RecordingGoatHapticEngine
import si.goat.mobile.features.threads.detail.LocalThreadProjectionDispatcher
import si.goat.mobile.features.threads.detail.ThreadChromeDestinations
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/**
 * Verifies routeEnvironmentId machine scoping in [ThreadDetailScreen] in its own Robolectric JVM:
 * - ThreadChromeSnapshot lookup follows routeEnvironmentId.
 * - Single Git controls action dispatches when localWorkspaceAvailable is true and hides when false.
 * - Copy thread writes routeEnvironmentId into the clipboard context fragment.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadHeaderMachineScopeTest {

    private val ui = ComposeWindowDriver()

    private fun removeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { view -> runCatching { remove.invoke(global, view, true) } }
    }

    @Before
    fun configureChoreographer() {
        @Suppress("DEPRECATION")
        ShadowChoreographer.setPostFrameCallbackDelay(16)
        ShadowTrace.setEnabled(false)
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun allScreenLabels(): List<String> {
        fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is android.view.ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
            else -> emptyList()
        }
        fun collect(node: SemanticsNode): List<String> =
            ui.labelsOf(node) + node.children.flatMap(::collect)
        return ui.rootViews().flatMap { root ->
            composeRoots(root).flatMap { owner ->
                owner.measureAndLayoutForTest()
                collect(owner.semanticsOwner.rootSemanticsNode)
            }
        }
    }

    @After
    fun tearDown() {
        removeWindows()
        ShadowChoreographer.reset()
        ShadowTrace.reset()
    }

    @Test
    fun threadHeaderUsesRouteEnvironmentForChromeLookupGitVisibilityAndCopyThread() {
        val client = PreviewGoatCoreClient()
        val haptics = RecordingGoatHapticEngine()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        var gitClicks = 0
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        activity.setContent {
            CompositionLocalProvider(
                LocalGoatHaptics provides haptics,
                LocalThreadProjectionDispatcher provides Dispatchers.Main.immediate,
                LocalGoatNavigator provides navigator,
            ) {
                GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                    ThreadDetailScreen(
                        threadId = "thread-m3b",
                        coreClient = client,
                        onNavigateBack = {},
                        routeEnvironmentId = "host-cc03-ts",
                        destinations = ThreadChromeDestinations(openGitOverview = { gitClicks += 1 }),
                    )
                }
            }
        }
        ui.settle()

        // ThreadChromeSnapshot lookup must follow routeEnvironmentId (host-cc03-ts), not host-mac-lan.
        ui.assertShows("goat · cc-03 (Linux Builder)")

        // Single Git controls action is visible when localWorkspaceAvailable is true and route is open.
        ui.click("Open git controls")
        assertEquals(1, gitClicks)

        // Copy thread writes routeEnvironmentId into the clipboard context fragment.
        ui.click("Thread actions")
        ui.click("Copy thread")
        val clipboard = activity.getSystemService(ClipboardManager::class.java)
        val html = clipboard?.primaryClip?.getItemAt(0)?.htmlText.orEmpty()
        val fragment = URLDecoder.decode(html, "UTF-8")
        assertTrue(
            "Expected routeEnvironmentId host-cc03-ts in copied fragment, got: $fragment",
            fragment.contains("\"environmentId\":\"host-cc03-ts\""),
        )

        // Flipping localWorkspaceAvailable to false hides "Open git controls" (N8-304, N8-505).
        val current = requireNotNull(client.observeThread("thread-m3b").value)
        client.updatePreviewSnapshot(current.copy(localWorkspaceAvailable = false))
        ui.settle()
        assertFalse(
            "Open git controls must hide when localWorkspaceAvailable is false",
            allScreenLabels().any { it == "Open git controls" },
        )

        controller.pause().stop().destroy()
    }
}
