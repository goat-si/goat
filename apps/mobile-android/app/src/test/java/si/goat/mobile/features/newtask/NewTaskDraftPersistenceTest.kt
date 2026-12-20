package si.goat.mobile.features.newtask

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskLoad
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.PendingPromptNotice
import si.goat.mobile.features.threads.newtask.SharedPreferencesNewTaskDraftPersistence

/** Review finding 2: a draft survives the process (RN use-composer-drafts.ts:976-1053 persists and hydrates). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class NewTaskDraftPersistenceTest {
    private val prefs = ApplicationProvider.getApplicationContext<Context>()
        .getSharedPreferences("new-task-draft-test", Context.MODE_PRIVATE)
        .also { it.edit().clear().commit() }

    private fun freshProcessStore() = NewTaskFlowStore(SharedPreferencesNewTaskDraftPersistence(prefs))

    @Test
    fun aDraftsTextModelWorkspaceAndAttachmentsComeBackInANewProcess() {
        val before = freshProcessStore()
        before.update("r1") {
            it.copy(
                project = NewTaskProjectRef("mac", "goat"),
                text = "Port the draft\nscreen",
                selection = ComposerSelection("gpt", "GPT", "High", "Plan"),
                workspaceMode = NewTaskWorkspaceMode.WORKTREE,
                selectedBranch = "main",
                startFromOrigin = true,
                attachments = listOf(ComposerAttachment("a1", "log.txt", AttachmentKind.FILE, "2 KB")),
                nextAttachmentSeq = 2,
                pendingNotice = PendingPromptNotice(1, provider = "openai"),
                // Not draft content: loads and in-flight work start over in a new process.
                branches = NewTaskLoad.Loaded(listOf(NewTaskBranch("main"))),
                submitting = true,
            )
        }
        val after = freshProcessStore().get("r1")
        assertEquals(NewTaskProjectRef("mac", "goat"), after.project)
        assertEquals("Port the draft\nscreen", after.text)
        assertEquals(ComposerSelection("gpt", "GPT", "High", "Plan"), after.selection)
        assertEquals(NewTaskWorkspaceMode.WORKTREE, after.workspaceMode)
        assertEquals("main", after.selectedBranch)
        assertTrue(after.startFromOrigin)
        assertEquals(listOf(ComposerAttachment("a1", "log.txt", AttachmentKind.FILE, "2 KB")), after.attachments)
        assertEquals(2, after.nextAttachmentSeq)
        assertEquals(PendingPromptNotice(1, provider = "openai"), after.pendingNotice)
        assertEquals(NewTaskLoad.Idle, after.branches)
        assertEquals(false, after.submitting)
    }

    @Test
    fun aSentDraftIsGoneAndAStartedOneStillOpensItsThread() {
        val before = freshProcessStore()
        before.update("sent") { it.copy(text = "a") }
        before.remove("sent")
        before.update("started") { it.copy(text = "b", startResult = NewTaskStartOutcome.Started(GoatThreadRef("mac", "t9"))) }
        val after = freshProcessStore()
        assertTrue("sent" !in after.all.value)
        assertEquals(NewTaskStartOutcome.Started(GoatThreadRef("mac", "t9")), after.get("started").startResult)
    }

    @Test
    fun onlyTheMostRecentDraftsAreKeptAndUnreadableOnesAreDropped() {
        prefs.edit().putString("draft:broken", "{not json").commit()
        val store = freshProcessStore()
        repeat(NewTaskFlowStore.MAX_SAVED_DRAFTS + 3) { index -> store.update("r$index") { it.copy(text = "draft $index") } }
        val after = freshProcessStore()
        assertEquals(NewTaskFlowStore.MAX_SAVED_DRAFTS, after.all.value.size)
        assertNull(after.all.value["r0"])
        assertEquals("draft ${NewTaskFlowStore.MAX_SAVED_DRAFTS + 2}", after.get("r${NewTaskFlowStore.MAX_SAVED_DRAFTS + 2}").text)
    }
}
