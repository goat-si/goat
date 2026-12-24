package si.goat.mobile.features.threads.launched

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.RustJobStatus
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.LaunchedSlice
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.words

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class JobSheetTest {
    private fun test(body: suspend TestScope.() -> Unit) = runTest(UnconfinedTestDispatcher(), testBody = body)
    private fun TestScope.sheet(computers: FakeComputers) = JobSheetModel(externalJob("a"), computers, backgroundScope)
    private fun FakeComputers.give(detail: String) = jobs.last().answer.complete(CoreValueResult.Success(detail))
    private fun List<LaunchedThread>.titles() = map { it.thread.title }

    @Test
    fun aJobShowsWhatNeedsThePersonWhatRunsAndWhatIsDone() = test {
        val computers = FakeComputers()
        val sheet = sheet(computers)
        assertEquals("The title is there before the answer", "Job a", sheet.state.value.job.title)
        assertTrue(sheet.state.value.isLoading)
        computers.give(jobDetail(active = listOf("runs"), asks = listOf("asks"), completed = listOf("d1", "d2"), next = "c1", pullRequests = true))
        val state = sheet.state.value
        assertEquals(listOf(listOf("asks"), listOf("runs"), listOf("d1", "d2")), listOf(state.needsYou, state.running, state.completed).map { it.titles() })
        assertEquals(listOf(12) to listOf("Report"), state.pullRequests.map { it.number } to state.artifacts.map { it.title })
        assertTrue(state.hasMore)
        sheet.loadMore()
        assertEquals("c1", computers.jobs.last().params.getString("completedCursor"))
        computers.give(jobDetail(completed = listOf("d3")))
        assertEquals(listOf("d1", "d2", "d3"), sheet.state.value.completed.titles())
        assertEquals("The first sections stay", listOf("asks"), sheet.state.value.needsYou.titles())
        assertFalse(sheet.state.value.hasMore)
    }

    @Test
    fun aJobThatChangesLoadsAgainAndAlsoWhenItChangedDuringALoad() = test {
        val computers = FakeComputers()
        val sheet = sheet(computers)
        computers.changedJobs.emit(ChangedJobs(HOST, setOf("a")))
        assertEquals("One request at a time", 1, computers.jobs.size)
        computers.give(jobDetail(title = "Before"))
        assertEquals(2, computers.jobs.size)
        computers.give(jobDetail(title = "After"))
        assertEquals("After", sheet.state.value.job.title)
        computers.changedJobs.emit(ChangedJobs(HOST, setOf("another")))
        assertEquals(2, computers.jobs.size)
        sheet.close()
        computers.changedJobs.emit(ChangedJobs(HOST, setOf("a")))
        assertEquals("A closed sheet asks for nothing", 2, computers.jobs.size)
    }

    @Test
    fun aFailedLoadWaitsForRetryAndAsksForTheSamePage() = test {
        val computers = FakeComputers()
        val sheet = sheet(computers)
        computers.jobs.last().answer.complete(CoreValueResult.Failure("no"))
        assertTrue(sheet.state.value.loadFailed)
        sheet.retry()
        computers.give(jobDetail(completed = listOf("d1"), next = "c1"))
        sheet.loadMore()
        computers.give("not a job")
        assertTrue(sheet.state.value.loadFailed)
        assertEquals(listOf("d1"), sheet.state.value.completed.titles())
        sheet.retry()
        assertEquals("c1", computers.jobs.last().params.getString("completedCursor"))
    }

    private fun JobSheetModel.unread() = state.value.let { (it.running + it.completed).filter { thread -> thread.isUnread }.titles() }

    @Test
    fun readingAJobTakesOneRequestAndLooksReadAtOnce() = test {
        val computers = FakeComputers()
        val sheet = sheet(computers)
        assertFalse("Nothing is unread before the answer", sheet.state.value.hasUnread)
        computers.give(jobDetail(active = listOf("runs"), completed = listOf("d1", "d2"), unread = listOf("d1", "d2")))
        assertTrue(sheet.state.value.hasUnread)
        repeat(2) { sheet.markAllRead() }
        assertEquals("One request, also after a second tap", listOf(ExternalJobRef(HOST, "a")), computers.jobReads)
        assertEquals(emptyList<String>(), sheet.unread())
        assertFalse(sheet.state.value.hasUnread)
        computers.jobReadAnswer.complete(CoreActionResult.Accepted)
        computers.give(jobDetail(active = listOf("runs"), completed = listOf("d1", "d2")))
        assertFalse(sheet.state.value.hasUnread)
        assertEquals(null, sheet.state.value.readFailure)
        computers.changedJobs.emit(ChangedJobs(HOST, setOf("a")))
        computers.give(jobDetail(active = listOf("runs"), completed = listOf("d1", "d2"), unread = listOf("d2"), sequence = 2))
        assertEquals("News after the tap is unread", listOf("d2"), sheet.unread())
        assertTrue(sheet.state.value.hasUnread)
    }

    @Test
    fun aJobThatCouldNotBeReadIsUnreadAgainAndSaysWhy() = test {
        val computers = FakeComputers()
        val sheet = sheet(computers)
        computers.give(jobDetail(completed = listOf("d1"), unread = listOf("d1")))
        sheet.markAllRead()
        computers.jobReadAnswer.complete(CoreActionResult.Rejected("The computer said no."))
        assertEquals("The computer said no.", sheet.state.value.readFailure)
        assertEquals(listOf("d1"), sheet.unread())
        assertTrue(sheet.state.value.hasUnread)
        computers.jobReadAnswer = CompletableDeferred()
        sheet.markAllRead()
        assertEquals("A new try starts without the old failure", null, sheet.state.value.readFailure)
        assertEquals(2, computers.jobReads.size)
    }

    @Test
    fun aLongLineBreaksBetweenItsCountsAndNotInsideOne() {
        assertEquals("1,475\u00A0threads · 42\u00A0unread", withWholeCounts("1,475 threads · 42 unread"))
        assertEquals("안\u00A0\u2060읽\u2060음\u00A042\u2060개", withWholeCounts("안 읽음 42개"))
    }

    @Test
    fun activeJobsStandInPriorityAmongTheCoordinators() {
        val asks = launchedThread("asks", status = ThreadListStatus.APPROVAL)
        val runs = launchedThread("runs", status = ThreadListStatus.WORKING)
        fun rows(input: ThreadListV2Input) = buildThreadListV2Partition(input).entries.mapNotNull {
            (it as? ThreadListV2Entry.ThreadRow)?.thread?.title ?: (it as? ThreadListV2Entry.JobRow)?.item?.job?.title
        }
        val jobs = listOf(externalJob("needs", RustJobStatus.NEEDS_YOU), externalJob("works"))
        val input = ThreadListV2Input(
            threads = listOf(asks.thread, runs.thread), metadataByThreadId = listOf(asks, runs).associate { it.thread.id to it.metadata!! },
            launched = LaunchedSlice(jobs = ExternalJobLists(jobs)), nowEpochMs = 2_000L,
        )
        assertEquals("What asks goes first, then what runs", listOf("Job needs", "asks", "Job works", "runs"), rows(input))
        val two = listOf(
            externalJob("old", updatedAt = "2026-12-24T09:00:00Z"), externalJob("failed", RustJobStatus.FAILED), externalJob("new", updatedAt = "2026-12-24T11:00:00Z", host = "env_2"),
            externalJob("asks-there", RustJobStatus.NEEDS_YOU, host = "env_2"),
        )
        val mixed = rows(input.copy(threads = emptyList(), metadataByThreadId = emptyMap(), launched = LaunchedSlice(jobs = ExternalJobLists(two))))
        assertEquals("The jobs of all computers are in one order", listOf("Job asks-there", "Job new", "Job old", "Job failed"), mixed)
        val header = buildThreadListV2Partition(input).entries.filterIsInstance<ThreadListV2Entry.PriorityHeader>().single()
        assertEquals("The header counts jobs too", 4, header.count)
        val job = buildThreadListV2Partition(input).entries.filterIsInstance<ThreadListV2Entry.JobRow>().last()
        assertEquals("8 threads · 2 running · Job", job.parts.words())
        assertEquals("Another machine's jobs are not on this one", listOf("asks", "runs"), rows(input.copy(selectedMachineId = HOST, launched = LaunchedSlice(jobs = ExternalJobLists(jobs.map { it.copy(environmentId = "env_2") })))))
        assertEquals("A list without jobs has none", listOf("asks", "runs"), rows(input.copy(launched = LaunchedSlice())))
    }
}
