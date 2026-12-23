package si.goat.mobile.contactsheet

import android.content.Intent
import android.net.Uri
import android.view.View
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity

/**
 * Pass-13 N14-305 in the running app at a split-view width: the account menu opened over an open detail stays
 * open, and a push while it is open closes it, as RN closes the popover when its screen loses focus
 * (AccountMenuPopover.tsx:120-127). Its own class: one JVM per contact-sheet class (app/build.gradle.kts).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w1280dp-h800dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class WorkspaceAccountMenuSplitRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    @Test
    fun theMenuOverAnOpenDetailStaysUntilARoutePushes() {
        val controller = Robolectric.buildActivity(
            MainActivity::class.java,
            Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
                .putExtra(DemoLaunch.EXTRA_DEMO, true)
                .setData(Uri.parse("goat2-preview://threads/env-office/thread-m3b")),
        ).setup()
        ui.settle()
        // The thread is open in the split's detail column.
        ui.assertShows("Open git controls")
        ui.click("Account menu")
        ui.assertShows("paired hosts online")
        // Another route pushes while the menu is open: the menu closes.
        controller.newIntent(Intent(Intent.ACTION_VIEW, Uri.parse("goat2-preview://settings/usage")))
        ui.settle()
        assertFalse("the menu closed on the push", ui.isShowing("paired hosts online"))
        controller.pause().stop().destroy()
    }
}
