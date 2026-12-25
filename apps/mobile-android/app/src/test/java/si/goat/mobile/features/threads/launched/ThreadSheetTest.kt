package si.goat.mobile.features.threads.launched

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.RustGroupFilter
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.LaunchedGroup
import si.goat.mobile.words

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadSheetTest {
    private fun test(body: suspend TestScope.() -> Unit) = runTest(UnconfinedTestDispatcher(), testBody = body)
    private fun TestScope.sheet(computers: FakeComputers, group: LaunchedGroup, vararg listed: LaunchedThread) =
        ThreadSheetModel(group, listOf(group, *listed), computers, backgroundScope, clockMs = { 5L })

    private fun ThreadSheetModel.titles() = state.value.rows.map { it.entry.thread.title }
    private fun ThreadSheetModel.unread() = state.value.rows.filter { it.entry.isUnread }.map { it.entry.thread.title }
    private fun page(from: Int, count: Int, unread: Boolean = false) =
        Array(count) { launchedThread("t" + (from + it), unread = unread, at = 10_000L - from - it) }

    @Test
    fun itOpensOnWhatRunsElseOnWhatIsUnreadElseOnAll() = test {
        fun opensOn(group: LaunchedGroup) = sheet(FakeComputers(), group).state.value.filter
        assertEquals(RustGroupFilter.RUNNING, opensOn(coordinator(total = 9, running = 1, unread = 3)))
        assertEquals(RustGroupFilter.RUNNING, opensOn(coordinator(total = 9, needsYou = 1)))
        assertEquals(RustGroupFilter.UNREAD, opensOn(coordinator(total = 9, unread = 3)))
        assertEquals(RustGroupFilter.ALL, opensOn(coordinator(total = 9)))
    }

    @Test
    fun allShows25ThreadsAndTheNext25WhenAsked() = test {
        val computers = FakeComputers(listOf(source(60)))
        val sheet = sheet(computers, coordinator(total = 60))
        assertTrue(sheet.state.value.isLoading)
        computers.pages.single().give(*page(0, 25), next = "c1", remaining = 35)
        assertEquals(List(25) { "t$it" }, sheet.titles())
        assertEquals("Nothing more loads by itself", 1, computers.pages.size)
        sheet.loadMore()
        sheet.loadMore()
        assertEquals("One page at a time", listOf(null, "c1"), computers.pages.map { it.before })
        computers.pages.last().give(*page(25, 25), next = "c2", remaining = 10)
        assertEquals(50, sheet.titles().size)
        assertTrue(sheet.state.value.hasMore)
    }

    @Test
    fun threadsOnALinkedMachineFollowThoseOfTheFirst() = test {
        val computers = FakeComputers(listOf(source(1), source(1, key = "g2", node = "node_2")))
        val sheet = sheet(computers, coordinator(total = 2))
        computers.pages.last().give(launchedThread("here"))
        assertEquals("node_2", computers.pages.last().source.nodeId)
        assertNull(computers.pages.last().before)
        computers.pages.last().give(launchedThread("there"))
        assertEquals(setOf("here", "there"), sheet.titles().toSet())
        assertFalse(sheet.state.value.hasMore)
    }

    @Test
    fun unreadGoesOnUntilItHasAsManyThreadsAsTheLineCounts() = test {
        val computers = FakeComputers(listOf(source(75)))
        val sheet = sheet(computers, coordinator(total = 75, unread = 2))
        computers.pages.last().give(*page(0, 24), launchedThread("new-1", unread = true), next = "c1", remaining = 50)
        assertEquals(listOf("new-1"), sheet.titles())
        assertEquals(listOf(null, "c1"), computers.pages.map { it.before })
        computers.pages.last().give(*page(24, 24), launchedThread("new-2", unread = true), next = "c2", remaining = 25)
        assertEquals(setOf("new-1", "new-2"), sheet.titles().toSet())
        assertEquals("It has them all now", 2, computers.pages.size)
        assertFalse(sheet.state.value.isLoading)
    }

    @Test
    fun aPageThatFailsWaitsForRetryAndThenGoesOnAtTheSamePlace() = test {
        val computers = FakeComputers(listOf(source(50)))
        val sheet = sheet(computers, coordinator(total = 50))
        computers.pages.last().give(*page(0, 25), next = "c1", remaining = 25)
        sheet.loadMore()
        computers.pages.last().answer.complete(CoreValueResult.Failure("no"))
        assertTrue(sheet.state.value.loadFailed)
        assertEquals("What was loaded stays", 25, sheet.titles().size)
        sheet.select(RustGroupFilter.UNREAD)
        sheet.select(RustGroupFilter.ALL)
        assertEquals("It does not ask again by itself", 2, computers.pages.size)
        sheet.loadMore()
        assertEquals("c1", computers.pages.last().before)
        assertFalse(sheet.state.value.loadFailed)
    }

    @Test
    fun markAllAsReadClearsTheSheetAtTheTap() = test {
        val computers = FakeComputers(listOf(source(2)))
        val sheet = sheet(computers, coordinator(total = 2, unread = 2))
        computers.pages.last().give(launchedThread("a", unread = true), launchedThread("b", unread = true))
        assertEquals("2 threads · 2 unread", sheet.state.value.parts.words())
        sheet.markAllRead()
        assertEquals(emptyList<String>(), sheet.titles())
        assertEquals("2 threads", sheet.state.value.parts.words())
        assertFalse("The button goes too", sheet.state.value.hasUnread)
        assertNull(sheet.state.value.readFailure)
        assertEquals(setOf("$HOST::lead"), computers.plans.single().groups.keys)
    }

    @Test
    fun aReadTheComputerRefusesComesBackWithTheReasonAndIsNotSentAgain() = test {
        val computers = FakeComputers(listOf(source(1))).apply { refuseGroup = true }
        val sheet = sheet(computers, coordinator(total = 1, unread = 1))
        computers.pages.last().give(launchedThread("a", unread = true))
        sheet.markAllRead()
        assertEquals(listOf("a"), sheet.titles())
        assertEquals("1 thread · 1 unread", sheet.state.value.parts.words())
        assertEquals("The computer said no.", sheet.state.value.readFailure)
        assertEquals(1, computers.sent.size)
        computers.refuseGroup = false
        sheet.markAllRead()
        assertNull("A new tap clears it", sheet.state.value.readFailure)
        assertEquals(2, computers.sent.size)
    }

    @Test
    fun newsAfterTheReadIsUnreadAgain() = test {
        val group = coordinator(total = 1, unread = 1, children = listOf(launchedThread("a")))
        val sheet = sheet(FakeComputers(), group, launchedThread("a", unread = true))
        sheet.select(RustGroupFilter.ALL)
        assertEquals(listOf("a"), sheet.unread())
        sheet.markAllRead()
        assertEquals(emptyList<String>(), sheet.unread())
        val later = group.copy(counts = group.counts.copy(unread = 1, total = 2))
        sheet.show(listOf(later, launchedThread("a", unread = true)))
        assertEquals("The line counts what the computer says now", "2 threads · 1 unread", sheet.state.value.parts.words())
    }

    @Test
    fun aReadEndsWhereTheCountsAndCardsOnScreenEnd() = test {
        val computers = FakeComputers(listOf(source(1)))
        val group = coordinator(total = 1, unread = 1).let { it.copy(counted = listOf(countedGroup(it.counts, latestSeq = 812))) }
        val sheet = sheet(computers, group)
        computers.pages.last().give(launchedThread("a", unread = true, sequence = 5))
        // The computer counts more by now, and the list has not drawn it.
        computers.groupCounts.value = mapOf(group.coordinator.id to CoordinatorCounts(group.counts.copy(unread = 2), listOf(countedGroup(group.counts, latestSeq = 900))))
        sheet.markAllRead()
        val read = computers.plans.single()
        assertEquals(listOf(812L), read.groups.getValue(group.coordinator.id).groups.map { it.group.latestSeq })
        assertEquals(mapOf("$HOST::a" to 5L), read.threads)
    }

    @Test
    fun aSheetOpenedBeforeTheComputerNamedItsListsStartsAgainWithThem() = test {
        val computers = FakeComputers()
        val sheets = LaunchedSheets({ computers }, backgroundScope) { 5L }
        val group = coordinator(total = 30)
        sheets.onList(listOf(group))
        sheets.openThreads(group.coordinator.id)
        assertFalse(sheets.threads.value!!.state.value.hasMore)
        computers.sources = listOf(source(30))
        sheets.onList(listOf(group))
        computers.pages.single().give(*page(0, 25), next = "c1", remaining = 5)
        assertEquals(25, sheets.threads.value!!.titles().size)
        computers.sources = listOf(source(31))
        sheets.onList(listOf(group))
        assertEquals("Another count is no other list", 1, computers.pages.size)
        assertEquals(25, sheets.threads.value!!.titles().size)
        computers.sources = emptyList()
        sheets.onList(listOf(group))
        assertTrue("What was not loaded is still missing", sheets.threads.value!!.state.value.hasMore)
    }

    @Test
    fun aFinishedThreadStaysInTheSheetWhenTheComputerStopsSendingItButStillCountsIt() = test {
        val threads = listOf("quiet", "news").map { launchedThread(it, unread = it == "news") }
        val group = coordinator(total = 2, children = threads).let { it.copy(counted = listOf(countedGroup(it.counts))) }
        val sheet = sheet(FakeComputers(), group, *threads.toTypedArray())
        sheet.select(RustGroupFilter.ALL)
        sheet.show(listOf(group.copy(childIds = emptyList())))
        assertEquals(listOf("quiet"), sheet.titles())
    }

    @Test
    fun aThreadThatLeavesTheCoordinatorLeavesTheSheet() = test {
        val a = launchedThread("a")
        val b = launchedThread("b")
        val sheet = sheet(FakeComputers(), coordinator(total = 2, children = listOf(a, b)), a, b)
        assertEquals(setOf("a", "b"), sheet.titles().toSet())
        sheet.show(listOf(coordinator(total = 1, children = listOf(b)), a, b))
        assertEquals(listOf("b"), sheet.titles())
    }

    @Test
    fun aThreadThatStartsToRunMovesIntoRunning() = test {
        val quiet = launchedThread("a")
        val group = coordinator(total = 1, children = listOf(quiet))
        val sheet = sheet(FakeComputers(), group, quiet)
        sheet.select(RustGroupFilter.RUNNING)
        assertEquals(emptyList<String>(), sheet.titles())
        sheet.show(listOf(group, launchedThread("a", status = ThreadListStatus.WORKING)))
        assertEquals(listOf("a"), sheet.titles())
    }

    @Test
    fun aPageThatArrivesAfterClosingChangesNothing() = test {
        val computers = FakeComputers(listOf(source(1)))
        val sheet = sheet(computers, coordinator(total = 1))
        val last = sheet.state.value
        sheet.close()
        computers.pages.single().give(launchedThread("late"))
        assertEquals(last, sheet.state.value)
    }

    @Test
    fun aSheetOnTheSavedScreenSaysThatItCanNotLoadOrReadTheRest() = test {
        val group = coordinator(total = 30, unread = 4)
        val sheets = LaunchedSheets({ ThreadsOnThisPhone(si.goat.mobile.preview.PreviewGoatCoreClient()) }, backgroundScope) { 5L }
        sheets.onList(listOf(group))
        sheets.openThreads(group.coordinator.id)
        val sheet = sheets.threads.value!!
        assertTrue(sheet.state.value.loadFailed && sheet.state.value.hasMore)
        sheet.markAllRead()
        assertNotNull(sheet.state.value.readFailure)
        assertEquals("30 threads · 4 unread", sheet.state.value.parts.words())
    }

    @Test
    fun aSheetOpenedWhileNothingIsKnownBecomesCompleteWhenTheComputerSentEverything() = test {
        val computers = FakeComputers(listOf(LaunchedGroupSource.unknown("lead")))
        val sheets = LaunchedSheets({ computers }, backgroundScope) { 5L }
        val group = coordinator(total = 2)
        sheets.onList(listOf(group))
        sheets.openThreads(group.coordinator.id)
        assertTrue(sheets.threads.value!!.state.value.hasMore)
        computers.sources = emptyList()
        sheets.onList(listOf(group))
        assertFalse(sheets.threads.value!!.state.value.hasMore)
    }

    @Test
    fun oneThreadIsReadUpToTheCardInTheList() = test {
        val computers = FakeComputers()
        val sheets = LaunchedSheets({ computers }, backgroundScope) { 5L }
        sheets.onList(listOf(coordinator(total = 1), launchedThread("a", unread = true, sequence = 6L)))
        sheets.noteRead("$HOST::a")
        assertEquals(mapOf("$HOST::a" to 6L), computers.plans.single().threads)
    }

    @Test
    fun aSheetFromTheSavedScreenGoesOnWithTheComputerWhenItConnects() = test {
        var client: LaunchedThreadsClient = FakeComputers()
        val sheets = LaunchedSheets({ client }, backgroundScope) { 5L }
        val group = coordinator(total = 30)
        sheets.onList(listOf(group))
        sheets.openThreads(group.coordinator.id)
        sheets.threads.value!!.select(RustGroupFilter.UNREAD)
        val connected = FakeComputers(listOf(source(30)))
        client = connected
        sheets.onList(listOf(group))
        assertEquals("The filter stays", RustGroupFilter.UNREAD, sheets.threads.value!!.state.value.filter)
        sheets.threads.value!!.select(RustGroupFilter.ALL)
        assertEquals(1, connected.pages.size)
        sheets.closeThreads()
        sheets.onList(listOf(group))
        assertNull(sheets.threads.value)
    }

    @Test
    fun closingTheThreadsOfAThreadGoesBackToItsCoordinator() = test {
        val computers = FakeComputers(listOf(source(1)))
        val sheets = LaunchedSheets({ computers }, backgroundScope) { 5L }
        val group = coordinator(total = 1)
        sheets.onList(listOf(group))
        sheets.openThreads(group.coordinator.id)
        computers.pages.last().give(launchedThread("a"))
        sheets.openInside(sheets.threads.value!!.state.value.rows.single())
        assertEquals("a", sheets.threads.value!!.state.value.title)
        sheets.closeThreads()
        assertEquals("lead", sheets.threads.value!!.state.value.title)
        sheets.closeThreads()
        assertNull(sheets.threads.value)
        assertNotNull(computers.pages)
    }
}
