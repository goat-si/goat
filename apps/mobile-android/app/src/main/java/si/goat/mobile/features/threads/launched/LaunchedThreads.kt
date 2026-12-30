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
import si.goat.mobile.core.ffi.RustThreadGroup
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

/** Jobs of one computer that changed. [jobIds] is null when it can not say which, as after a new connection. */
data class ChangedJobs(val environmentId: String, val jobIds: Set<String>?) {
    operator fun contains(job: ExternalJobRef): Boolean = job.environmentId == environmentId && (jobIds == null || job.jobId in jobIds)
}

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
) {
    /** The same list when it only counts something else now. */
    fun isSameList(other: LaunchedGroupSource): Boolean = copy(count = other.count) == other

    /** No computer said yet what else there is. Loading it always fails. */
    val isUnknown: Boolean get() = environmentId.isEmpty()

    companion object { fun unknown(parentThreadId: String) = LaunchedGroupSource("", null, null, parentThreadId, 0) }
}

/** A thread in a sheet, as its card describes it. */
data class LaunchedThread(val thread: ThreadSummary, val metadata: ThreadListItemMetadata?, val sequence: Long) {
    val isUnread: Boolean get() = isThreadUnread(thread, metadata) || isThreadWoke(metadata)

    /** It neither runs nor needs the person, and there is nothing new in it. */
    val isQuiet: Boolean get() = !isUnread && childState(thread, metadata) == ThreadListV2LaunchChildState.FINISHED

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

/** One group of a coordinator, as the paired computer [environmentId] counted it. Its threads run on [machineId]. */
data class CountedGroup(val environmentId: String, val machineId: String, val group: RustThreadGroup)

/** The counts of a coordinator, with the groups they were added up from. Both are drawn together, so a read ends where the numbers did. */
data class CoordinatorCounts(val counts: RustGroupCounts, val groups: List<CountedGroup> = emptyList())

/** The groups on screen of one coordinator, and the threads known of it, each with the sequence on screen. */
data class GroupRead(val groups: List<CountedGroup>, val threads: Map<String, Long> = emptyMap())

/** What the person marks as read: single threads with the sequence on screen, or zero when it is not known, and groups by coordinator. */
data class ThreadReadPlan(val threads: Map<String, Long>, val groups: Map<String, GroupRead> = emptyMap())

/** One read that is ready to send. What it covers was noted at the tap, so later news stays unread. */
class ThreadReadRequest(
    val threadIds: List<String>,
    /** The coordinator whose whole group this reads. */
    val groupOwnerId: String? = null,
    /** Answers [CoreActionResult.Rejected] with their ids when only some of the threads failed. */
    val send: suspend (visitedAtEpochMs: Long) -> CoreActionResult,
) {
    /** The threads that [result] left unread. */
    fun failedIds(result: CoreActionResult): Collection<String> = when (result) {
        CoreActionResult.Accepted -> emptyList()
        is CoreActionResult.Rejected -> result.failedThreadIds ?: threadIds
        else -> threadIds
    }
}

/** What the thread sheet, the job sheet and the rows that open them need from the paired computers. */
interface LaunchedThreadsClient {
    /** The hosts' own counts by coordinator. A host that does not count its groups is missing here. */
    val groupCounts: StateFlow<Map<String, CoordinatorCounts>>

    /** Projects with unread threads as their computers count them, also threads this phone does not hold. Only of computers that can be asked. */
    val unreadProjects: StateFlow<List<CountedGroup>> get() = MutableStateFlow(emptyList())

    val externalJobs: StateFlow<ExternalJobLists>

    /** Jobs whose open sheet is out of date. */
    val changedJobs: SharedFlow<ChangedJobs>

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

    fun noteReads(plan: ThreadReadPlan): List<ThreadReadRequest>
}

/**
 * Stands in while no computer can be asked, as on the saved first screen. The sheet shows the threads the list holds, and loading the rest or
 * reading a whole group fails.
 */
internal class ThreadsOnThisPhone(private val list: ThreadsListClient) : LaunchedThreadsClient {
    override val groupCounts: StateFlow<Map<String, CoordinatorCounts>> = MutableStateFlow(emptyMap())
    override val externalJobs: StateFlow<ExternalJobLists> = MutableStateFlow(ExternalJobLists())
    override val threadsOnScreen: StateFlow<Set<String>> = MutableStateFlow(emptySet())
    override val changedJobs: SharedFlow<ChangedJobs> = MutableSharedFlow()
    override fun groupSources(coordinatorId: String) = listOf(LaunchedGroupSource.unknown(coordinatorId))
    override suspend fun loadGroupPage(source: LaunchedGroupSource, before: String?): CoreValueResult<LaunchedGroupPage> = unavailable()
    override suspend fun loadExternalJob(environmentId: String, paramsJson: String): CoreValueResult<String> = unavailable()
    override suspend fun loadPastJobs(environmentId: String, before: String?): CoreValueResult<PastJobsPage> = unavailable()
    override suspend fun markJobRead(job: ExternalJobRef): CoreActionResult = CoreActionResult.Unavailable(NOT_CONNECTED)
    override fun launchedThreads(environmentId: String, cards: List<String>): List<LaunchedThread> = emptyList()
    override fun noteReads(plan: ThreadReadPlan): List<ThreadReadRequest> =
        if (plan.groups.isNotEmpty()) {
            plan.groups.map { (owner, read) -> ThreadReadRequest(read.threads.keys.toList(), owner) { CoreActionResult.Unavailable(NOT_CONNECTED) } }
        } else {
            plan.threads.keys.toList().let { ids -> if (ids.isEmpty()) emptyList() else listOf(ThreadReadRequest(ids) { at -> list.markThreadsRead(ids, at) }) }
        }

    private fun unavailable() = CoreValueResult.Failure(NOT_CONNECTED, isUnavailable = true)

    private companion object { const val NOT_CONNECTED = "No computer is connected." }
}
