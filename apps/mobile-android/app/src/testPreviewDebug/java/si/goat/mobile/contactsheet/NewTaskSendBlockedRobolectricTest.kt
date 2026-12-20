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
import si.goat.mobile.features.threads.newtask.startNewTask

/**
 * Pass 6 N7-201 in the running app: RN disables Send while a guard blocks the start (NewTaskDraftScreen.tsx:1216,
 * 1262; ThreadComposer.tsx:433-444). A new worktree without a base branch says why; a machine this device may not
 * operate disables it silently. Clicking the blocked Send button sends nothing either way.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskSendBlockedRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun sendIsDisabledWhileTheStartIsBlocked() {
        val reason = "Choose a base branch before creating a worktree."
        val noBranches = DelayedNewTaskClient().apply { branchFailure = "Git is not answering." }
        val worktree = NewTaskUiSession(ui, noBranches)
        try {
            assertTrue(worktree.nav.startNewTask(noBranches.newTaskCatalog.value))
            ui.assertShows("What should we build")
            ui.typeInto("Ask anything", "Port the draft")
            ui.click("Local")
            ui.assertShows(reason)
            assertTrue("Send message label should be replaced by block reason", ui.enabledStates("Send message").isEmpty())
            assertEquals("the disabled Send names the reason", listOf(false), ui.clickableEnabledStates(reason))
            ui.click(reason)
            assertTrue(noBranches.startRequests.isEmpty())
            // N7-211: while the start runs, the project control is off too.
            worktree.edit { it.copy(submitting = true) }
            assertEquals("project control must be disabled while starting", listOf(false), ui.enabledStates("goat"))
        } finally {
            worktree.close()
        }

        val readOnly = DelayedNewTaskClient().apply {
            editCatalog { catalog -> catalog.copy(environments = catalog.environments.map { it.copy(canOperate = false) }) }
        }
        val session = NewTaskUiSession(ui, readOnly)
        try {
            assertTrue(session.nav.startNewTask(readOnly.newTaskCatalog.value))
            ui.assertShows("What should we build")
            ui.typeInto("Ask anything", "Port the draft")
            assertEquals(listOf(false), ui.enabledStates("Send message"))
            ui.click("Send message")
            assertTrue(readOnly.startRequests.isEmpty())
        } finally {
            session.close()
        }
    }
}
