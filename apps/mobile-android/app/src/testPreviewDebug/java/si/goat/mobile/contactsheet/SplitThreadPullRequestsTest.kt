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
import si.goat.mobile.app.MainActivity

/** N17-103. The split header has no PRs pill. The linked sheet still accepts the same scoped route as the list. */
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
        ui.assertAbsent("PRs")
        // N17-103: the threads list owns the PR entry. Exercise the same scoped sheet via the shell.
        val ref = si.goat.mobile.navigation.GoatThreadRef("host-mac-lan", "thread-m3b")
        val route = si.goat.mobile.navigation.GoatRoute.ThreadPullRequests(ref)
        org.junit.Assert.assertTrue(controller.get().applyDeepLinkToShell(
            si.goat.mobile.navigation.GoatDeepLink.Route(route),
        ))
        ui.settle()
        org.junit.Assert.assertEquals(route, controller.get().navigationState.stack.last().route)
        ui.assertShows("Linked pull requests")
        controller.pause().stop().destroy()
    }
}
