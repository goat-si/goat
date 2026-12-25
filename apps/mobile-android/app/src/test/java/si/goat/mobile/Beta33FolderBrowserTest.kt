package si.goat.mobile

import java.util.Locale
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.newtask.FolderCrumb
import si.goat.mobile.features.threads.newtask.FolderHost
import si.goat.mobile.features.threads.newtask.FolderProblem
import si.goat.mobile.features.threads.newtask.FolderProblemKind
import si.goat.mobile.features.threads.newtask.HostDirectoryBrowseResult
import si.goat.mobile.features.threads.newtask.HostDirectoryCreatedResult
import si.goat.mobile.features.threads.newtask.HostDirectoryEntry
import si.goat.mobile.features.threads.newtask.NewTaskFolderBrowser
import si.goat.mobile.features.threads.newtask.folderCrumbs
import si.goat.mobile.features.threads.newtask.folderLabel
import si.goat.mobile.features.threads.newtask.folderName

/** A computer's folders with the rules of `browse_directory` (crates/goat2-host-assets/src/files/browse.rs). */
internal class FakeFolderHost(folders: Collection<String> = STUDIO_FOLDERS, private val limit: Int = 1_000) : FolderHost {
    val folders = folders.toMutableSet()
    val asked = ArrayList<String>()
    var failure: CoreValueResult.Failure? = null
    var createFailure: CoreValueResult.Failure? = null
    var gate: CompletableDeferred<Unit>? = null

    override suspend fun browse(partialPath: String): CoreValueResult<HostDirectoryBrowseResult> {
        asked += partialPath
        gate?.await()
        failure?.let { return it }
        val full = partialPath.replaceFirst("~", HOME)
        val isFolder = partialPath.endsWith('/') || partialPath == "~"
        val parent = if (isFolder) full.trimEnd('/').ifEmpty { "/" } else full.substringBeforeLast('/').ifEmpty { "/" }
        val prefix = if (isFolder) "" else full.substringAfterLast('/')
        if (parent != "/" && parent !in folders) return CoreValueResult.Failure("The folder does not exist.", errorCode = "not_found")
        val names = folders.filter { it != "/" && it.substringBeforeLast('/').ifEmpty { "/" } == parent }.map { it.substringAfterLast('/') }
            .filter { it.startsWith(prefix, ignoreCase = true) && (isFolder || prefix.startsWith('.') || !it.startsWith('.')) }
            .sortedBy { it.lowercase(Locale.ROOT) }
        return CoreValueResult.Success(
            // Names that are no Unicode reach the phone as the same text (to_string_lossy).
            HostDirectoryBrowseResult(parent, names.take(limit).map { it.replace(Regex("\\\\x.."), "\uFFFD") }.map { HostDirectoryEntry(it, parent.trimEnd('/') + "/" + it) }, truncated = names.size > limit),
        )
    }

    override suspend fun create(parent: String, name: String): CoreValueResult<HostDirectoryCreatedResult> {
        createFailure?.let { return it }
        if (!folders.add("$parent/$name")) return CoreValueResult.Failure("A file or folder with this name already exists.", errorCode = "conflict")
        return CoreValueResult.Success(HostDirectoryCreatedResult(name, "$parent/$name"))
    }

    companion object {
        const val HOME = "/Users/jun"
        val STUDIO_FOLDERS = listOf(
            "/Users", HOME, "$HOME/.config", "$HOME/Desktop", "$HOME/Developer", "$HOME/Documents", "$HOME/Developer/new",
            "$HOME/Developer/new/700_projects", "$HOME/Developer/new/700_projects/cli-jaw", "$HOME/Developer/new/700_projects/CLI-tools",
            "$HOME/Developer/new/700_projects/my-cli", "$HOME/Developer/new/700_projects/web",
        )
    }
}

/** Android .33 lane L7: the folder browser behind Choose project > Folder path. */
@OptIn(ExperimentalCoroutinesApi::class)
class Beta33FolderBrowserTest {
    private val host = FakeFolderHost()
    private val home = FakeFolderHost.HOME
    private val projects = "$home/Developer/new/700_projects"

    private fun TestScope.browser(on: FolderHost? = host, start: String = "~"): NewTaskFolderBrowser =
        NewTaskFolderBrowser(on, backgroundScope, start = start).also { it.load(); runCurrent() }

    private fun NewTaskFolderBrowser.names() = state.value.rows.map { it.name }

    private fun NewTaskFolderBrowser.chosen(scope: TestScope): String? {
        var path: String? = null
        choose { path = it }
        scope.runCurrent()
        return path
    }

    private fun TestScope.type(browser: NewTaskFolderBrowser, text: String) {
        browser.search(text)
        advanceTimeBy(300)
        runCurrent()
    }

    @Test
    fun itOpensInTheHomeFolderByItsFullPath() = runTest {
        val browser = browser()
        assertEquals(listOf("~"), host.asked)
        assertEquals(home, browser.state.value.folder)
        assertEquals("hidden folders come last", listOf("Desktop", "Developer", "Documents", ".config"), browser.names())
        assertEquals(home, browser.chosen(this))
    }

    @Test
    fun aTapOpensAFolderAndTheRowAboveGoesBackUp() = runTest {
        val browser = browser()
        browser.open("$home/Developer")
        runCurrent()
        assertEquals("$home/Developer", browser.state.value.folder)
        assertEquals(listOf("new"), browser.names())
        assertEquals(listOf(FolderCrumb("~", home), FolderCrumb("Developer", "$home/Developer")), browser.state.value.crumbs)
        repeat(3) { browser.open(browser.state.value.parent!!); runCurrent() }
        assertEquals("/", browser.state.value.folder)
        assertNull("nothing is above the root", browser.state.value.parent)
        assertEquals("/", browser.chosen(this))
    }

    @Test
    fun aTypedPathIsCompletedByTheComputer() = runTest {
        val browser = browser()
        host.asked.clear()
        browser.search("~/D")
        advanceTimeBy(100)
        browser.search("~/dev")
        assertEquals("nothing is asked while typing", emptyList<String>(), host.asked)
        advanceTimeBy(300)
        assertEquals(listOf("~/dev"), host.asked)
        assertEquals(listOf("Developer"), browser.names())
        type(browser, "/Users/jun/D")
        assertEquals(listOf("Desktop", "Developer", "Documents"), browser.names())
        type(browser, "~/Developer/new/")
        assertEquals(listOf("700_projects"), browser.names())
        browser.open(browser.state.value.rows.single().fullPath)
        runCurrent()
        assertEquals("a suggestion opens its folder", projects, browser.state.value.folder)
        assertEquals("", browser.state.value.query)
        type(browser, "../700_projects/cli")
        assertTrue("a path below the open folder", host.asked.last() == "$projects/../700_projects/cli")
    }

    @Test
    fun aNameFiltersTheOpenFolderWhateverItsCase() = runTest {
        val browser = browser(start = projects)
        host.asked.clear()
        type(browser, "CLI")
        assertEquals("names that start with it come first", listOf("cli-jaw", "CLI-tools", "my-cli"), browser.names())
        type(browser, "jaw")
        assertEquals(listOf("cli-jaw"), browser.names())
        assertEquals("the names are here already", emptyList<String>(), host.asked)
        assertEquals("the button is about the open folder", projects, browser.state.value.target)
        browser.submit()
        runCurrent()
        assertEquals("$projects/cli-jaw", browser.state.value.folder)
        assertEquals("$projects/cli-jaw", browser.chosen(this))
    }

    @Test
    fun aNameTheListLeftOutIsStillFound() = runTest {
        val many = FakeFolderHost(listOf("/Users", home) + (1..30).map { "$home/d%02d".format(it) } + "$home/zebra", limit = 5)
        val browser = browser(many)
        assertTrue(browser.state.value.isTruncated)
        type(browser, "zeb")
        assertEquals(listOf("zebra"), browser.names())
    }

    @Test
    fun whatAPathLedToIsNoNameOfTheOpenFolder() = runTest {
        val browser = browser()
        type(browser, "~/Developer/")
        assertEquals(listOf("new"), browser.names())
        type(browser, "")
        type(browser, "ne")
        assertEquals(emptyList<String>(), browser.names())
        type(browser, "~/Developer/")
        browser.search("new")
        assertEquals(emptyList<String>(), browser.names())
    }

    @Test
    fun foldersThatReadTheSameAreListedOnce() = runTest {
        val old = FakeFolderHost(listOf("/Users", home, "$home/\\xb0", "$home/\\xb1", "$home/app"))
        val browser = browser(old)
        assertEquals("a list with one key twice ends the app", listOf("app", "\uFFFD"), browser.names().sorted())
        type(browser, "~/\\x")
        assertEquals(browser.names().distinct(), browser.names())
        assertEquals(1, browser.state.value.found.size)
    }

    /** After the system ended the app, or a change of language. */
    @Test
    fun theOpenFolderAndTheTextComeBack() = runTest {
        fun restored(query: String) = NewTaskFolderBrowser(host, backgroundScope, start = projects, home = home, query = query).also { it.load() }
        val named = restored("jaw")
        runCurrent()
        assertEquals(Triple(projects, "jaw", listOf("cli-jaw")), Triple(named.state.value.folder, named.state.value.query, named.names()))
        val typed = restored("~/Dev")
        advanceTimeBy(300)
        runCurrent()
        assertEquals("~/Dev" to listOf("Developer"), typed.state.value.query to typed.names())
    }

    @Test
    fun aBareDriveIsItsRoot() = runTest {
        val browser = browser()
        type(browser, "C:")
        assertEquals("C:\\", host.asked.last())
        val relayed = browser(on = null)
        type(relayed, "D:")
        assertEquals("D:\\", relayed.chosen(this))
    }

    @Test
    fun aTypedFolderIsCheckedAndChosenByItsFullPath() = runTest {
        val browser = browser()
        browser.search("~/Developer/new/700_projects/cli-jaw")
        assertEquals("$projects/cli-jaw", browser.chosen(this))
        assertEquals("~/Developer/new/700_projects/cli-jaw/", host.asked.last())
        assertFalse(browser.state.value.isBusy)
    }

    @Test
    fun aFolderThatIsNotThereIsSaidBesideTheField() = runTest {
        val browser = browser()
        type(browser, "~/Developer/gone")
        assertNull(browser.state.value.problem)
        assertNull(browser.chosen(this))
        assertEquals(FolderProblem(FolderProblemKind.MISSING, "~/Developer/gone"), browser.state.value.problem)
        assertEquals("the text stays to be corrected", "~/Developer/gone", browser.state.value.query)
        browser.search("~/Developer/gon")
        assertNull(browser.state.value.problem)
        type(browser, "~/nope/x")
        assertEquals(FolderProblemKind.MISSING, browser.state.value.problem?.kind)
        host.failure = CoreValueResult.Failure("The folder could not be read.", errorCode = "failed_precondition")
        assertNull(browser.chosen(this))
        assertEquals(FolderProblemKind.UNREADABLE, browser.state.value.problem?.kind)
    }

    @Test
    fun aFolderThatDoesNotOpenKeepsTheOneThatIsOpen() = runTest {
        val browser = browser()
        host.folders -= "$home/Desktop"
        browser.open("$home/Desktop")
        runCurrent()
        assertEquals(FolderProblem(FolderProblemKind.MISSING, "$home/Desktop"), browser.state.value.problem)
        assertEquals(home, browser.state.value.folder)
    }

    @Test
    fun nothingStartsWhileAFolderOpens() = runTest {
        val browser = browser()
        host.gate = CompletableDeferred()
        browser.open("$home/Developer")
        runCurrent()
        assertFalse("the button would still be about the folder before", browser.state.value.canStart)
        assertNull(browser.chosen(this))
        browser.search("ne")
        host.gate?.complete(Unit)
        runCurrent()
        assertEquals("what was typed meanwhile stays", "ne" to listOf("new"), browser.state.value.query to browser.names())
    }

    @Test
    fun onlyTheNewestAnswerCounts() = runTest {
        val browser = browser()
        val slow = CompletableDeferred<Unit>()
        host.gate = slow
        browser.open("$home/Desktop")
        runCurrent()
        host.gate = null
        browser.open("$home/Developer")
        slow.complete(Unit)
        runCurrent()
        assertEquals("$home/Developer", browser.state.value.folder)
        assertTrue(browser.state.value.canStart)
    }

    @Test
    fun aTextChangedDuringTheCheckIsNotStarted() = runTest {
        val browser = browser()
        host.gate = CompletableDeferred()
        browser.search("~/Developer")
        var path: String? = null
        browser.choose { path = it }
        runCurrent()
        browser.search("~/Documents")
        host.gate?.complete(Unit)
        runCurrent()
        assertNull(path)
    }

    @Test
    fun aNewFolderIsMadeAndOpened() = runTest {
        val browser = browser(start = projects)
        browser.createFolder(" fresh ")
        runCurrent()
        assertEquals("$projects/fresh", browser.chosen(this))
        browser.open(projects)
        runCurrent()
        browser.createFolder("web")
        runCurrent()
        assertEquals(FolderProblem(FolderProblemKind.NAME_TAKEN, "web"), browser.state.value.problem)
        browser.createFolder("a/b")
        assertEquals(FolderProblemKind.BAD_NAME, browser.state.value.problem?.kind)
    }

    @Test
    fun aComputerThatDoesNotAnswerCanBeAskedAgain() = runTest {
        host.failure = CoreValueResult.Failure("offline", isUnavailable = true)
        val browser = browser()
        assertEquals(FolderProblemKind.NO_ANSWER, browser.state.value.problem?.kind)
        assertFalse(browser.state.value.canStart)
        host.failure = null
        browser.retry()
        runCurrent()
        assertEquals(home, browser.state.value.folder)
        assertNull(browser.state.value.problem)
    }

    /** phone_policy.rs: a phone may not list the folders of a computer behind another one. */
    @Test
    fun withoutAListAFullPathIsTaken() = runTest {
        val refusing = FakeFolderHost().apply { failure = CoreValueResult.Failure("local UI only", isUnavailable = true, errorCode = "local_ui_only") }
        for (browser in listOf(browser(on = null), browser(refusing))) {
            assertFalse(browser.state.value.canBrowse)
            assertNull(browser.state.value.problem)
            assertFalse(browser.state.value.canStart)
            type(browser, "app")
            assertFalse(browser.state.value.canStart)
            type(browser, "~/app")
            assertNull(browser.chosen(this))
            assertEquals(FolderProblemKind.NEEDS_FULL_PATH, browser.state.value.problem?.kind)
            type(browser, "/srv/app/")
            assertEquals("/srv/app", browser.chosen(this))
        }
        assertEquals(listOf("~"), refusing.asked)
    }

    @Test
    fun pathsAreNamedOnEverySystem() {
        assertEquals(listOf("/", "srv", "app"), folderCrumbs("/srv/app", home).map { it.label })
        assertEquals(listOf("C:\\", "C:\\work", "C:\\work\\app"), folderCrumbs("C:\\work\\app", "C:\\Users\\jun").map { it.path })
        assertEquals(listOf("\\\\nas\\share", "\\\\nas\\share\\app"), folderCrumbs("\\\\nas\\share\\app", "").map { it.path })
        assertEquals("app", folderName("~/work/app/"))
        assertEquals("/", folderName("/"))
        assertEquals("~/Developer", folderLabel("$home/Developer", home))
        assertEquals("another person's folder", "/Users/june/x", folderLabel("/Users/june/x", home))
    }
}
