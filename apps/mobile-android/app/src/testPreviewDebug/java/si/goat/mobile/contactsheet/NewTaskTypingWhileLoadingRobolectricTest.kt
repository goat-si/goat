package si.goat.mobile.contactsheet

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.newtask.DelayedNewTaskClient
import si.goat.mobile.features.threads.newtask.startNewTask

/**
 * Pass 6 N7-209 in the running app: the draft takes typing while its models load, with RN's "Ask anything"
 * (NewTaskDraftScreen.tsx:1187-1194), and never advertises @mention or /slash, which drafts do not offer yet.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskTypingWhileLoadingRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun theDraftTakesTypingWhileModelsLoad() {
        val client = DelayedNewTaskClient().apply { holdModels = true }
        val session = NewTaskUiSession(ui, client)
        try {
            assertTrue(session.nav.startNewTask(client.newTaskCatalog.value))
            ui.assertShows("What should we build")
            ui.assertShows("Ask anything")
            assertTrue("typing is off while models load", ui.textFieldEnabled())
            // Drive real typing through ComposeWindowDriver; Send waits for a model.
            ui.typeInto("Ask anything", "Port the draft")
            assertEquals("Port the draft", ui.editableText())
            assertEquals(listOf(false), ui.enabledStates("Send message"))

            android.os.Handler(android.os.Looper.getMainLooper()).post { client.releaseModels() }
            ui.settle()
            assertEquals(listOf(true), ui.enabledStates("Send message"))
            ui.typeInto("Port the draft", "")
            ui.assertShows("Ask anything")
            assertFalse(ui.describeClickables().contains("/slash"))
            assertTrue(ui.enabledStates("Message GOAT 2 (@mention, /slash)").isEmpty())
        } finally {
            session.close()
        }
    }
}
