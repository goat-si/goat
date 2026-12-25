package si.goat.mobile.features.threads.launched

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.core.ffi.RustGroupFilter
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatInboxError
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.list.ThreadsScreenRowScope

/** The sheet that is open over the thread list, if any. */
@Composable
internal fun LaunchedSheetsHost(sheets: LaunchedSheets, coreClient: GoatCoreClient, rows: ThreadsScreenRowScope) {
    val threads by sheets.threads.collectAsStateWithLifecycle()
    val job by sheets.job.collectAsStateWithLifecycle()
    val past by sheets.past.collectAsStateWithLifecycle()
    // A thread that opens takes the place of the sheet.
    val inSheet = rows.opening { environmentId, threadId ->
        sheets.closeAll()
        rows.onOpenThreadByRef(environmentId, threadId)
    }
    threads?.let { model ->
        val state by model.state.collectAsStateWithLifecycle()
        TallSheet(model, sheets::closeThreads) {
            ThreadSheetContent(state, model::select, model::loadMore, model::markAllRead, sheets::openInside, sheets::closeThreads, inSheet)
        }
    }
    job?.let { model ->
        val state by model.state.collectAsStateWithLifecycle()
        TallSheet(model, sheets::closeJob) {
            JobSheetContent(state, coreClient, model::loadMore, model::retry, model::markAllRead, sheets::closeJob, inSheet)
        }
    }
    val pastList = remember(past) { LazyListState() }
    past?.takeIf { job == null }?.let { model ->
        val state by model.state.collectAsStateWithLifecycle()
        TallSheet(model, sheets::closePast) {
            PastJobsSheetContent(
                state, pastList, { id -> rows.state.fleetMachines.firstOrNull { it.id == id }?.label }, model::loadMore, sheets::openPastJob, sheets::closePast,
            )
        }
    }
}

/** Each [content] gets a sheet of its own. One that was swiped away stays hidden, also for what comes back after it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun TallSheet(content: Any, onClose: () -> Unit, show: @Composable ColumnScope.() -> Unit) = key(content) {
    GoatModalSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), content = show)
}

/** Running, Unread and All threads of one coordinator. The size stays the same for every filter and number of threads. */
@Composable
internal fun ColumnScope.ThreadSheetContent(
    state: ThreadSheetState,
    onSelect: (RustGroupFilter) -> Unit,
    onLoadMore: () -> Unit,
    onMarkAllRead: () -> Unit,
    onOpenInside: (ThreadSheetRow) -> Unit,
    onClose: () -> Unit,
    rows: ThreadsScreenRowScope,
) = OnSheet {
    val copy = appCopy()
    Column(Modifier.fillMaxWidth().fillMaxHeight(LAUNCHED_SHEET_HEIGHT)) {
        GoatSheetHeader(state.title, onClose = onClose, closeContentDescription = stringResource(R.string.action_close)) {
            if (state.hasUnread) MarkAllReadButton(onMarkAllRead)
        }
        GroupSummaryText(state.parts, Modifier.padding(horizontal = 16.dp))
        val filters = RustGroupFilter.entries
        GoatSegmentedControl(
            options = filters.map { stringResource(it.label()) }, selectedIndex = filters.indexOf(state.filter), onSelect = { onSelect(filters[it]) },
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
        )
        state.readFailure?.let { GoatInboxError(copy.message(it), Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) }
        key(state.coordinatorId, state.filter) { ThreadSheetList(state, onLoadMore, onOpenInside, rows) }
    }
}

@Composable
private fun ThreadSheetList(state: ThreadSheetState, onLoadMore: () -> Unit, onOpenInside: (ThreadSheetRow) -> Unit, rows: ThreadsScreenRowScope) {
    val list = rememberLazyListState()
    LoadNearTheEnd(list, state.hasMore && !state.isLoading && !state.loadFailed && state.filter == RustGroupFilter.ALL, state.rows.size, onLoadMore)
    if (state.rows.isEmpty() && !state.isLoading && !state.loadFailed) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Text(stringResource(state.filter.emptyText()), style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foregroundMuted)
        }
        return
    }
    LazyColumn(Modifier.fillMaxSize(), list) {
        items(state.rows, key = { it.entry.key }) { row ->
            Column {
                SheetThreadRow(row.entry, rows)
                if (row.groupParts.isNotEmpty()) LaunchedGroupLine(row.groupParts, { onOpenInside(row) })
            }
        }
        item(key = "footer") { SheetFooter(state.isLoading, state.loadFailed, onLoadMore) }
    }
}

private fun RustGroupFilter.label(): Int = when (this) {
    RustGroupFilter.RUNNING -> R.string.launched_filter_running
    RustGroupFilter.UNREAD -> R.string.launched_filter_unread
    RustGroupFilter.ALL -> R.string.launched_filter_all
}

private fun RustGroupFilter.emptyText(): Int = when (this) {
    RustGroupFilter.RUNNING -> R.string.launched_empty_running
    RustGroupFilter.UNREAD -> R.string.launched_empty_unread
    RustGroupFilter.ALL -> R.string.launched_empty_all
}
