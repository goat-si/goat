package si.goat.mobile.features.threads.launched

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.RustExternalJob
import si.goat.mobile.core.ffi.RustGroupFilter
import si.goat.mobile.core.ffi.RustJobArtifact
import si.goat.mobile.core.ffi.RustJobPullRequest
import si.goat.mobile.core.ffi.RustSheetLoad
import si.goat.mobile.core.ffi.ThreadGroupsFfi
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.list.LaunchedGroup

/** The sheet over the thread list: the threads of a coordinator, or an external job. One is open at a time. */
internal class LaunchedSheets(private val client: () -> LaunchedThreadsClient?, private val scope: CoroutineScope, private val clockMs: () -> Long) {
    private var listed = ListedThreads(emptyMap(), emptyMap(), emptyMap(), 0)

    /** Coordinators that were open below this one. A thread of a sheet can have started threads itself. */
    private val below = ArrayDeque<LaunchedGroup>()
    private val _threads = MutableStateFlow<ThreadSheetModel?>(null)
    val threads: StateFlow<ThreadSheetModel?> = _threads
    private val _job = MutableStateFlow<JobSheetModel?>(null)
    val job: StateFlow<JobSheetModel?> = _job

    /** Every projection of the list. A sheet from before the computers were reachable goes on with them. */
    @Synchronized
    fun onList(now: ListedThreads) {
        listed = now
        val open = _threads.value ?: return
        val state = open.state.value
        val group = now.groups[state.coordinatorId]
        if (open.client === client() || group == null) open.show(now) else show(group, state.filter)
    }

    @Synchronized
    fun openThreads(coordinatorId: String) {
        val group = listed.groups[coordinatorId] ?: return
        below.clear()
        show(group)
    }

    /** Opens the threads that a thread of the open sheet started. */
    @Synchronized
    fun openInside(row: ThreadSheetRow) {
        val open = _threads.value ?: return
        listed.groups[open.state.value.coordinatorId]?.let(below::addLast)
        show(listed.groups[row.entry.thread.id] ?: LaunchedGroup(row.entry.thread, row.entry.thread.ownCounts(), emptyList()))
    }

    private fun show(group: LaunchedGroup, filter: RustGroupFilter? = null) {
        val client = client() ?: return
        closeJob()
        _threads.value?.close()
        _threads.value = ThreadSheetModel(group, listed, client, scope, clockMs, filter)
    }

    /** Back to the coordinator below, or to the list. */
    @Synchronized
    fun closeThreads() {
        val previous = below.removeLastOrNull()
        if (previous != null) return show(listed.groups[previous.coordinator.id] ?: previous)
        _threads.value?.close()
        _threads.value = null
    }

    @Synchronized
    fun openJob(item: ExternalJobItem) {
        val client = client() ?: return
        closeAll()
        _job.value = JobSheetModel(item, client, scope)
    }

    @Synchronized
    fun closeJob() {
        _job.value?.close()
        _job.value = null
    }

    @Synchronized
    fun closeAll() {
        below.clear()
        closeThreads()
        closeJob()
    }
}

data class JobSheetState(
    val ref: ExternalJobRef,
    val job: RustExternalJob,
    val needsYou: List<LaunchedThread> = emptyList(),
    val running: List<LaunchedThread> = emptyList(),
    /** The job has more active threads than these. */
    val activeTruncated: Boolean = false,
    val completed: List<LaunchedThread> = emptyList(),
    val pullRequests: List<RustJobPullRequest> = emptyList(),
    val artifacts: List<RustJobArtifact> = emptyList(),
    val hasMore: Boolean = false,
    val isLoading: Boolean = false,
    val loadFailed: Boolean = false,
)

/** One external job while its sheet is open. The shared core keeps its threads and pages. This asks the computer and reads the cards. */
internal class JobSheetModel(
    item: ExternalJobItem,
    private val client: LaunchedThreadsClient,
    private val scope: CoroutineScope,
    private val rules: ThreadGroupsFfi = DirectThreadGroupsUniFfi,
) {
    private val ref = item.ref
    private val sheet = rules.jobSheet(ref.jobId)
    private val _state = MutableStateFlow(JobSheetState(ref, item.job))
    val state: StateFlow<JobSheetState> = _state
    private var wasMore = false
    private val changes: Job = scope.launch { client.changedJobs.collect { if (it == ref) refresh() } }

    init { refresh() }

    fun refresh() = load(isMore = false) { sheet.beginRefresh() }
    fun loadMore() = load(isMore = true) { sheet.beginMore() }

    /** Asks again for what failed: the next page, or the whole sheet. */
    fun retry() = if (wasMore) loadMore() else refresh()

    private fun load(isMore: Boolean, begin: () -> RustSheetLoad?) {
        val load = begin() ?: return
        wasMore = isMore
        publish()
        scope.launch {
            when (val answer = client.loadExternalJob(ref.environmentId, rules.jobDetailParamsJson(ref.jobId, load.cursor))) {
                is CoreValueResult.Failure -> sheet.failLoad(load.token)
                is CoreValueResult.Success -> sheet.finishLoadJson(load.token, answer.value)
            }
            publish()
            // The job changed while this was on its way.
            if (sheet.view().wantsRefresh) refresh()
        }
    }

    private fun publish() {
        val view = sheet.view()
        fun read(cards: List<String>) = client.launchedThreads(ref.environmentId, cards)
        _state.value = JobSheetState(
            ref, view.job ?: _state.value.job, read(view.needsYou), read(view.running), view.activeTruncated, read(view.completed),
            view.pullRequests, view.artifacts, view.hasMore, view.isLoading, view.loadFailed,
        )
    }

    fun close() {
        changes.cancel()
        sheet.close()
    }
}
