package si.goat.mobile.contactsheet

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.newtask.DelayedNewTaskClient
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget

/**
 * Pass 6 N7-203 in the running app: a fleet machine keeps its checkout, so a Local draft there refuses a branch that
 * needs a checkout with RN's alert (NewTaskContextPickerScreens.tsx:406-425) and checks nothing out.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskFleetBranchRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun aFleetMachineStaysOnItsBranch() {
        val client = DelayedNewTaskClient()
        val session = NewTaskUiSession(ui, client)
        session.nav.selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft(environmentId = "fleet:host-mac-lan:studio2", projectId = "goat"))))
        ui.assertShows("What should we build")
        ui.click("Branch: goat2")
        ui.click("main")
        ui.assertShows("Studio 2 stays on its branch")
        ui.assertShows("Start in a new worktree from this branch, or switch branches on Studio 2 first.")
        assertEquals(0, client.checkoutRequests)
        ui.click("OK")
        assertTrue(session.nav.topRoute is GoatRoute.NewTaskBranch)
        // The branch it is on needs no checkout: it is picked as it is.
        ui.click("goat2")
        assertTrue(session.nav.topRoute is GoatRoute.Thread)
        assertEquals("goat2", session.draftState().selectedBranch)
        assertEquals(0, client.checkoutRequests)
        session.close()
    }
}
