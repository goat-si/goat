package si.goat.mobile.contactsheet

import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.newtask.DelayedNewTaskClient
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget

/**
 * Pass 6 N7-206 in the running app: a phone adds projects only on machines it is paired with, so Add project for a
 * fleet machine says where to do it (NewTaskRouteScreen.tsx:336-351) and opens nothing.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskFleetAddProjectRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    private fun assertComputerOnlyAlert(session: NewTaskUiSession) {
        ui.click("Add project")
        ui.assertShows("Add the project on Studio 2 from a computer")
        ui.assertShows("This phone adds projects only on machines it is paired with. Add it on Studio 2 from GOAT on a computer, or pair this phone with Studio 2.")
        ui.click("OK")
        assertTrue(session.nav.topRoute is GoatRoute.NewTaskProject)
    }

    @Test
    fun addProjectOnAFleetMachineSaysToUseAComputer() {
        val session = NewTaskUiSession(ui, DelayedNewTaskClient())
        // Choosing on the fleet machine (the Environment picker found no copy of the draft's project there).
        session.nav.navigate(GoatRoute.NewTaskProject(params = GoatRouteParams(mapOf("machine" to "fleet:host-mac-lan:studio2"))))
        ui.assertShows("Projects on Studio 2")
        assertComputerOnlyAlert(session)
        session.nav.popToWorkspace()
        ui.settle()

        // Choose project from a draft on the fleet machine.
        session.nav.selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft(environmentId = "fleet:host-mac-lan:studio2", projectId = "goat"))))
        ui.assertShows("What should we build")
        ui.click("goat")
        ui.assertShows("Choose project")
        assertComputerOnlyAlert(session)
        session.close()
    }
}
