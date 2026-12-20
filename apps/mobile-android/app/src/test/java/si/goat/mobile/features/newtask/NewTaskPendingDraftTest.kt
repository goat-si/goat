package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.threads.newtask.NO_PROJECT_START_LOCATION_ID
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.newTaskPendingDraftSubtitle
import si.goat.mobile.features.threads.newtask.newTaskPendingDraftTitle

/** Pass 6 N7-204: a saved draft's row, titled as RN deriveUnsentThreadTitle does (projectThreadStartTurn.ts:91-108). */
class NewTaskPendingDraftTest {
    private val file = ComposerAttachment("a1", "log.txt", AttachmentKind.FILE, "2 KB")

    @Test
    fun titlesFoldWhitespaceTruncateAndCountAttachments() {
        assertEquals("Fix the relay then measure", newTaskPendingDraftTitle(NewTaskDraftState("r", text = "  Fix the relay\n\tthen  measure ")))
        val long = "x".repeat(80)
        assertEquals("x".repeat(69) + "...", newTaskPendingDraftTitle(NewTaskDraftState("r", text = long)))
        assertEquals("1 attachment", newTaskPendingDraftTitle(NewTaskDraftState("r", attachments = listOf(file))))
        assertEquals("2 attachments", newTaskPendingDraftTitle(NewTaskDraftState("r", attachments = listOf(file, file.copy(id = "a2")))))
        assertEquals("New thread", newTaskPendingDraftTitle(NewTaskDraftState("r")))
    }

    @Test
    fun theSubtitleNamesTheProjectAndMachine() {
        val catalog = PreviewGoatCoreClient().newTaskCatalog.value
        val state = NewTaskDraftState("r", project = NewTaskProjectRef("host-mac-lan", "goat"), text = "x")
        assertEquals("Draft · goat · Mac Studio (Office)", newTaskPendingDraftSubtitle(state, catalog))
        val noProject = state.copy(project = NewTaskProjectRef("host-mac-lan", NO_PROJECT_START_LOCATION_ID))
        assertEquals("Draft · No project · Mac Studio (Office)", newTaskPendingDraftSubtitle(noProject, catalog))
    }

    @Test
    fun aRefusedDraftStaysInPendingDraftsWhileAStartedOneLeaves() {
        val store = NewTaskFlowStore()
        val ref = NewTaskProjectRef("host-mac-lan", "goat")
        store.update("refused-1") {
            it.copy(
                project = ref,
                text = "Retry after outbox refusal",
                startResult = NewTaskStartOutcome.Refused("Could not queue task", "Outbox full."),
            )
        }
        store.update("started-1") {
            it.copy(
                project = ref,
                text = "Already created",
                startResult = NewTaskStartOutcome.Started(GoatThreadRef("host-mac-lan", "t1")),
            )
        }
        assertEquals(listOf("refused-1"), store.pendingDrafts().map { it.requestId })
    }
}
