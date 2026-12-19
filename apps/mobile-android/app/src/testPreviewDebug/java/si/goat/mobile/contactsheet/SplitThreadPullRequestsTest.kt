package si.goat.mobile.contactsheet

import android.content.Intent
import android.view.View
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity

/**
 * N7-302: on an expanded window the thread opens in the split pane beside the list, and its Git
 * controls button opens the Git overview sheet showing the thread's linked pull requests.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w1280dp-h800dp-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SplitThreadPullRequestsTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    @Test
    fun theSplitPaneThreadOpensItsLinkedPullRequests() {
        val controller = Robolectric.buildActivity(
            MainActivity::class.java,
            Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
                .putExtra(DemoLaunch.EXTRA_DEMO, true),
        ).setup()
        ui.settle()
        ui.click("Threads")
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Thread actions")
        ui.click("Open git controls")
        ui.assertShows("Linked pull requests")
        controller.pause().stop().destroy()
    }
}
