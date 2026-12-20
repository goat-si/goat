package si.goat.mobile.contactsheet

import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.pullrequests.data.PullRequestRoutes
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.registerPullRequestDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * N7-304: on the Guide and Activity tabs the pull request header (state, title, author, branches, tabs) scrolls
 * with the tab's list, as on Overview and in RN (PullRequestRouteScreen.tsx:648-675, 742-774).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PullRequestTabHeaderScrollTest {
    private val ui = ComposeWindowDriver()
    private val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val title = "Android inline review and decisions"

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    private fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    /** Whether the node showing the pull request title sits inside a vertically scrolling container. */
    @OptIn(ExperimentalComposeUiApi::class)
    private fun titleScrollsWithTheList(): Boolean {
        val nodes = ui.rootViews().flatMap(::composeRoots).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
        }
        val titleNode = nodes.firstOrNull { node ->
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == title }
        } ?: throw AssertionError("'$title' is not on screen")
        var parent: SemanticsNode? = titleNode.parent
        while (parent != null) {
            if (parent.config.getOrNull(SemanticsProperties.VerticalScrollAxisRange) != null) return true
            parent = parent.parent
        }
        return false
    }

    @Test
    fun theHeaderScrollsWithTheGuideAndActivityLists() {
        val client = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply { registerPullRequestDestinations(client, ThreadDraftStore()) }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.push(PullRequestRoutes.pullRequest(target))
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) { GoatNavigationHost(navigator) { } }
        }
        ui.settle()
        ui.assertShows(title)
        assertTrue("Overview header scrolls", titleScrollsWithTheList())

        ui.click("Activity")
        ui.assertShows(title)
        assertTrue("Activity header scrolls", titleScrollsWithTheList())

        ui.click("Guide")
        ui.assertShows(title)
        assertTrue("Guide header scrolls", titleScrollsWithTheList())
        controller.pause().stop().destroy()
    }
}
