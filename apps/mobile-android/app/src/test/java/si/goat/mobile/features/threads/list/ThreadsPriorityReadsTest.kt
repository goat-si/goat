package si.goat.mobile.features.threads.list

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.features.threads.launched.CoordinatorCounts
import si.goat.mobile.features.threads.launched.FakeComputers
import si.goat.mobile.features.threads.launched.HOST
import si.goat.mobile.features.threads.launched.countedGroup
import si.goat.mobile.features.threads.launched.launchedThread

/** Mark all as read in Priority. */
@OptIn(ExperimentalCoroutinesApi::class)
class ThreadsPriorityReadsTest {
    @Test
    fun aRowWhoseReadFailsComesBackAndIsReportedWhileTheOthersStayRead() = runTest(UnconfinedTestDispatcher()) {
        val computers = FakeComputers().apply { refusedThreads = setOf("$HOST::b") }
        val local = MutableStateFlow(ThreadsPartitionLocalState(priorityReleaseVersions = mapOf("other" to 7L)))
        val reported = mutableListOf<CoreActionResult>()
        val threads = listOf("a", "b", "c").map { launchedThread(it, unread = true, sequence = 4L) }
        val plan = buildMarkAllReadPlan(threads.map { it.thread }, emptyMap(), threads.associate { it.thread.id to it.metadata!! })
        ThreadsPriorityReads(backgroundScope, { computers }, local, { 5L }) { reported += it }.run(plan)
        assertEquals(setOf("other", "$HOST:$HOST::a", "$HOST:$HOST::c"), local.value.priorityReleaseVersions.keys)
        assertEquals(listOf<CoreActionResult>(CoreActionResult.Rejected("The computer said no.")), reported)
        assertEquals("Each is sent once", 3, computers.sent.size)
        assertEquals("Up to the card on screen", setOf(4L), computers.plans.single().threads.values.toSet())
    }

    @Test
    fun aCoordinatorWithUnreadThreadsThatAreNotLoadedIsReadAsAGroup() = runTest(UnconfinedTestDispatcher()) {
        val computers = FakeComputers().apply { refuseGroup = true }
        val local = MutableStateFlow(ThreadsPartitionLocalState())
        val lead = launchedThread("lead")
        val counts = RustGroupCounts(total = 1475, unread = 42)
        val plan = buildMarkAllReadPlan(
            listOf(lead.thread), emptyMap(), mapOf(lead.thread.id to lead.metadata!!), mapOf(lead.thread.id to CoordinatorCounts(counts, listOf(countedGroup(counts)))),
        )
        val reported = mutableListOf<CoreActionResult>()
        ThreadsPriorityReads(backgroundScope, { computers }, local, { 5L }) { reported += it }.run(plan)
        assertEquals("Up to the counts on screen", listOf(7L), computers.plans.single().groups.getValue(lead.thread.id).groups.map { it.group.latestSeq })
        assertEquals("The coordinator comes back", emptySet<String>(), local.value.priorityReleaseVersions.keys)
        assertEquals(1, reported.size)
    }
}
