package si.goat.mobile.features.threads.list

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.ZeroIdleHost
import si.goat.mobile.core.ffi.RustGroupSummaryPart
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore

/** The project view against a computer that counts its threads. Which project a thread belongs to is scripted here: the shared core decides it. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadsProjectViewTest {
    private val storage = InMemoryFleetKeyValueStore()

    private fun TestScope.show(host: ZeroIdleHost): ThreadsViewModel {
        val names = listOf("p1" to "goat", "p2" to "website", "p3" to "notes", "p4" to "garden", "p5" to "music")
        host.computer.emit(
            JSONObject().put("type", "projects").put(
                "projects", JSONArray(names.map { (id, name) -> JSONObject().put("id", id).put("title", name).put("workspaceRoot", "/work/" + name) }),
            ),
        )
        host.answer()
        return host.list(ThreadsFilterStore(storage), sections = SCRIPTED).also { it.setByProject(true); testScheduler.runCurrent() }
    }

    private val ThreadsViewModel.items get() = uiState.value.listItems
    private fun ThreadsViewModel.header(key: String) = items.filterIsInstance<ThreadListV2Entry.ProjectHeader>().single { it.sectionKey == key }
    private fun ThreadsViewModel.more(key: String) = items.filterIsInstance<ThreadListV2Entry.ProjectMoreRow>().singleOrNull { it.sectionKey == key }
    private fun ThreadsViewModel.rows(key: String): List<String> = items
        .dropWhile { it !is ThreadListV2Entry.ProjectHeader || it.sectionKey != key }.drop(1).takeWhile { it !is ThreadListV2Entry.ProjectHeader && it !is ThreadListV2Entry.ShelfHeader }
        .filterIsInstance<ThreadListV2Entry.ThreadRow>().map { HostScopedThreadId.parse(it.thread.id).threadId }

    private fun runs(body: suspend TestScope.() -> Unit) = runTest(UnconfinedTestDispatcher()) { body() }

    @Test
    fun aClosedProjectKeepsWhatRunsAndWaitsAndItsHeaderSaysSo() = runs {
        val host = ZeroIdleHost(this)
        host.thread("run") { put("status", "running").put("activeRunId", "r") }
        host.thread("ask") { put("status", "needs_you").put("needsYou", JSONObject().put("kind", "question")) }
        host.thread("news", minute = 5) { put("unread", true) }
        repeat(3) { host.thread("t$it") }
        val list = show(host)
        assertEquals(6, list.rows("goat").size)
        list.toggleProject(list.header("goat"))
        testScheduler.runCurrent()
        assertEquals(setOf("run", "ask"), list.rows("goat").toSet())
        assertFalse(list.header("goat").expanded)
        assertEquals(listOf(RustGroupSummaryPart.NeedsYou(1), RustGroupSummaryPart.Running(1), RustGroupSummaryPart.Unread(1)), list.header("goat").parts)
        assertEquals(6, list.header("goat").count)
        assertEquals("the choice is kept", setOf("goat"), ThreadsFilterStore(storage).shelfPreferences.closedProjects)
        assertTrue(ThreadsFilterStore(storage).shelfPreferences.byProject)
    }

    @Test
    fun tappingMoreReachesTheThreadsBehindTheLimit() = runs {
        val host = ZeroIdleHost(this)
        repeat(700) { host.thread("t$it", minute = it) }
        val list = show(host)
        assertEquals(700 to true, list.header("goat").run { count to isAtLeast })
        assertEquals(690 to true, list.more("goat")!!.paging.run { left to isAtLeast })
        host.showAll(list, 700)
        assertEquals(700 to false, list.header("goat").run { count to isAtLeast })
    }

    /** No tap may do nothing, and what is left always fits the header. */
    private fun ZeroIdleHost.showAll(list: ThreadsViewModel, count: Int) {
        var taps = 0
        while (true) {
            val row = list.more("goat")?.takeIf { it.paging.canLoadMore } ?: break
            val shown = list.rows("goat").size
            row.paging.left?.let { assertEquals("$shown shown", list.header("goat").count - shown, it) }
            list.showMoreOfProject(row)
            serve()
            assertTrue("tap ${++taps} showed nothing at $shown", list.rows("goat").size > shown || list.more("goat")?.paging != row.paging)
        }
        assertEquals(count, list.rows("goat").size)
    }

    @Test
    fun aPageThatFailsConcernsOnlyItsOwnProject() = runs {
        val host = ZeroIdleHost(this)
        repeat(3) { host.thread("t$it") }
        repeat(3) { host.thread("w$it", project = "p2") }
        host.refused += "project:p2"
        val list = show(host)
        assertEquals(3 to null, list.rows("goat").size to list.more("goat"))
        assertTrue(list.more("website")!!.paging.isFailed)
        assertEquals(3 to true, list.header("website").run { count to isAtLeast })
        assertFalse("one row says it", list.uiState.value.paging.isVisible)
        host.refused.clear()
        list.showMoreOfProject(list.more("website")!!)
        host.serve()
        assertEquals(3 to null, list.rows("website").size to list.more("website"))
    }

    @Test
    fun switchingTheViewKeepsEveryThreadAndAsksForNothing() = runs {
        val host = ZeroIdleHost(this)
        repeat(30) { host.thread("t$it", project = listOf("p1", "p2", null)[it % 3], minute = it) }
        val list = show(host)
        val asked = host.asked.size
        assertEquals(30, list.items.filterIsInstance<ThreadListV2Entry.ProjectHeader>().sumOf { it.count })
        assertEquals("the threads without a project come last", null, list.items.filterIsInstance<ThreadListV2Entry.ProjectHeader>().last().label)
        list.setByProject(false)
        testScheduler.runCurrent()
        assertEquals(30, list.items.filterIsInstance<ThreadListV2Entry.ShelfHeader>().single().count)
        list.setByProject(true)
        testScheduler.runCurrent()
        assertEquals(30, list.items.filterIsInstance<ThreadListV2Entry.ProjectHeader>().sumOf { it.count })
        assertEquals(asked, host.asked.size)
    }

    @Test
    fun withoutTheRuleThereIsNoProjectViewEvenWhenItWasChosen() = runs {
        val host = ZeroIdleHost(this)
        host.thread("t")
        show(host)
        val list = host.list(ThreadsFilterStore(storage))
        assertFalse(list.canListByProject)
        assertTrue(list.items.none { it is ThreadListV2Entry.ProjectHeader })
    }

    internal companion object {
        private val NAMES = mapOf("p1" to "goat", "r1" to "goat", "p2" to "website", "p3" to "notes", "p4" to "garden", "p5" to "music")

        /** By the project id, newest project first. */
        val SCRIPTED = ProjectSectionsSource { input ->
            val listed = orderedForShelf(input.threads, input.metadata, input.order).groupBy { NAMES[input.metadata[it.id]?.projectId?.let { id -> HostScopedThreadId.parse(id).threadId }] }
            val known = input.projects.mapNotNull { NAMES[it.id] }.distinct()
            (known + (listed.keys - known.toSet())).distinct().map { name ->
                val own = listed[name].orEmpty()
                val here = input.projects.filter { NAMES[it.id] == name && name != null }.map { ProjectOnMachine(it.environmentId, it.id) }
                val there = if (name == "goat") listOf(ProjectOnMachine(ZeroIdleHost.MACMINI, "r1")) else emptyList()
                ProjectSection(name ?: "none", name, (here + there).toSet(), own.map { it.id }) to own.maxOfOrNull { it.updatedEpochMs }
            }.sortedWith(compareBy<Pair<ProjectSection, Long?>> { it.first.label == null }.thenByDescending { it.second ?: 0L }).map { it.first }
        }
    }
}
