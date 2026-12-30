package si.goat.mobile.features.threads.launched

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.designsystem.components.GoatListSectionHeader
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult

data class PastJobsState(
    /** Computer after computer, and the newest job of each first. */
    val jobs: List<ExternalJobItem> = emptyList(),
    val hasMore: Boolean = true,
    val isLoading: Boolean = false,
    val loadFailed: Boolean = false,
)

/** The jobs that ended, while their sheet is open. */
internal class PastJobsModel(private val computers: List<PastJobs>, private val client: LaunchedThreadsClient, private val scope: CoroutineScope) {
    private class Source(val environmentId: String) { var before: String? = null }

    /** Computers with more jobs. The first one is asked next. */
    private val left = ArrayDeque(computers.map { Source(it.environmentId) })
    private val found = LinkedHashMap<ExternalJobRef, ExternalJobItem>()
    private var isLoading = false
    private var loadFailed = false
    private val _state = MutableStateFlow(PastJobsState())
    val state: StateFlow<PastJobsState> = _state
    private val changes: Job

    init {
        loadMore()
        // A job that runs again is in the thread list.
        changes = scope.launch { client.externalJobs.collect { publish() } }
    }

    /** The next page, or the same one again after a failure. */
    fun loadMore() {
        if (!isLoading) load(untried = left.size)
    }

    private fun load(untried: Int) {
        val source = left.firstOrNull() ?: return
        isLoading = true
        loadFailed = false
        publish()
        scope.launch {
            val page = (client.loadPastJobs(source.environmentId, source.before) as? CoreValueResult.Success)?.value
            isLoading = false
            // Closed while this was on its way.
            if (left.firstOrNull() !== source) return@launch
            if (page == null) {
                // A computer that does not answer must not hide the jobs of the others.
                left.addLast(left.removeFirst())
                if (untried > 1) return@launch load(untried - 1)
                loadFailed = true
            } else {
                page.jobs.forEach { found.putIfAbsent(it.ref, it) }
                source.before = page.nextCursor
                if (page.nextCursor == null) left.removeFirst()
            }
            publish()
        }
    }

    private fun publish() {
        val runsAgain = client.externalJobs.value.active.mapTo(HashSet()) { it.ref }
        val byComputer = found.values.filter { it.ref !in runsAgain }.groupBy { it.environmentId }
        _state.value = PastJobsState(computers.flatMap { byComputer[it.environmentId].orEmpty() }, left.isNotEmpty(), isLoading, loadFailed)
    }

    /** [job] as its own sheet showed it last. */
    fun show(job: ExternalJobItem) {
        if (found.replace(job.ref, job) != null) publish()
    }

    fun close() {
        changes.cancel()
        left.clear()
        found.clear()
    }
}

/** The jobs that ended. The place in the list is kept in [list] while a job of it is open. */
@Composable
internal fun ColumnScope.PastJobsSheetContent(
    state: PastJobsState, list: LazyListState, computerName: (environmentId: String) -> String?, onLoadMore: () -> Unit, onOpen: (ExternalJobItem) -> Unit, onClose: () -> Unit,
) = OnSheet {
    Column(Modifier.fillMaxWidth().fillMaxHeight(LAUNCHED_SHEET_HEIGHT)) {
        GoatSheetHeader(stringResource(R.string.launched_past_title), onClose = onClose, closeContentDescription = stringResource(R.string.action_close))
        LoadNearTheEnd(list, state.hasMore && !state.isLoading && !state.loadFailed, state.jobs.size, onLoadMore)
        if (state.jobs.isEmpty() && !state.hasMore) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text(stringResource(R.string.launched_past_empty), style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foregroundMuted)
            }
            return@Column
        }
        val byComputer = state.jobs.groupBy { it.environmentId }
        LazyColumn(Modifier.fillMaxSize(), list) {
            for ((environmentId, jobs) in byComputer) {
                if (byComputer.size > 1) item(key = "computer:$environmentId") { GoatListSectionHeader(computerName(environmentId) ?: environmentId) }
                items(jobs, key = { "job:${it.environmentId}:${it.job.jobId}" }) { item ->
                    JobListRow(item.job, DirectThreadGroupsUniFfi.groupSummary(true, item.job.counts), { onOpen(item) })
                }
            }
            item(key = "footer") {
                SheetFooter(state.isLoading, state.loadFailed, onLoadMore, loading = R.string.launched_jobs_loading, failed = R.string.launched_jobs_load_failed)
            }
        }
    }
}
