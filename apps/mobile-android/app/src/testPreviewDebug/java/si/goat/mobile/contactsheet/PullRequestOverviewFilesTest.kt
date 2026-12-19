package si.goat.mobile.contactsheet

import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.io.File
import org.junit.After
import org.junit.Assert.assertEquals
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
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * N7-303: the pull request Overview lists its changed files inline, and the toolbar's Changed files button
 * switches to Overview and scrolls there instead of opening the files sheet (RN PullRequestRouteScreen.tsx:317-368).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PullRequestOverviewFilesTest {
    private val ui = ComposeWindowDriver()
    private val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val mainFile = "View diff for app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt"

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    @Test
    fun theChangedFilesButtonScrollsToTheInlineFilesFromAnyTab() {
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

        ui.click("Activity")
        ui.click("Changed files")
        assertEquals(GoatRouteName.PullRequest, navigator.topRoute?.name)
        ui.assertShows(mainFile)
        ui.assertShows("Overview")
        System.getenv("A7_RENDER_DIR")?.let { dir ->
            val metrics = controller.get().resources.displayMetrics
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File(dir, "a7-pass6-overview-inline-files-light.png"))
            dark = true
            ui.settle()
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File(dir, "a7-pass6-overview-inline-files-dark.png"))
            dark = false
            ui.settle()
        }

        ui.click("$mainFile, 3 additions, 2 deletions")
        assertEquals(GoatRouteName.PullRequestFile, navigator.topRoute?.name)
        controller.pause().stop().destroy()
    }
}
