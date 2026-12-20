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
import si.goat.mobile.app.MainActivity
import java.time.Duration

/**
 * Robolectric UI verification of Wave 3-A Home 4-Tabs & Account Popover 1:1 RN parity on the
 * Batch-1 integrated workspace shell:
 * - Bots tab (launch tab per RN workspace-tabs-state.ts:51): paired hero face + Message GOAT dock composer
 * - Threads tab: brand lockup, filter strip, collapsible search, project filter popover, Priority rows, floating dock
 * - Inbox tab: Grouped waiting card -> inline accordion -> Focus mode card + navigation controls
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
        ui.rootViews().filter { it !== keep }.forEach { view ->
            runCatching { remove.invoke(global, view, true) }
        }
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

        // 1. Bots tab paired hero + dock composer (Screenshot 8, RN launch tab)
        ui.assertShows("Android Release Bot")
        ui.assertShows("Message GOAT")

        // 2. Threads tab default (Screenshot 1)
        ui.click("Threads")
        ui.assertShows("GOAT")
        ui.assertShows("Terminals")
        ui.assertShows("All projects")
        ui.assertShows("M3-B Android 4-screen interactive MVP")
        ui.assertShows("New thread")

        // 3. Search toggle + Project filter popover (Screenshot 4)
        ui.click("Search threads")
        ui.assertShows("Search threads")
        ui.click("All projects")
        ui.assertShows("Filter threads by project")
        ui.assertShows("goat-docs")
        ui.click("All projects")
        ui.click("Cancel search")

        // 4. Inbox tab Grouped & Focus modes (Screenshots 5 & 6)
        ui.click("Inbox, 2 waiting")
        ui.assertShows("5 need you")
        ui.assertShows("Grouped")
        ui.assertShows("Focus")
        ui.assertShows("Mac Studio (Office)")
        ui.assertShows("Run release checks")

        // Expand inline accordion in Grouped mode
        ui.click("Run release checks")
        ui.assertShows("Allow once")
        ui.assertShows("Decline")

        // Switch to Focus mode
        ui.click("Focus")
        ui.assertShows("1 of 5")
        ui.assertShows("Allow once")
        ui.assertShows("Next")
        ui.assertShows("Open thread")

        // 5. Account popover (Screenshot 7)
        ui.click("Account menu")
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
