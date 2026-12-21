package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.features.threads.newtask.NewTaskEntry
import si.goat.mobile.features.threads.newtask.NewTaskListFilters
import si.goat.mobile.features.threads.newtask.resolveNewTaskEntry

/** Review finding 1: the entry A1 calls takes the Threads list's current filters (AdaptiveWorkspaceLayout.tsx:515-534). */
class NewTaskListFiltersTest {
    private val catalog = NewTaskCatalog(
        attached = true,
        hasConnections = true,
        hasLoadedProjects = true,
        environments = listOf(
            NewTaskEnvironment("mac", "Mac Studio", NewTaskConnectionPhase.CONNECTED),
            NewTaskEnvironment("linux", "Linux box", NewTaskConnectionPhase.CONNECTED),
        ),
        projects = listOf(
            NewTaskProject("mac", "goat", "goat", "/Users/a/goat", scopeKey = "goat"),
            NewTaskProject("linux", "goat", "goat", "/home/a/goat", scopeKey = "goat"),
            NewTaskProject("mac", "docs", "docs", "/Users/a/docs", scopeKey = "docs"),
        ),
        lastProject = NewTaskProjectRef("mac", "docs"),
    )

    @Test
    fun theFilteredProjectStartsOnTheListsMachine() {
        val filters = NewTaskListFilters(machineName = "Linux box", projectScopeKey = "goat")
        val draft = (resolveNewTaskEntry(catalog, "r1", filters = filters) as NewTaskEntry.Draft).draft
        assertEquals(NewTaskProjectRef("linux", "goat"), NewTaskProjectRef(draft.environmentId!!, draft.projectId!!))
    }

    @Test
    fun withoutAProjectFilterTheLastProjectWinsAndTheMachineFilterPicksTheNoProjectMachine() {
        val draft = (resolveNewTaskEntry(catalog, "r1", filters = NewTaskListFilters(machineName = "Linux box")) as NewTaskEntry.Draft).draft
        assertEquals("docs", draft.projectId)
        val empty = catalog.copy(projects = emptyList(), lastProject = null)
        val noProject = (resolveNewTaskEntry(empty, "r1", filters = NewTaskListFilters(machineName = "Linux box")) as NewTaskEntry.Draft).draft
        assertEquals("linux", noProject.environmentId)
    }

    @Test
    fun aFilterNamingAnUnknownMachineOrProjectIsIgnored() {
        val draft = (resolveNewTaskEntry(catalog, "r1", filters = NewTaskListFilters(machineName = "Gone", projectScopeKey = "gone")) as NewTaskEntry.Draft).draft
        assertEquals("docs", draft.projectId)
    }
}
