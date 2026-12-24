package si.goat.mobile.features.threads.launched

import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.RustExternalJob
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.core.ffi.RustJobThreadPlace
import si.goat.mobile.core.ffi.RustSheetThread
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.list.ThreadListV2LaunchChildState
import si.goat.mobile.features.threads.list.childState
import si.goat.mobile.features.threads.list.isThreadUnread
import si.goat.mobile.features.threads.list.isThreadWoke

/** An active job of an external client, with the computer that runs it. */
data class ExternalJobItem(val environmentId: String, val job: RustExternalJob) {
    val ref: ExternalJobRef get() = ExternalJobRef(environmentId, job.jobId)
}

data class ExternalJobRef(val environmentId: String, val jobId: String)

/** The ended jobs that a computer counts. */
data class PastJobs(val environmentId: String, val count: Long)

data class PastJobsPage(val jobs: List<ExternalJobItem>, val nextCursor: String?)

/** The jobs of all computers at one moment. Every change makes a new one, also when only [placeOf] answers differently now. */
class ExternalJobLists(
    /** In shown order, computer after computer. */
    val active: List<ExternalJobItem> = emptyList(),
    /** Only computers that have any. */
    val past: List<PastJobs> = emptyList(),
    /** Where a thread of a job belongs. A quiet thread neither runs nor needs the person. */
    val placeOf: (job: ExternalJobRef, isQuiet: Boolean, isPinned: Boolean) -> RustJobThreadPlace = { _, _, _ -> RustJobThreadPlace.OWN_ROW },
)

/** One list of a coordinator's threads that a host serves by page. A coordinator has one for each machine its threads run on. */
data class LaunchedGroupSource(
    /** The paired host that is asked. */
    val environmentId: String,
    /** The linked machine the threads run on. Null for the host itself. */
    val nodeId: String?,
    /** Set for a host that counts its groups. */
    val groupKey: String?,
    val parentThreadId: String,
    /** How many threads this list has, or holds back on an older host. */
    val count: Int,
)

/** A thread in a sheet, as its card describes it. */
data class LaunchedThread(val thread: ThreadSummary, val metadata: ThreadListItemMetadata?, val sequence: Long) {
    val isUnread: Boolean get() = isThreadUnread(thread, metadata) || isThreadWoke(metadata)

    /** This thread as read when the person saw it up to [sequence]. Newer news stays unread. */
    fun readUpTo(sequence: Long?): LaunchedThread = if (sequence == null || this.sequence > sequence) this else copy(
        thread = thread.copy(unreadCount = 0), metadata = metadata?.copy(hasUnseenCompletion = false, wokeAtEpochMs = null), sequence = maxOf(sequence, this.sequence),
    )

    fun forSheet(): RustSheetThread {
        val state = childState(thread, metadata)
        return RustSheetThread(
            machineId = thread.environmentId, threadId = thread.id, running = state == ThreadListV2LaunchChildState.WORKING,
            needsYou = state == ThreadListV2LaunchChildState.ATTENTION, unread = isUnread, archived = thread.isArchived,
            updatedAtMs = thread.updatedEpochMs, cardSeq = sequence,
        )
    }
}

data class LaunchedGroupPage(val threads: List<LaunchedThread>, val nextCursor: String?, val remaining: Int)

/** What the person marks as read: single threads, and the coordinators on screen with the threads known of each. */
data class ThreadReadPlan(val threadIds: List<String>, val groups: Map<String, List<String>> = emptyMap())

/** One read that is ready to send. What it covers was noted at the tap, so later news stays unread. */
class ThreadReadRequest(
    val threadIds: List<String>,
    /** The coordinator whose whole group this reads. */
    val groupOwnerId: String? = null,
    val send: suspend (visitedAtEpochMs: Long) -> CoreActionResult,
)

/** What the thread sheet, the job sheet and the rows that open them need from the paired computers. */
interface LaunchedThreadsClient {
    /** The hosts' own counts by coordinator. A host that does not count its groups is missing here. */
    val groupCounts: StateFlow<Map<String, RustGroupCounts>>

    val externalJobs: StateFlow<ExternalJobLists>

    /** Jobs whose open sheet is out of date. */
    val changedJobs: SharedFlow<ExternalJobRef>

    /** The threads that a screen shows now, by id. */
    val threadsOnScreen: StateFlow<Set<String>>

    /** Empty when the host sent every thread already. */
    fun groupSources(coordinatorId: String): List<LaunchedGroupSource>
    suspend fun loadGroupPage(source: LaunchedGroupSource, before: String?): CoreValueResult<LaunchedGroupPage>

    /** `externalJobDetail` of the answer. */
    suspend fun loadExternalJob(environmentId: String, paramsJson: String): CoreValueResult<String>

    suspend fun loadPastJobs(environmentId: String, before: String?): CoreValueResult<PastJobsPage>

    /** Reads all threads of a job with one request. */
    suspend fun markJobRead(job: ExternalJobRef): CoreActionResult

    /** Reads cards that came with a job. They do not enter the thread list. */
    fun launchedThreads(environmentId: String, cards: List<String>): List<LaunchedThread>

    /** The newest sequence the host sent for this thread. Null when it is not known. */
    fun sequenceOf(threadId: String): Long?
    fun noteReads(plan: ThreadReadPlan): List<ThreadReadRequest>
}

/** Stands in while no computer can be asked, as on the saved first screen: the sheet shows the threads the list holds. */
internal class ThreadsOnThisPhone(private val list: ThreadsListClient) : LaunchedThreadsClient {
    override val groupCounts: StateFlow<Map<String, RustGroupCounts>> = MutableStateFlow(emptyMap())
    override val externalJobs: StateFlow<ExternalJobLists> = MutableStateFlow(ExternalJobLists())
    override val threadsOnScreen: StateFlow<Set<String>> = MutableStateFlow(emptySet())
    override val changedJobs: SharedFlow<ExternalJobRef> = MutableSharedFlow()
    override fun groupSources(coordinatorId: String): List<LaunchedGroupSource> = emptyList()
    override suspend fun loadGroupPage(source: LaunchedGroupSource, before: String?): CoreValueResult<LaunchedGroupPage> = unavailable()
    override suspend fun loadExternalJob(environmentId: String, paramsJson: String): CoreValueResult<String> = unavailable()
    override suspend fun loadPastJobs(environmentId: String, before: String?): CoreValueResult<PastJobsPage> = unavailable()
    override suspend fun markJobRead(job: ExternalJobRef): CoreActionResult = CoreActionResult.Unavailable(NOT_CONNECTED)
    override fun launchedThreads(environmentId: String, cards: List<String>): List<LaunchedThread> = emptyList()
    override fun sequenceOf(threadId: String): Long? = null
    override fun noteReads(plan: ThreadReadPlan): List<ThreadReadRequest> =
        if (plan.threadIds.isEmpty()) emptyList() else listOf(ThreadReadRequest(plan.threadIds) { at -> list.markThreadsRead(plan.threadIds, at) })

    private fun unavailable() = CoreValueResult.Failure(NOT_CONNECTED, isUnavailable = true)

    private companion object { const val NOT_CONNECTED = "No computer is connected." }
}
