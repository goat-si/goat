package si.goat.mobile.contactsheet

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.NewTaskWorkspaceMode
import si.goat.mobile.features.newtask.DelayedNewTaskClient
import si.goat.mobile.features.newtask.startNewTask

/**
 * Pass 6 N7-201 in the running app: RN disables Send while a guard blocks the start (NewTaskDraftScreen.tsx:1216,
 * 1262; ThreadComposer.tsx:433-444). A new worktree without a base branch says why; a machine this device may not
 * operate disables it silently. Nothing is sent either way.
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
        assertTrue(worktree.nav.startNewTask(noBranches.newTaskCatalog.value))
        ui.assertShows("What should we build")
        worktree.edit { it.copy(text = "Port the draft", workspaceMode = NewTaskWorkspaceMode.WORKTREE) }
        ui.assertShows(reason)
        assertTrue("an enabled Send while blocked", ui.enabledStates("Send message").none { it })
        assertTrue("the disabled Send names the reason", false in ui.enabledStates(reason))
        assertTrue(noBranches.startRequests.isEmpty())
        // N7-211: while the start runs, the project control is off too.
        worktree.edit { it.copy(submitting = true) }
        assertTrue("an enabled project control while starting", ui.enabledStates("goat").none { it })
        worktree.close()

        val readOnly = DelayedNewTaskClient().apply {
            editCatalog { catalog -> catalog.copy(environments = catalog.environments.map { it.copy(canOperate = false) }) }
        }
        val session = NewTaskUiSession(ui, readOnly)
        assertTrue(session.nav.startNewTask(readOnly.newTaskCatalog.value))
        ui.assertShows("What should we build")
        session.edit { it.copy(text = "Port the draft") }
        assertEquals(listOf(false), ui.enabledStates("Send message"))
        assertTrue(readOnly.startRequests.isEmpty())
        session.close()
    }
}
