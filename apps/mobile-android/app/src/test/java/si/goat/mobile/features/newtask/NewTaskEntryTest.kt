package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.threads.newtask.FolderPathProblem
import si.goat.mobile.features.threads.newtask.FolderPathResult
import si.goat.mobile.features.threads.newtask.NO_PROJECT_START_LOCATION_ID
import si.goat.mobile.features.threads.newtask.NewTaskEntry
import si.goat.mobile.features.threads.newtask.folderStartLocation
import si.goat.mobile.features.threads.newtask.noProjectStartLocation
import si.goat.mobile.features.threads.newtask.normalizeStartFolderPath
import si.goat.mobile.features.threads.newtask.projectOnEnvironment
import si.goat.mobile.features.threads.newtask.resolveNewTaskEntry
import si.goat.mobile.features.threads.newtask.startLocationFromRef
import si.goat.mobile.features.threads.newtask.startNewTask

/** RN handleStartNewTask, newTaskDestination and the start locations (citations in NewTaskEntry.kt). */
class NewTaskEntryTest {
    private val mac = NewTaskEnvironment("mac", "Mac", NewTaskConnectionPhase.CONNECTED)
    private val linux = NewTaskEnvironment("linux", "Linux", NewTaskConnectionPhase.CONNECTED)
    private val laptop = NewTaskEnvironment("laptop", "Laptop", NewTaskConnectionPhase.OFFLINE)
    private val goatMac = NewTaskProject("mac", "goat", "goat", "/Users/a/goat", scopeKey = "goat")
    private val goatLinux = NewTaskProject("linux", "goat", "goat", "/home/a/goat", scopeKey = "goat")
    private val docs = NewTaskProject("mac", "docs", "docs", "/Users/a/docs")

    private fun catalog(
        projects: List<NewTaskProject> = listOf(goatMac, goatLinux, docs),
        environments: List<NewTaskEnvironment> = listOf(mac, linux),
        last: NewTaskProjectRef? = null,
        useLast: Boolean = true,
    ) = NewTaskCatalog(
        attached = true,
        hasConnections = true,
        hasLoadedProjects = true,
        environments = environments,
        projects = projects,
        threadProjects = mapOf("t-docs" to docs.ref),
        lastProject = last,
        useLastProject = useLast,
    )

    private fun draftOf(entry: NewTaskEntry) = (entry as NewTaskEntry.Draft).draft

    @Test
    fun theCurrentThreadsProjectWinsOverTheFilteredAndTheLastProject() {
        val entry = resolveNewTaskEntry(catalog(last = goatMac.ref), "r1", GoatThreadRef("mac", "t-docs"), filteredProject = goatLinux.ref)
        assertEquals("docs", draftOf(entry).projectId)
        assertEquals("r1", draftOf(entry).requestId)
    }

    @Test
    fun theFilteredProjectWinsOverTheLastProject() {
        val entry = resolveNewTaskEntry(catalog(last = docs.ref), "r1", filteredProject = goatLinux.ref)
        assertEquals(NewTaskProjectRef("linux", "goat"), draftOf(entry).let { NewTaskProjectRef(it.environmentId!!, it.projectId!!) })
    }

    @Test
    fun theLastProjectStartsOnAConnectedCopyOfItsScope() {
        val entry = resolveNewTaskEntry(catalog(environments = listOf(linux, laptop.copy(environmentId = "mac")), last = goatMac.ref), "r1")
        assertEquals("linux", draftOf(entry).environmentId)
        assertEquals("goat", draftOf(entry).projectId)
    }

    @Test
    fun withoutAProjectToUseThePersonChoosesOne() {
        assertEquals(NewTaskEntry.ChooseProject, resolveNewTaskEntry(catalog(), "r1"))
        assertEquals(NewTaskEntry.ChooseProject, resolveNewTaskEntry(catalog(last = goatMac.ref, useLast = false), "r1"))
        val archived = goatMac.copy(isArchived = true)
        assertEquals(NewTaskEntry.ChooseProject, resolveNewTaskEntry(catalog(projects = listOf(archived, docs), last = archived.ref), "r1"))
    }

    @Test
    fun anEmptyCatalogStartsANoProjectDraftOnTheListedOrFirstConnectedMachine() {
        val empty = catalog(projects = emptyList(), environments = listOf(laptop, mac, linux))
        assertEquals("mac", draftOf(resolveNewTaskEntry(empty, "r1")).environmentId)
        val onLinux = draftOf(resolveNewTaskEntry(empty, "r1", listEnvironmentId = "linux"))
        assertEquals("linux", onLinux.environmentId)
        assertEquals(NO_PROJECT_START_LOCATION_ID, onLinux.projectId)
        assertEquals(NewTaskEntry.ChooseProject, resolveNewTaskEntry(catalog(projects = emptyList(), environments = listOf(laptop)), "r1"))
    }

    private fun navigator(vararg missing: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry()
        GoatRouteName.entries.filter { it !in missing }.forEach { registry.register(it) { } }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
    }

    @Test
    fun newThreadPushesTheDraftOrTheProjectChooserAndNeverAnythingElse() {
        val nav = navigator()
        assertTrue(nav.startNewTask(catalog(last = docs.ref), requestId = "r1"))
        val draft = ((nav.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft
        assertEquals("docs", draft.projectId)
        assertTrue(draft.defaultMachine)
        nav.popToWorkspace()
        assertTrue(nav.startNewTask(catalog()))
        assertEquals(GoatRoute.NewTaskProject(defaultMachine = true), nav.topRoute)
    }

    @Test
    fun newThreadFromAThreadStartsInThatThreadsProject() {
        val nav = navigator()
        nav.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("mac", "t-docs"))))
        nav.startNewTask(catalog(last = goatMac.ref))
        assertEquals("docs", ((nav.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft.projectId)
        assertEquals(1, nav.stack.size)
    }

    @Test
    fun anUnregisteredChooserOpensNothing() {
        val nav = navigator(GoatRouteName.NewTaskProject)
        assertEquals(false, nav.startNewTask(catalog()))
        assertTrue(nav.stack.isEmpty())
    }

    @Test
    fun aNewLinkKeepsItsPromptParamsOnTheProjectChooser() {
        val link = GoatDeepLink.parse("goat2://new?prompt=Fix%20it&repo=goat-si/goat")
        val route = (link as GoatDeepLink.Route).route as GoatRoute.NewTaskProject
        assertEquals(GoatRouteParams(mapOf("prompt" to "Fix it", "repo" to "goat-si/goat")), route.params)
        assertEquals(false, route.defaultMachine)
    }

    @Test
    fun folderPathsMustBeAbsoluteAndLoseTrailingSeparators() {
        assertEquals(FolderPathResult.Invalid(FolderPathProblem.EMPTY), normalizeStartFolderPath("  "))
        assertEquals(FolderPathResult.Invalid(FolderPathProblem.NOT_ABSOLUTE), normalizeStartFolderPath("src/app"))
        assertEquals(FolderPathResult.Valid("~/src/app"), normalizeStartFolderPath(" ~/src/app// "))
        assertEquals(FolderPathResult.Valid("C:\\"), normalizeStartFolderPath("C:\\\\"))
        assertEquals(FolderPathResult.Valid("/"), normalizeStartFolderPath("/"))
        assertEquals(FolderPathResult.Valid("\\\\server\\share"), normalizeStartFolderPath("\\\\server\\share\\"))
    }

    @Test
    fun startLocationsRoundTripThroughTheirProjectIds() {
        val folder = folderStartLocation("mac", "/Users/a/scratch")
        assertEquals("scratch", folder.title)
        assertEquals(folder, startLocationFromRef(folder.ref))
        assertEquals(noProjectStartLocation("mac"), startLocationFromRef(NewTaskProjectRef("mac", NO_PROJECT_START_LOCATION_ID)))
        assertEquals("/", folderStartLocation("mac", "/").title)
        assertNull(startLocationFromRef(NewTaskProjectRef("mac", "goat")))
        assertNull(startLocationFromRef(NewTaskProjectRef("mac", "goat2-folder:relative")))
    }

    @Test
    fun switchingMachinesKeepsTheProjectByRepositoryThenFolderName() {
        val repoMac = goatMac.copy(repositoryKey = "github.com/a/goat")
        val renamed = NewTaskProject("linux", "g2", "goat-renamed", "/srv/other", repositoryKey = "github.com/a/goat")
        val sameFolder = NewTaskProject("linux", "g3", "Goat", "/home/a/goat")
        assertEquals("g2", projectOnEnvironment(catalog(projects = listOf(repoMac, sameFolder, renamed)), repoMac, "linux").id)
        assertEquals("g3", projectOnEnvironment(catalog(projects = listOf(goatMac, docs, sameFolder)), goatMac, "linux").id)
        assertEquals(noProjectStartLocation("laptop"), projectOnEnvironment(catalog(), goatMac, "laptop"))
        assertEquals(noProjectStartLocation("linux"), projectOnEnvironment(catalog(), noProjectStartLocation("mac"), "linux"))
    }
}
