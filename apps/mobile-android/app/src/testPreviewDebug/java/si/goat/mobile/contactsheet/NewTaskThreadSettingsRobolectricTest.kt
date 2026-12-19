package si.goat.mobile.contactsheet

import org.junit.After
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
        assertTrue(session.nav.startNewTask(client.newTaskCatalog.value))
        ui.assertShows("What should we build")
        ui.click(ui.labelStartingWith("Model "))
        assertTrue(session.nav.topRoute is GoatRoute.NewTaskThreadSettings)
        ui.click("Model Claude Sonnet 4. Change model")
        assertTrue(session.nav.topRoute is GoatRoute.NewTaskModelPicker)
        session.back()
        assertTrue(session.nav.topRoute is GoatRoute.NewTaskThreadSettings)
        // The sheet shows the draft's Runtime and its menu offers RN's four choices. Robolectric does not update a
        // popup after it opens (see GoatMenuTest), so the choice itself is set on the draft here.
        ui.assertShows("Runtime, Full access")
        session.edit { it.copy(runtimeMode = NewTaskRuntimeMode.APPROVAL_REQUIRED) }
        ui.assertShows("Runtime, Supervised")
        session.back()
        assertTrue(session.nav.topRoute is GoatRoute.Thread)
        ui.click(ui.labelStartingWith("Model "))
        ui.click("Runtime, Supervised")
        listOf("Ask before commands and file changes.", "Auto-accept edits", "Auto", "Full access").forEach(ui::assertShows)
        session.close()
    }
}
