package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.chosenProjectDraft

/** A link to a saved draft opens that draft for the chosen project and keeps its text. */
class NewTaskChooserTest {
    private val linux = NewTaskEnvironment("linux", "Linux", NewTaskConnectionPhase.CONNECTED)

    private fun route(vararg params: Pair<String, String>, defaultMachine: Boolean = false) =
        GoatRoute.NewTaskProject(defaultMachine, GoatRouteParams(mapOf(*params)))

    @Test
    fun aDraftIdRouteRetargetsTheSavedDraftAndKeepsItsText() {
        val store = NewTaskFlowStore()
        store.update("saved") { it.copy(text = "keep me", selectedBranch = "dev") }
        val project = NewTaskProject("linux", "pen", "pen", "/home/a/pen")
        val draft = chosenProjectDraft(route("draftId" to "saved"), store, project)
        assertEquals(GoatThreadDraft("saved", "linux", "pen", defaultMachine = false), draft)
        assertEquals("keep me", store.get("saved").text)
        assertNull(store.get("saved").selectedBranch)
        val fresh = chosenProjectDraft(route("draftId" to "gone"), store, project)
        assertEquals("linux", fresh.environmentId)
        assertEquals(false, fresh.requestId == "gone")
    }
}
