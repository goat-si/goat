package si.goat.mobile.core.rpc

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.REMOTE
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.launched.ExternalJobRef
import si.goat.mobile.features.threads.launched.PastJobs
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadsViewModel

/** The threads of external jobs, the jobs that ended and the read of a job, as a computer sends and gets them. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ExternalJobsWireTest {
    private val Beta26Computer.launched get() = checkNotNull(client.launchedThreads.value)
    private fun TestScope.computer() = Beta26Computer.start(this).apply { hostStatus { put("externalJobs", true) } }

    private fun job(id: String) = JSONObject().put("jobId", id).put("title", id).put("originClient", JSONObject().put("label", "Client").put("kind", "other"))
        .put("updatedAt", Beta26Computer.AT).put("totalThreads", 8).put("runningThreads", 2).put("needsYouThreads", 0).put("failedThreads", 0).put("unreadThreads", 0)

    private fun Beta26Computer.jobs(vararg ids: String, past: Int = 0) = emit(
        JSONObject().put("type", "external_jobs").put("subId", "external-jobs-1").put("active", JSONArray(ids.map(::job))).put("activeTotal", ids.size)
            .put("pastTotal", past).put("archivedTotal", 0).put("changedJobIds", JSONArray(ids.toList())),
    )

    private fun Beta26Computer.card(id: String, job: String?, node: String? = null) = emit(
        JSONObject().put("type", "card_changed").put("subId", "s").put(
            "card",
            JSONObject().put("id", id).put("title", id).put("status", "idle").put("settledOverride", "active").put("appliedSeq", 3).put("externalJobId", job ?: JSONObject.NULL)
                .apply { node?.let { put("machine", JSONObject().put("nodeId", it).put("name", "macmini")) } },
        ),
    )

    private fun TestScope.list(computer: Beta26Computer) = ThreadsViewModel(computer.client, backgroundScope).apply { screenShown() }
    private fun ThreadsViewModel.rows() = uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().map { it.thread.title }.sorted()

    @Test
    fun theJobOfAThreadIsLookedUpOnTheComputerThatSentTheCard() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer()
        val list = list(computer)
        backgroundScope.async { list.uiState.collect {} }
        computer.card("here", job = "a")
        computer.card("there", job = "a", node = REMOTE)
        computer.card("plain", job = null)
        runCurrent()
        val cards = computer.client.workspace.value.threads.associate { it.title to it.externalJob }
        assertEquals("Also when the card names another machine", ExternalJobRef(ENV, "a"), cards["there"])
        assertEquals(ExternalJobRef(ENV, "a") to null, cards["here"] to cards["plain"])
        assertEquals(listOf("here", "plain", "there"), list.rows())
        computer.jobs("a")
        runCurrent()
        assertEquals(listOf("plain"), list.rows())
        computer.jobs()
        runCurrent()
        assertEquals("The job ended", listOf("plain"), list.rows())
        computer.hostStatus { put("externalJobs", false) }
        runCurrent()
        assertEquals(listOf("here", "plain", "there"), list.rows())
    }

    @Test
    fun aThreadThatIsOpenKeepsItsRowWhenItsJobArrives() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer()
        val list = list(computer)
        backgroundScope.async { list.uiState.collect {} }
        computer.card("here", job = "a")
        computer.client.enterThread(ENV, "here", "screen")
        runCurrent()
        assertEquals(setOf("$ENV::here"), computer.launched.threadsOnScreen.value)
        computer.jobs("a")
        runCurrent()
        assertEquals(listOf("here"), list.rows())
        computer.client.leaveThread(ENV, "here", "screen")
        runCurrent()
        assertEquals(emptyList<String>(), list.rows())
    }

    @Test
    fun endedJobsComeInPagesFromTheComputerThatCountsThem() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer()
        computer.jobs("a")
        assertEquals(emptyList<PastJobs>(), computer.launched.externalJobs.value.past)
        computer.jobs("a", past = 4)
        assertEquals(listOf(PastJobs(ENV, 4)), computer.launched.externalJobs.value.past)
        computer.answers["external_job_list"] = {
            JSONObject().put("externalJobList", JSONObject().put("jobs", JSONArray().put(job("old"))).put("total", 4).put("nextCursor", "c1")).toString()
        }
        val page = async { computer.launched.loadPastJobs(ENV, null) }
        computer.pump()
        val found = (page.await() as CoreValueResult.Success).value
        assertEquals(listOf(ExternalJobRef(ENV, "old")) to "c1", found.jobs.map { it.ref } to found.nextCursor)
        computer.answers["external_job_list"] = { "{}" }
        val unreadable = async { computer.launched.loadPastJobs(ENV, "c1") }
        computer.pump()
        assertTrue(unreadable.await() is CoreValueResult.Failure)
        val sent = computer.sent("external_job_list")
        assertEquals(listOf("past", "past") to "c1", sent.map { it.getString("state") } to sent.last().getString("cursor"))
    }

    @Test
    fun aJobIsReadWithOneRequestAndEveryFailureIsReported() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer()
        fun read() = async { computer.launched.markJobRead(ExternalJobRef(ENV, "a")) }.also { computer.pump() }
        computer.answers["external_job_mark_read"] = { """{"externalJobAction":{"jobId":"a","affected":3}}""" }
        assertEquals(CoreActionResult.Accepted, read().await())
        assertEquals(listOf(mapOf("jobId" to "a")), computer.sent("external_job_mark_read").map { sent -> sent.keys().asSequence().associateWith(sent::get) })
        computer.answers["external_job_mark_read"] = {
            """{"externalJobAction":{"jobId":"a","affected":2,"failed":[{"threadId":"t","message":"macmini is offline."}]}}"""
        }
        assertEquals("A part that failed counts too", CoreActionResult.Rejected("macmini is offline."), read().await())
        computer.refuse("external_job_mark_read")
        assertTrue(read().await() !is CoreActionResult.Accepted)
    }
}
