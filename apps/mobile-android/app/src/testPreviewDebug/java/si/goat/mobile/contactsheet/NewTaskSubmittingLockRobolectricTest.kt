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
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.newtask.DelayedNewTaskClient
import si.goat.mobile.features.threads.newtask.startNewTask

/**
 * Review P2-2: while a draft is submitting, text input and attachment chip removal are disabled
 * (RN NewTaskDraftScreen.tsx interactionLocked).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskSubmittingLockRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun textInputAndAttachmentRemovalAreDisabledWhileSubmitting() {
        val client = DelayedNewTaskClient().apply { holdStart = true }
        val session = NewTaskUiSession(ui, client)
        try {
            assertTrue(session.nav.startNewTask(client.newTaskCatalog.value))
            ui.assertShows("What should we build")
            session.edit {
                it.copy(
                    attachments = listOf(ComposerAttachment("a1", "trace.log", AttachmentKind.FILE, "4 KB")),
                )
            }
            ui.typeInto("Ask anything", "Hold this send")
            assertTrue(ui.textFieldEnabled())
            assertEquals(listOf(true), ui.enabledStates("Remove attachment"))

            ui.click("Send message")
            ui.assertShows("Starting the thread…")
            assertFalse("Text field must be disabled while submitting", ui.textFieldEnabled())
            assertEquals(listOf(false), ui.enabledStates("Remove attachment"))
        } finally {
            client.releaseStart()
            session.close()
        }
    }
}
