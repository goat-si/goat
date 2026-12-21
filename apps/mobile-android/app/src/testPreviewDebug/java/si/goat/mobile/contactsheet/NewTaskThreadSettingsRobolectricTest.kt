package si.goat.mobile.contactsheet

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.models.NewTaskRuntimeMode
import si.goat.mobile.features.newtask.DelayedNewTaskClient
import si.goat.mobile.features.threads.newtask.startNewTask
import si.goat.mobile.navigation.GoatRoute

/**
 * Pass 6 N7-205 in the running app: the draft's model pill opens RN's registered NewTaskThreadSettings sheet
 * (Stack.tsx:884-892, ThreadSettingsSheet.tsx:96-141) with the Runtime choice, and its model row opens
 * NewTaskModelPicker; choosing a model returns to the sheet and choosing a Runtime updates the draft.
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
            ui.click("OpenAI")
            ui.click("GPT-6.3 Astra")
            assertTrue(session.nav.topRoute is GoatRoute.NewTaskThreadSettings)
            assertEquals("gpt-6.3-astra", session.draftState().selection?.modelId)
            // Drive the Runtime menu through the UI and choose Supervised (no session.edit).
            ui.assertShows("Runtime, Full access")
            ui.click("Runtime, Full access", settleMillis = 0)
            ui.stepFrames(1)
            listOf("Ask before commands and file changes.", "Auto-accept edits", "Auto", "Full access").forEach(ui::assertShows)
            ui.click("Supervised", settleMillis = 0)
            assertEquals(NewTaskRuntimeMode.APPROVAL_REQUIRED, session.draftState().runtimeMode)
        } finally {
            session.close()
        }
    }
}
