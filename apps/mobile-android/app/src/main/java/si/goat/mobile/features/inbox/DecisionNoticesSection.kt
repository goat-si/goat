package si.goat.mobile.features.inbox

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.designsystem.components.GoatInboxActionCard
import si.goat.mobile.designsystem.components.GoatInboxActionPill
import si.goat.mobile.designsystem.components.GoatInboxError
import si.goat.mobile.designsystem.theme.GoatTheme

/** Older approvals listed by name. The count in the notice covers the rest. */
private const val MAX_OLDER_APPROVAL_ROWS = 3

/** Machines to update, threads whose requests failed, and approvals the inbox does not list (RN DecisionsRouteScreen.tsx:163-201). */
@Composable
internal fun DecisionNoticesSection(
    notices: DecisionNotices,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
    onOpenMachine: ((InboxQueueItem) -> Unit)?,
    onCheckMachine: (InboxQueueItem) -> Unit,
    onShowRequest: (InboxQueueItem) -> Unit,
    refresh: suspend () -> CoreActionResult,
) {
    val scope = rememberCoroutineScope()
    var refreshing by remember { mutableStateOf(false) }
    var refreshError by remember { mutableStateOf<String?>(null) }
    fun runRefresh() {
        if (refreshing) return
        refreshing = true
        scope.launch {
            try {
                refreshError = when (val result = refresh()) {
                    is CoreActionResult.Unavailable -> result.reason
                    is CoreActionResult.Rejected -> result.message
                    CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> null
                }
            } finally {
                refreshing = false
            }
        }
    }

    notices.outdated.forEach { item ->
        NoticeCard(item.threadTitle, stringResource(R.string.decisions_notice_update_machine, item.machineLabel)) {
            onOpenMachine?.let { open -> GoatInboxActionPill(stringResource(R.string.decisions_notice_machine_settings), true, true) { open(item) } }
            GoatInboxActionPill(stringResource(R.string.decisions_notice_check_again), false, !refreshing) {
                onCheckMachine(item)
                runRefresh()
            }
        }
    }
    if (notices.hasErrors) {
        GoatInboxError(stringResource(R.string.decisions_route_error))
        notices.unreadable.forEach { row ->
            NoticeCard(row.title, stringResource(R.string.decisions_notice_unreadable, row.machine)) {
                onOpenThread?.let { open -> GoatInboxActionPill(stringResource(R.string.decisions_route_thread), false, true) { open(row.environmentId, row.threadId) } }
            }
        }
        if (notices.unreadableMore > 0) MutedText(
            pluralStringResource(R.plurals.decisions_notice_unreadable_more, notices.unreadableMore, notices.unreadableMore),
        )
        GoatInboxActionPill(stringResource(R.string.decisions_notice_retry), false, !refreshing) { runRefresh() }
    }
    refreshError?.let { GoatInboxError(it) }
    // Loading again does not send an answer again, so these offer the request itself.
    notices.failedAnswers.forEach { (item, message) ->
        NoticeCard(item.threadTitle, message) {
            GoatInboxActionPill(stringResource(R.string.decisions_notice_show_request), false, true) { onShowRequest(item) }
        }
    }
    if (notices.olderApprovals.isNotEmpty()) {
        val count = notices.olderApprovals.size
        MutedText(pluralStringResource(R.plurals.decisions_notice_older_approvals, count, count))
        notices.olderApprovals.take(MAX_OLDER_APPROVAL_ROWS).forEach { row ->
            NoticeCard(row.title, row.machine) {
                onOpenThread?.let { open -> GoatInboxActionPill(stringResource(R.string.inbox_queue_open_thread), false, true) { open(row.environmentId, row.threadId) } }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun NoticeCard(title: String, detail: String, actions: @Composable () -> Unit) {
    GoatInboxActionCard {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(title, style = MaterialTheme.typography.titleSmall, color = GoatTheme.colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (detail.isNotBlank()) MutedText(detail)
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) { actions() }
    }
}

@Composable
private fun MutedText(text: String) {
    Text(text, style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foregroundMuted)
}
