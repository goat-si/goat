package si.goat.mobile.core.rpc

import java.time.Instant
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.ZeroIdleHost
import si.goat.mobile.ZeroIdleHost.Companion.MACMINI
import si.goat.mobile.core.ffi.RustThreadOrder
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2ShelfKind
import si.goat.mobile.features.threads.list.ThreadsViewModel

/** A computer that sends only active threads counts the rest. The app reads them in the background, so the list reaches every one. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadPagesTest {
    private fun TestScope.host(fill: ZeroIdleHost.() -> Unit) = ZeroIdleHost(this).apply(fill)
    private val ThreadsViewModel.shelf get() =
        uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ShelfHeader>().singleOrNull { it.kind == ThreadListV2ShelfKind.SETTLED }
    private val ThreadsViewModel.count get() = shelf?.let { "${it.count}" + if (it.isAtLeast) "+" else "" }
    private val ThreadsViewModel.rows get() = uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().map { it.thread.title }

    /** Taps Show more until nothing is left. */
    private fun TestScope.openAll(host: ZeroIdleHost, list: ThreadsViewModel) {
        if (list.shelf?.expanded != true) list.toggleSettledShelf()
        host.serve()
        var taps = 0
        while (list.uiState.value.paging.canLoadMore && taps++ < 100) { list.loadMore(); host.serve() }
        testScheduler.runCurrent()
    }

    @Test
    fun everyThreadTheComputerHoldsBackIsListed() = runTest(UnconfinedTestDispatcher()) {
        val host = host { repeat(40) { thread("t$it", minute = it) { if (it < 4) put("status", "running") } } }
        host.answer()
        val list = host.list()
        assertEquals("36", list.count)
        assertEquals("the closed shelf shows no rows", 4, list.rows.size)
        list.toggleSettledShelf()
        assertEquals((39 downTo 30).map { "t$it" }, list.rows.drop(4))
        assertEquals(20 to 26, list.uiState.value.paging.run { step to left })
        list.loadMore()
        assertEquals(30, list.rows.size - 4)
        assertEquals("fewer than a step are left", 6 to null, list.uiState.value.paging.run { step to left })
        list.loadMore()
        assertEquals("t4", list.rows.last())
        assertFalse(list.uiState.value.paging.canLoadMore)
        list.toggleSettledShelf()
        list.toggleSettledShelf()
        assertEquals("closing starts again with ten", 14, list.rows.size)
    }

    @Test
    fun threadsOfALinkedMachineAreListedToo() = runTest(UnconfinedTestDispatcher()) {
        val host = host { repeat(40) { thread("t$it", node = MACMINI, minute = it) } }
        host.answer()
        val list = host.list()
        assertEquals("40", list.count)
        openAll(host, list)
        assertEquals(40, list.rows.toSet().size)
    }

    @Test
    fun severalHundredThreadsInManyProjectsAreCountedAsTheComputerCountsThem() = runTest(UnconfinedTestDispatcher()) {
        val host = host {
            repeat(300) { n ->
                thread("t$n", project = if (n % 7 == 0) null else "p${n % 6}", minute = n) {
                    when {
                        n % 30 == 0 -> put("settledOverride", "active")
                        n % 25 == 1 -> put("snoozedUntil", "2027-12-31T00:00:00Z")
                        n % 11 == 0 -> put("settledOverride", "settled")
                    }
                }
            }
            repeat(200) { thread("c$it") { put("launchedBy", JSONObject().put("threadId", "t1").put("kind", "launch").put("via", "launch")) } }
        }
        host.answer()
        val list = host.list()
        assertEquals("the threads of a coordinator are not read", 300, host.computer.client.workspace.value.threads.size)
        assertEquals("${300 - 10 - 12}", list.count)
        openAll(host, list)
        assertEquals(300 - 12, list.rows.toSet().size)
    }

    @Test
    fun overTheLimitTheNumberHasAPlusAndShowMoreReachesTheOldestThread() = runTest(UnconfinedTestDispatcher()) {
        val host = host { repeat(700) { thread("t$it", project = "p${it % 2}", minute = it) } }
        host.answer()
        val list = host.list()
        assertEquals("500+", list.count)
        assertTrue(host.asked.all { it.getInt("limit") == 100 })
        openAll(host, list)
        assertEquals("700", list.count)
        assertEquals(700, list.rows.toSet().size)
    }

    @Test
    fun aPageThatFailsKeepsWhatIsThereAndCanBeAskedAgain() = runTest(UnconfinedTestDispatcher()) {
        val host = host {
            repeat(12) { thread("a$it", project = "p1", minute = it) }
            repeat(12) { thread("b$it", project = "p2", minute = it) }
        }
        host.refused += "project:p2"
        host.answer()
        val list = host.list()
        assertEquals("12+", list.count)
        list.toggleSettledShelf()
        list.loadMore()
        val end = list.uiState.value.paging
        assertTrue("$end", end.isFailed && end.canLoadMore)
        host.refused.clear()
        list.loadMore()
        host.serve()
        assertEquals("24", list.count)
    }

    @Test
    fun aComputerThatDoesNotAnswerFailsThePageAfterAWhile() = runTest(UnconfinedTestDispatcher()) {
        val host = host { thread("t") }
        host.isSilent = true
        host.answer()
        assertTrue(host.fill.status.isLoading)
        advanceTimeBy(21_000)
        assertTrue(host.fill.status.hasFailed)
    }

    @Test
    fun afterANewConnectionTheRowsStayAndOnlyWhatIsGoneLeaves() = runTest(UnconfinedTestDispatcher()) {
        val host = host {
            repeat(30) { thread("t$it", minute = it) }
            thread("busy", minute = 99) { put("status", "running") }
        }
        host.answer()
        val list = host.list()
        openAll(host, list)
        assertEquals(31, list.rows.size)
        host.disconnect()
        assertEquals("the rows stay while the computer is away", 31, list.rows.size)
        assertTrue("away, nobody knows the number", list.shelf!!.isAtLeast)
        host.cards.getValue(null).remove("t3")
        host.cards.getValue(null).getValue("busy").put("status", "idle").put("appliedSeq", 900)
        host.reconnect()
        host.isSilent = true
        host.answer()
        assertEquals("nothing leaves before its group was read", 31, list.rows.size)
        assertEquals(
            "what the answer does not name has ended", ThreadListStatus.READY,
            list.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().single { it.thread.title == "busy" }.status,
        )
        host.isSilent = false
        host.serve()
        assertEquals(30, list.rows.size)
        assertFalse("t3" in list.rows)
        assertEquals("busy keeps its place until Priority lets it go", "29", list.count)
    }

    @Test
    fun aNewConnectionReadsAGroupAgainAlsoWhenItsCountsAreTheSame() = runTest(UnconfinedTestDispatcher()) {
        val host = host { repeat(3) { thread("t$it", minute = it) } }
        host.answer()
        host.disconnect()
        host.cards.getValue(null).getValue("t1").put("title", "Renamed").put("appliedSeq", 900)
        host.reconnect()
        host.answer()
        assertTrue("Renamed" in host.computer.client.workspace.value.threads.map { it.title })
        assertEquals("once on each connection", 2, host.asked.size)
    }

    @Test
    fun theThreadsOfAnArchivedCoordinatorGetRowsWhileThePhoneIsConnected() = runTest(UnconfinedTestDispatcher()) {
        fun JSONObject.under(owner: String, via: String = "launch") = put("launchedBy", JSONObject().put("threadId", owner).put("kind", "launch").put("via", via))
        val host = host {
            thread("lead", minute = 500)
            repeat(155) { thread("c$it", minute = it) { under("lead") } }
            thread("task") { under("lead", via = "delegate_task") }
            thread("sub") { under("lead").put("kind", "subagent") }
        }
        host.answer()
        val list = host.list()
        assertEquals("1", list.count)
        host.change("lead") { put("archivedAt", "2026-12-27T06:44:00Z") }
        host.serve()
        assertEquals("a task and a subagent have no row", "155", list.count)
        assertEquals(155, host.computer.client.workspace.value.threads.count { !it.isArchived && it.title.startsWith("c") })
    }

    @Test
    fun aMachineThatNamesOnlyAPartOfItsGroupsLeavesThePlus() = runTest(UnconfinedTestDispatcher()) {
        val host = host { repeat(5) { thread("t$it") } }
        host.unnamed[null] = 96
        host.answer()
        assertEquals("5+", host.list().count)
    }

    @Test
    fun aMachineThatIsOfflineLeavesThePlusAndIsNotAsked() = runTest(UnconfinedTestDispatcher()) {
        val host = host {
            thread("here")
            thread("there", node = MACMINI)
        }
        host.offline += MACMINI
        host.answer()
        assertEquals("1+", host.list().count)
        assertEquals(1, host.asked.size)
        host.offline.clear()
        host.sendRows(MACMINI, isReset = false)
        host.serve()
        assertEquals("2", host.list().count)
    }

    @Test
    fun aGroupThatAppearsAndAResetOfOneMachineAreRead() = runTest(UnconfinedTestDispatcher()) {
        val host = host {
            thread("here")
            thread("there", node = MACMINI)
        }
        host.answer()
        val list = host.list()
        assertEquals("2", list.count)
        host.thread("new", project = "p9", node = MACMINI)
        host.computer.emit(
            JSONObject().put("type", "cards_reset").put("subId", host.runtime.rpcCoordinator.subscriptionIdForScope(ENV, "ws:cards:$ENV"))
                .put("machine", JSONObject().put("nodeId", MACMINI).put("name", "macmini")),
        )
        host.sendRows(MACMINI)
        host.serve()
        assertEquals("3", list.count)
    }

    @Test
    fun aMachineFilterCountsOnlyThatMachine() = runTest(UnconfinedTestDispatcher()) {
        val host = host {
            repeat(3) { thread("here$it") }
            repeat(2) { thread("there$it", node = MACMINI) }
        }
        host.unnamed[null] = 4
        host.answer()
        val list = host.list()
        assertEquals("5+", list.count)
        list.selectMachine(MACMINI)
        testScheduler.runCurrent()
        assertEquals("that machine named all it has", "2", list.count)
    }

    @Test
    fun theLineOfACoordinatorOnTheShelfOpensItsThreads() = runTest(UnconfinedTestDispatcher()) {
        val host = host {
            thread("lead", project = "p1", minute = 1)
            repeat(30) { thread("t$it", minute = 10 + it) }
            repeat(3) { thread("c$it") { put("launchedBy", JSONObject().put("threadId", "lead").put("kind", "launch").put("via", "launch")) } }
        }
        host.answer()
        val list = host.list()
        openAll(host, list)
        assertEquals("lead", list.rows.last())
        val line = list.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().single()
        list.sheets.openThreads(line.coordinatorId)
        host.serve()
        assertEquals(setOf("c0", "c1", "c2"), list.sheets.threads.value!!.state.value.rows.map { it.entry.thread.title }.toSet())
    }

    @Test
    fun theChosenOrderPutsTheShelfInOrderAndIsKeptOverARestart() = runTest(UnconfinedTestDispatcher()) {
        val host = host {
            repeat(40) { n -> thread("t$n", minute = n) { put("createdAt", Instant.parse("2026-12-01T00:00:00Z").plusSeconds((100L - n) * 60).toString()) } }
        }
        host.answer()
        val storage = InMemoryFleetKeyValueStore()
        val list = host.list(ThreadsFilterStore(storage))
        openAll(host, list)
        assertEquals((39 downTo 0).map { "t$it" }, list.rows)
        list.setThreadOrder(RustThreadOrder.CREATED)
        testScheduler.runCurrent()
        assertEquals((0..39).map { "t$it" }, list.rows)
        val later = host.list(ThreadsFilterStore(storage))
        assertEquals(RustThreadOrder.CREATED, later.uiState.value.threadOrder)
        assertEquals("the shelf stays open too", (0..9).map { "t$it" }, later.rows)
    }

    @Test
    fun theLastChangeOfTheCardPlacesItNotTheLastActivity() = runTest(UnconfinedTestDispatcher()) {
        val host = host {
            thread("renamed", minute = 5) { put("lastActivityAt", "2026-12-02T00:00:00Z") }
            thread("used", minute = 3) { put("lastActivityAt", "2026-12-19T00:00:00Z") }
        }
        host.answer()
        val list = host.list()
        list.toggleSettledShelf()
        assertEquals(listOf("renamed", "used"), list.rows)
    }
}
