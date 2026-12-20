package si.goat.mobile.contactsheet

import android.content.Intent
import android.view.View
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity

/** Review finding 1 on a wide window: the rail's New thread and the empty pane's New thread both open the draft. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w1024dp-h768dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewThreadEntryTabletRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    @Test
    fun newThreadOpensADraftAndCreatesNoHostThread() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        val threadsBefore = activity.activeCoreClient.workspace.value.threads.size
        fun back() {
            activity.onBackPressedDispatcher.onBackPressed()
            ui.settle()
        }
        ui.click("Threads")
        ui.click("New thread", occurrence = 0)
        ui.assertShows("What should we build")
        back()
        ui.click("New thread", occurrence = 1)
        ui.assertShows("What should we build")
        assertEquals(threadsBefore, activity.activeCoreClient.workspace.value.threads.size)
        controller.pause().stop().destroy()
    }
}
