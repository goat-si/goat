package si.goat.mobile.contactsheet

import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.io.File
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
 * N7-305: scrolled to the end, the last Guide and Activity rows clear the floating action toolbar, as Overview
 * does (RN PullRequestRouteScreen.tsx:692, 780-785). Writes the scrolled tabs as evidence when A7_RENDER_DIR is set.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h640dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PullRequestTabToolbarClearanceTest {
    private val ui = ComposeWindowDriver()
    private val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)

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

    @OptIn(ExperimentalComposeUiApi::class)
    private fun nodes(): List<SemanticsNode> = ui.rootViews().flatMap(::composeRoots).flatMap { owner ->
        owner.measureAndLayoutForTest()
        owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
    }

    private fun descendants(node: SemanticsNode): List<SemanticsNode> =
        node.children.flatMap { listOf(it) + descendants(it) }

    /** Scrolls the tab's list to its end, then checks its lowest row ends above the toolbar's files button. */
    private fun assertLastRowClearsTheToolbar(tab: String) {
        val list = { nodes().first { it.config.getOrNull(SemanticsProperties.VerticalScrollAxisRange) != null } }
        repeat(20) {
            list().config[SemanticsActions.ScrollBy].action!!.invoke(0f, 100_000f)
            ui.settle(millis = 200)
        }
        val listNode = list()
        val listBottom = listNode.boundsInRoot.bottom
        val lastRowBottom = descendants(listNode)
            .map { it.boundsInRoot }
            .filter { it.height > 0f && it.top < listBottom }
            .maxOf { it.bottom }
        val toolbarTop = nodes().first { node ->
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().contains("Changed files")
        }.boundsInRoot.top
        assertTrue(tab + ": last row ends at " + lastRowBottom + ", below the toolbar at " + toolbarTop, lastRowBottom <= toolbarTop)
    }

    @Test
    fun theLastGuideAndActivityRowsClearTheToolbar() {
        val client = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply { registerPullRequestDestinations(client, ThreadDraftStore()) }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.push(PullRequestRoutes.pullRequest(target))
        var dark by mutableStateOf(false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme(darkTheme = dark, dynamicColor = false) { GoatNavigationHost(navigator) { } }
        }
        ui.settle()
        ui.assertShows("Overview")
        for (tab in listOf("Activity", "Guide")) {
            ui.click(tab)
            assertLastRowClearsTheToolbar(tab)
            System.getenv("A7_RENDER_DIR")?.let { dir ->
                val metrics = controller.get().resources.displayMetrics
                for (theme in listOf("light", "dark")) {
                    dark = theme == "dark"
                    ui.settle()
                    val name = "a7-pass6-" + tab.lowercase() + "-scrolled-to-end-" + theme + ".png"
                    ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File(dir, name))
                }
                dark = false
                ui.settle()
            }
            // The header scrolled away with the list; bring it back to switch tabs.
            repeat(20) {
                nodes().first { it.config.getOrNull(SemanticsProperties.VerticalScrollAxisRange) != null }
                    .config[SemanticsActions.ScrollBy].action!!.invoke(0f, -100_000f)
                ui.settle(millis = 200)
            }
        }
        controller.pause().stop().destroy()
    }
}
