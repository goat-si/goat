package si.goat.mobile.features.threads.launched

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
import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.LaunchedSlice
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.buildThreadListV2Partition

/** Threads of external jobs in the list, and the jobs that ended. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class JobThreadsAndPastJobsTest {
    /** The rules of the shared core for a computer that runs the job "active" and has [past] ended ones. */
    private fun lists(past: Long = 0): ExternalJobLists {
        val held = DirectThreadGroupsUniFfi.externalJobs()
        held.setSupported(true)
        val active = """{"jobId":"active","title":"Active","originClient":{"label":"Client","kind":"other"},"updatedAt":"2026-12-24T09:00:00Z",
            "totalThreads":2,"runningThreads":1,"needsYouThreads":0,"failedThreads":0,"unreadThreads":0}"""
        held.applyFrameJson("""{"type":"external_jobs","active":[$active],"activeTotal":1,"pastTotal":$past,"archivedTotal":0,"changedJobIds":[]}""")
        return ExternalJobLists(
            held.active().map { ExternalJobItem(HOST, it) }, listOf(PastJobs(HOST, past)).filter { it.count > 0 },
        ) { job, isQuiet, isPinned -> held.place(job.jobId, isQuiet, isPinned) }
    }

    private fun LaunchedThread.of(job: String?, by: String? = null, pinned: Boolean = false) = copy(
        thread = thread.copy(externalJob = job?.let { ExternalJobRef(HOST, it) }, isPinned = pinned),
        metadata = metadata!!.copy(launchedByThreadId = by, launchedByEnvironmentId = by?.let { HOST }),
    )

    private fun input(threads: List<LaunchedThread>, slice: LaunchedSlice = LaunchedSlice(jobs = lists())) = ThreadListV2Input(
        threads = threads.map { it.thread }, metadataByThreadId = threads.associate { it.thread.id to it.metadata!! }, launched = slice, nowEpochMs = 2_000L,
    )

    private fun rows(input: ThreadListV2Input) =
        buildThreadListV2Partition(input).entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().map { it.thread.title }.sorted()

    private val running = ThreadListStatus.WORKING

    @Test
    fun aThreadOfAJobHasNoRowOfItsOwn() {
        val threads = listOf(
            launchedThread("plain"), launchedThread("runs", status = running).of("active"), launchedThread("done", unread = true).of("active"),
            launchedThread("old").of("ended"), launchedThread("woke-up", status = running).of("ended"), launchedThread("pinned").of("active", pinned = true),
        )
        assertEquals("What runs without a known job stays visible", listOf("pinned", "plain", "woke-up"), rows(input(threads)))
        val all = listOf("done", "old", "pinned", "plain", "runs", "woke-up")
        assertEquals("Nothing is hidden while no computer has named its jobs", all, rows(input(threads, LaunchedSlice())))
        assertEquals("Search finds all of them", listOf("old"), rows(input(threads).copy(searchQuery = "old")))
    }

    @Test
    fun aThreadOfAJobKeepsItsRowWhereTheJobHasNone() {
        val asks = launchedThread("asks", status = ThreadListStatus.APPROVAL).of("active")
        val linked = asks.copy(thread = asks.thread.copy(environmentId = "env_2"), metadata = asks.metadata!!.copy(environmentId = "env_2"))
        fun shown(input: ThreadListV2Input) = buildThreadListV2Partition(input).entries.count { it is ThreadListV2Entry.JobRow } to rows(input)
        assertEquals("Behind its job", 1 to emptyList<String>(), shown(input(listOf(asks))))
        assertEquals("In its project", 0 to listOf("asks"), shown(input(listOf(asks)).copy(selectedProjectKey = "goat")))
        assertEquals("On the machine it runs on", 0 to listOf("asks"), shown(input(listOf(linked)).copy(selectedMachineId = "env_2")))
    }

    @Test
    fun aThreadInsideAGroupStaysInItAndNothingIsLostWithAHiddenThread() {
        val threads = listOf(
            launchedThread("lead"), launchedThread("helper").of("active", by = "$HOST::lead"),
            launchedThread("job-lead").of("active"), launchedThread("own-work").of(null, by = "$HOST::job-lead"), launchedThread("job-work").of("active", by = "$HOST::job-lead"),
        )
        assertEquals(listOf("lead", "own-work"), rows(input(threads)))
        assertEquals(listOf("$HOST::helper"), buildThreadListV2Partition(input(threads)).groups.getValue("$HOST::lead").childIds)
    }

    @Test
    fun aThreadOnScreenKeepsItsRowAndGetsNoneByOpening() {
        val threads = listOf(launchedThread("open").of("active"), launchedThread("plain"))
        val before = buildThreadListV2Partition(input(threads, LaunchedSlice()))
        val slice = LaunchedSlice(jobs = lists(), openRows = setOf("$HOST::open"))
        assertEquals(listOf("open", "plain"), rows(input(threads, slice.keepingRowsOf(before))))
        val without = buildThreadListV2Partition(input(threads))
        assertEquals("Opened from its job", listOf("plain"), rows(input(threads, slice.keepingRowsOf(without))))
    }

    @Test
    fun theListEndsWithTheEndedJobsOfTheComputersInView() {
        val threads = listOf(launchedThread("plain"))
        fun last(input: ThreadListV2Input) = buildThreadListV2Partition(input).entries.lastOrNull() as? ThreadListV2Entry.PastJobsRow
        val withPast = input(threads, LaunchedSlice(jobs = lists(past = 4)))
        assertEquals(4L, last(withPast)?.count)
        assertEquals("The line is there without any thread", 4L, last(withPast.copy(threads = emptyList(), metadataByThreadId = emptyMap()))?.count)
        val two = ExternalJobLists(past = listOf(PastJobs(HOST, 4), PastJobs("env_2", 3)))
        assertEquals(7L, last(input(threads, LaunchedSlice(jobs = two)))?.count)
        assertEquals(listOf(PastJobs(HOST, 4)), last(input(threads, LaunchedSlice(jobs = two)).copy(selectedMachineId = HOST))?.computers)
        assertEquals("No ended job, no line", null, last(input(threads)))
        assertEquals("Jobs have no project", null, last(withPast.copy(selectedProjectKey = "goat")))
        assertEquals(null, last(withPast.copy(searchQuery = "plain")))
    }

    private fun test(body: suspend TestScope.() -> Unit) = runTest(UnconfinedTestDispatcher(), testBody = body)
    private fun PastJobsModel.titles() = state.value.jobs.map { it.job.title }

    @Test
    fun pastJobsLoadPageByPageUntilTheEnd() = test {
        val computers = FakeComputers()
        val model = PastJobsModel(listOf(PastJobs(HOST, 3)), computers, backgroundScope)
        assertTrue(model.state.value.isLoading)
        model.loadMore()
        assertEquals("One request at a time", listOf<String?>(null), computers.past.map { it.before })
        computers.past.last().give(externalJob("1"), externalJob("2"), next = "c1")
        assertEquals(listOf("Job 1", "Job 2") to true, model.titles() to model.state.value.hasMore)
        model.loadMore()
        assertEquals("c1", computers.past.last().before)
        computers.past.last().give(externalJob("2"), externalJob("3"))
        assertEquals("A job that moved between two pages is there once", listOf("Job 1", "Job 2", "Job 3"), model.titles())
        assertFalse(model.state.value.hasMore)
        model.loadMore()
        assertEquals(2, computers.past.size)
    }

    @Test
    fun aFailedPageWaitsForRetryAndAnotherComputerIsNotHeldUp() = test {
        val computers = FakeComputers()
        val model = PastJobsModel(listOf(PastJobs(HOST, 1), PastJobs("env_2", 1)), computers, backgroundScope)
        computers.past.last().answer.complete(CoreValueResult.Failure("offline", isUnavailable = true))
        assertEquals("env_2", computers.past.last().environmentId)
        computers.past.last().give(externalJob("2", host = "env_2"))
        assertEquals(listOf("Job 2"), model.titles())
        model.loadMore()
        computers.past.last().answer.complete(CoreValueResult.Failure("offline", isUnavailable = true))
        assertTrue(model.state.value.run { loadFailed && hasMore && !isLoading })
        model.loadMore()
        assertEquals(HOST, computers.past.last().environmentId)
        computers.past.last().give(externalJob("1"))
        assertEquals("Computer after computer", listOf("Job 1", "Job 2"), model.titles())
        assertFalse(model.state.value.run { loadFailed || hasMore })
    }

    @Test
    fun aPastJobOpensOverItsListAndTheListShowsWhatWasReadThere() = test {
        val computers = FakeComputers()
        val sheets = LaunchedSheets({ computers }, backgroundScope) { 0L }
        sheets.openPast(listOf(PastJobs(HOST, 1)))
        val past = checkNotNull(sheets.past.value)
        computers.past.last().give(externalJob("a", unread = 1))
        sheets.openPastJob(past.state.value.jobs.single())
        computers.jobs.last().answer.complete(CoreValueResult.Success(jobDetail(completed = listOf("d1"), unread = listOf("d1"))))
        checkNotNull(sheets.job.value).markAllRead()
        sheets.closeJob()
        assertEquals("Back to the same list", past, sheets.past.value)
        assertEquals(listOf(0L), past.state.value.jobs.map { it.job.counts.unread })
        computers.externalJobs.value = ExternalJobLists(active = listOf(externalJob("a")))
        assertEquals("A job that runs again is in the list of threads", emptyList<String>(), past.titles())
        sheets.closePast()
        assertEquals(null, sheets.past.value)
        assertEquals(null, sheets.job.value)
    }
}
