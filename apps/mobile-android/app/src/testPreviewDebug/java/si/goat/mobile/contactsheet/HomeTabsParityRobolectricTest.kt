package si.goat.mobile.contactsheet

import android.content.Intent
import android.view.View
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity
import java.time.Duration

/**
 * Robolectric UI verification of Wave 3-A Home 4-Tabs & Account Popover 1:1 RN parity:
 * - Threads tab: brand lockup, filter strip, collapsible search, project filter popover, Priority rows, floating dock
 * - Inbox tab: Grouped waiting card -> inline accordion -> Focus mode card + navigation controls
 * - Bots tab: paired hero face + Message GOAT dock composer
 * - Account popover: anchored menu with paired host status and all 7 entries
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class HomeTabsParityRobolectricTest {

    private val ui = ComposeWindowDriver()

    @Before
    fun pauseChoreographer() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
    }

    @After
    fun closeWindows() {
        removeWindowsExcept(keep = null)
        ShadowChoreographer.reset()
    }

    private fun removeWindowsExcept(keep: View?) {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().filter { it !== keep }.forEach { remove.invoke(global, it, true) }
    }

    @Test
    fun homeTabsAndAccountPopoverRenderAndInteractEndToEnd() {
        val controller = Robolectric.buildActivity(
            MainActivity::class.java,
            Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
                .putExtra(DemoLaunch.EXTRA_DEMO, true),
        ).setup()
        ui.settle()
        controller.get().window.decorView.findFocus()?.clearFocus()
        ui.settle()

        // 1. Threads tab default (Screenshot 1)
        ui.assertShows("GOAT")
        ui.assertShows("All machines · 3/3")
        ui.assertShows("Terminals 0")
        ui.assertShows("All projects")
        ui.assertShows("Priority (3)")
        ui.assertShows("M3-B Android 4-screen interactive MVP")
        ui.assertShows("New thread")

        // 2. Search toggle + Project filter popover (Screenshot 4)
        ui.click("Search threads")
        ui.assertShows("Search threads")
        ui.click("All projects")
        ui.assertShows("Filter threads by project")
        ui.assertShows("No project")
        ui.click("All projects")
        ui.click("Cancel search")

        // 3. Inbox tab Grouped & Focus modes (Screenshots 5 & 6)
        ui.click("Inbox")
        ui.assertShows("2 need you")
        ui.assertShows("Grouped")
        ui.assertShows("Focus")
        ui.assertShows("Mac Studio (Office)")
        ui.assertShows("Approve preview release build check")

        // Expand inline accordion in Grouped mode
        ui.click("Approve preview release build check")
        ui.assertShows("Allow once")
        ui.assertShows("Decline")

        // Switch to Focus mode
        ui.click("Focus")
        ui.assertShows("1 of 2")
        ui.assertShows("Approval needed")
        ui.assertShows("Allow once")
        ui.assertShows("Next")
        ui.assertShows("Open thread")
        ui.assertShows("To answer with attachments, open the thread.")

        // 4. Bots tab paired hero + dock composer (Screenshot 8)
        ui.click("Bots")
        ui.assertShows("Android Release Bot")
        ui.assertShows("Message GOAT")

        // 5. Account popover (Screenshot 7)
        ui.click("Account and connections")
        ui.assertShows("3 of 3 paired hosts online")
        ui.assertShows("Account")
        ui.assertShows("Paired hosts")
        ui.assertShows("Pull requests")
        ui.assertShows("Media Studio")
        ui.assertShows("Usage")
        ui.assertShows("Settings")
        ui.assertShows("Pair a machine")

        controller.pause().stop().destroy()
    }
}
