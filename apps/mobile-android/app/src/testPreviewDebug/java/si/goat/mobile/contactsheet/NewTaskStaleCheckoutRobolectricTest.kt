package si.goat.mobile.contactsheet

import org.junit.After
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.threads.newtask.BranchCheckout
import si.goat.mobile.features.newtask.DelayedNewTaskClient
import si.goat.mobile.features.threads.newtask.startNewTask
import si.goat.mobile.navigation.GoatRoute

/**
 * Review P2-3: a stale BranchCheckout.Done left from an earlier visit does not close
 * NewTaskBranchScreen when the picker is opened again.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskStaleCheckoutRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun staleBranchCheckoutDoneDoesNotCloseBranchPickerOnOpen() {
        val client = DelayedNewTaskClient()
        val session = NewTaskUiSession(ui, client)
        try {
            assertTrue(session.nav.startNewTask(client.newTaskCatalog.value))
            ui.assertShows("What should we build")
            session.edit { it.copy(branchCheckout = BranchCheckout.Done("main")) }

            ui.click("Branch: goat2")
            assertTrue(
                "Stale BranchCheckout.Done closed NewTaskBranchScreen on open; topRoute=${session.nav.topRoute}",
                session.nav.topRoute is GoatRoute.NewTaskBranch,
            )
            assertNull("Stale checkout result should be consumed", session.draftState().branchCheckout)
        } finally {
            session.close()
        }
    }
}
