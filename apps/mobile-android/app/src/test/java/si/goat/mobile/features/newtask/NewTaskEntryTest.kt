package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.features.threads.newtask.FolderPathProblem
import si.goat.mobile.features.threads.newtask.FolderPathResult
import si.goat.mobile.features.threads.newtask.NO_PROJECT_START_LOCATION_ID
import si.goat.mobile.features.threads.newtask.folderStartLocation
import si.goat.mobile.features.threads.newtask.noProjectStartLocation
import si.goat.mobile.features.threads.newtask.normalizeStartFolderPath
import si.goat.mobile.features.threads.newtask.projectOnEnvironment
import si.goat.mobile.features.threads.newtask.startLocationFromRef

/** Start folders, start locations and the project that is kept when the machine changes (citations in NewTaskEntry.kt). */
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
