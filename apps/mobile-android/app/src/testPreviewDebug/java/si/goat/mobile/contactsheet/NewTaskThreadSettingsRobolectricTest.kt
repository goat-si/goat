package si.goat.mobile.contactsheet

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.NewTaskRuntimeMode
import si.goat.mobile.features.newtask.DelayedNewTaskClient
import si.goat.mobile.features.newtask.startNewTask
import si.goat.mobile.navigation.GoatRoute

/**
 * Pass 6 N7-205 in the running app: the draft's model pill opens RN's registered NewTaskThreadSettings sheet
 * (Stack.tsx:884-892, ThreadSettingsSheet.tsx:96-141) with the Runtime choice, and its model row opens
 * NewTaskModelPicker; Back returns to the sheet.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskThreadSettingsRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun theModelPillOpensThreadSettingsAndTheModelPicker() {
        val client = DelayedNewTaskClient()
        val session = NewTaskUiSession(ui, client)
        try {
            assertTrue(session.nav.startNewTask(client.newTaskCatalog.value))
            ui.assertShows("What should we build")
            ui.click(ui.labelStartingWith("Model "))
            assertTrue(session.nav.topRoute is GoatRoute.NewTaskThreadSettings)
            ui.click("Model Claude Sonnet 4. Change model")
            assertTrue(session.nav.topRoute is GoatRoute.NewTaskModelPicker)
            session.back()
            assertTrue(session.nav.topRoute is GoatRoute.NewTaskThreadSettings)
            // Drive the Runtime menu through the UI and choose Supervised.
            ui.assertShows("Runtime, Full access")
            ui.click("Runtime, Full access")
            listOf("Ask before commands and file changes.", "Auto-accept edits", "Auto", "Full access").forEach(ui::assertShows)
            ui.click("Supervised")
            ui.assertShows("Runtime, Supervised")
            assertEquals(NewTaskRuntimeMode.APPROVAL_REQUIRED, session.draftState().runtimeMode)
            session.back()
            assertTrue(session.nav.topRoute is GoatRoute.Thread)
        } finally {
            session.close()
        }
    }
}
