package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.chosenProjectDraft
import si.goat.mobile.features.threads.newtask.pickableProjectScopes
import si.goat.mobile.features.threads.newtask.projectChooserScope

/** Review finding 7: Choose project keeps the draft it was opened for and the machine it was asked to list. */
class NewTaskChooserTest {
    private val mac = NewTaskEnvironment("mac", "Mac", NewTaskConnectionPhase.CONNECTED)
    private val linux = NewTaskEnvironment("linux", "Linux", NewTaskConnectionPhase.CONNECTED)
    private val laptop = NewTaskEnvironment("laptop", "Laptop", NewTaskConnectionPhase.OFFLINE)
    private val catalog = NewTaskCatalog(
        attached = true,
        hasConnections = true,
        hasLoadedProjects = true,
        environments = listOf(mac, linux, laptop),
        projects = listOf(
            NewTaskProject("mac", "goat", "goat", "/Users/a/goat"),
            NewTaskProject("linux", "pen", "pen", "/home/a/pen"),
        ),
    )

    private fun route(vararg params: Pair<String, String>, defaultMachine: Boolean = false) =
        GoatRoute.NewTaskProject(defaultMachine, GoatRouteParams(mapOf(*params)))

    @Test
    fun aMachineParamListsThatMachineStartsThereAndAddsProjectsThere() {
        val scope = projectChooserScope(catalog, route("machine" to "linux"), draftBelow = null)
        assertEquals(linux, scope.choosingOn)
        assertEquals(linux, scope.startTarget)
        assertEquals("linux", scope.addProjectEnvironmentId)
        assertEquals("Projects on Linux", scope.subtitle)
        assertEquals(listOf("pen"), scope.pickable(pickableProjectScopes(catalog)).flatten().map { it.id })
    }

    @Test
    fun theDraftBelowsMachineIsChosenEvenWhileItCannotAnswer() {
        val scope = projectChooserScope(catalog, route(), draftBelow = GoatThreadDraft("r1", "laptop", "goat"))
        assertEquals("laptop", scope.selectedEnvironmentId)
        assertEquals("laptop", scope.addProjectEnvironmentId)
        assertEquals(mac, scope.startTarget)
        assertNull(scope.subtitle)
    }

    @Test
    fun theDefaultMachineIsTheFirstConnectedOneAndNoChoiceSendsNoMachine() {
        assertEquals("mac", projectChooserScope(catalog, route(defaultMachine = true), null).addProjectEnvironmentId)
        assertNull(projectChooserScope(catalog, route(), null).addProjectEnvironmentId)
    }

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
