package si.goat.mobile.contactsheet

import android.content.Intent
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity

/**
 * Pass 6 N7-208 on a wide window: with a thread open in the split pane, the rail's New thread starts in that
 * thread's project (RN handleStartNewTask's current thread, AdaptiveWorkspaceLayout.tsx:501-567).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w1024dp-h768dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewThreadFromSplitThreadRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun newThreadStartsInTheOpenThreadsProject() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        ui.settle()
        controller.get().window.decorView.findFocus()?.clearFocus()
        ui.click("Threads")
        // thread-pen-relay is in goat on cc-03 (the preview catalog's thread projects); the last project is goat on the Mac.
        ui.click("Pen relay reconnect jitter investigation")
        ui.click("New thread", occurrence = 0)
        ui.assertShows("What should we build")
        assertTrue("the draft is not on cc-03:\n" + ui.describeClickables(), ui.enabledStates("on cc-03 (Linux Builder)").isNotEmpty())
        controller.pause().stop().destroy()
    }
}
