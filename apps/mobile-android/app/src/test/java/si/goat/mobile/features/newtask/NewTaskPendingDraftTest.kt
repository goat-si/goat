package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome

/** Pass 6 N7-204: a saved draft's row, titled as RN deriveUnsentThreadTitle does (projectThreadStartTurn.ts:91-108). */
class NewTaskPendingDraftTest {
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
