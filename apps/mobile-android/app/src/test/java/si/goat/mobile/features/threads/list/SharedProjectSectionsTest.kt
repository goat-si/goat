package si.goat.mobile.features.threads.list

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.ZeroIdleHost
import si.goat.mobile.core.ffi.DirectThreadListUniFfi
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore

/** The project view with the rule of the shared core, from the frames of a computer to the rows. Runs only with the Rust library. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SharedProjectSectionsTest {
    private fun project(id: String, title: String, repository: String? = null) = JSONObject().put("id", id).put("title", title).put("workspaceRoot", "/work/$title")
        .put("createdAt", "2026-12-01T00:00:00Z").put("updatedAt", "2026-12-01T00:00:00Z").put(
            "repositoryIdentity",
            repository?.let { JSONObject().put("canonicalKey", it).put("displayName", it.substringAfter('/')).put("name", it.substringAfterLast('/')).put("rootPath", "/work/$title") } ?: JSONObject.NULL,
        )

    private fun JSONObject.at(root: String, repository: String? = null) = put("workspace", JSONObject().put("root", root)).put("engine", JSONObject().put("cwd", root))
        .put("checkout", if (repository == null) JSONObject() else JSONObject().put("mainRoot", root)).put("repositoryKey", repository ?: JSONObject.NULL)

    @Test
    fun aPersonSeesTheProjectsOfAllComputersAsOnTheWeb() = runTest(UnconfinedTestDispatcher()) {
        assumeTrue(DirectThreadListUniFfi.hasProjectSections)
        val host = ZeroIdleHost(this).apply {
            repeat(3) { thread("here$it", project = "p1", minute = it) { at("/work/goat", "github.com/goat-si/goat") } }
            repeat(2) { thread("there$it", project = "r1", node = ZeroIdleHost.MACMINI, minute = 50 + it) { at("/srv/goat", "github.com/goat-si/goat") } }
            thread("site", project = "p2", minute = 90) { at("/work/website") }
            thread("folder", project = null, minute = 5) { at("/work/loose", "github.com/goat-si/loose") }
            thread("none", project = null, minute = 99) { at("/home/jun") }
        }
        host.computer.emit(
            JSONObject().put("type", "projects").put(
                "projects", JSONArray(listOf(project("p1", "goat", "github.com/goat-si/goat"), project("p2", "website"), project("p3", "empty"))),
            ),
        )
        host.answer()
        val filters = ThreadsFilterStore(InMemoryFleetKeyValueStore())
        val list = ThreadsViewModel(host.computer.client, backgroundScope, filterStore = filters).also { host.follow(it) }
        assertTrue("the app offers the view", list.canListByProject)
        assertFalse(list.uiState.value.byProject)
        list.setByProject(true)
        testScheduler.runCurrent()
        val shown = ArrayList<Pair<String?, ArrayList<String>>>()
        for (item in list.uiState.value.listItems) when (item) {
            is ThreadListV2Entry.ProjectHeader -> shown += item.label to ArrayList()
            is ThreadListV2Entry.ThreadRow -> shown.last().second += item.thread.title
            else -> Unit
        }
        assertEquals("$shown", listOf("site"), shown.first().second)
        assertEquals("$shown", listOf("there1", "there0", "here2", "here1", "here0"), shown[1].second)
        assertEquals("$shown", emptyList<String>(), shown.single { it.first == "empty" }.second)
        assertEquals("a folder no project holds", listOf("folder"), shown[shown.size - 2].second)
        assertEquals("the threads without a project come last", null to listOf("none"), shown.last())
        assertTrue(list.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ProjectHeader>().none { it.isAtLeast })
    }

    @Test
    fun beforeAnyComputerNamedItsProjectsTheListIsTheOtherOne() {
        assumeTrue(DirectThreadListUniFfi.hasProjectSections)
        val input = ProjectSectionsInput(emptyList(), emptyList(), emptyList(), emptyMap(), si.goat.mobile.core.ffi.RustThreadOrder.LAST_ACTIVITY, null, emptyMap())
        assertEquals(null, SharedProjectSections().sections(input))
    }
}
