package si.goat.mobile.features.threads.launched

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.CallSplit
import androidx.compose.material.icons.automirrored.outlined.MergeType
import androidx.compose.material.icons.rounded.Block
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.RichContentWebLinks
import si.goat.mobile.core.ffi.RustJobPullRequest
import si.goat.mobile.core.ffi.RustJobStatus
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.components.GoatChip
import si.goat.mobile.designsystem.components.GoatInboxActionCard
import si.goat.mobile.designsystem.components.GoatInboxError
import si.goat.mobile.designsystem.components.GoatListSectionHeader
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.iconMuted
import si.goat.mobile.features.bots.LocalMarkdownClient
import si.goat.mobile.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxRequestBody
import si.goat.mobile.features.inbox.LocalInboxBiometricAuthorizer
import si.goat.mobile.features.inbox.inboxLiveQueueItems
import si.goat.mobile.features.inbox.inboxSideChatOpener
import si.goat.mobile.features.threads.list.ThreadsScreenRowScope
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.LocalGoatNavigator

/** Keeps drafts and answers on their way while the sheet closes. */
private class JobRequests(client: InboxQueueClient, authorizer: InboxBiometricAuthorizer) : ViewModel() {
    val actions = InboxQueueViewModel(client, viewModelScope, biometricAuthorizer = authorizer)
}

/** The request of [thread] in the Inbox, which is where the phone answers it. */
internal fun requestOf(thread: LaunchedThread, items: List<InboxQueueItem>): InboxQueueItem? {
    val scoped = HostScopedThreadId.parse(thread.thread.id, thread.thread.environmentId)
    return items.firstOrNull { it.environmentId == scoped.environmentId && HostScopedThreadId.parse(it.threadId, scoped.environmentId).threadId == scoped.threadId }
}

/** One external job. A section without content is not drawn. */
@Composable
internal fun ColumnScope.JobSheetContent(
    state: JobSheetState, coreClient: GoatCoreClient, onLoadMore: () -> Unit, onRetry: () -> Unit, onMarkAllRead: () -> Unit, onClose: () -> Unit,
    rows: ThreadsScreenRowScope,
) = OnSheet {
    val colors = GoatTheme.colors
    val copy = appCopy()
    val list = rememberLazyListState()
    val hostCount = rows.state.fleetMachines.size
    Column(Modifier.fillMaxWidth().fillMaxHeight(LAUNCHED_SHEET_HEIGHT)) {
        GoatSheetHeader(state.job.title, onClose = onClose, closeContentDescription = stringResource(R.string.action_close)) {
            if (state.hasUnread) MarkAllReadButton(onMarkAllRead)
        }
        Text(
            listOf(state.job.clientLabel, stringResource(state.job.status.label())).filter { it.isNotBlank() }.joinToString(" · "),
            Modifier.padding(start = 16.dp, end = 16.dp, bottom = 8.dp), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted,
        )
        state.readFailure?.let { GoatInboxError(copy.message(it), Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) }
        LoadNearTheEnd(list, state.hasMore && !state.isLoading && !state.loadFailed, state.completed.size, onLoadMore)
        LazyColumn(Modifier.fillMaxSize(), list) {
            if (state.pullRequests.isNotEmpty() || state.artifacts.isNotEmpty()) item(key = "chips") { JobChips(state) }
            if (state.needsYou.isNotEmpty()) {
                item(key = "needs-you") { GoatListSectionHeader(stringResource(R.string.launched_status_needs_you)) }
                items(state.needsYou, key = { "asks:" + it.thread.id }) { JobRequest(it, coreClient, hostCount, rows) }
            }
            threads(state.running, "running", R.string.launched_filter_running, hostCount, rows)
            if (state.activeTruncated) item(key = "more-active") {
                Text(stringResource(R.string.launched_more_active), Modifier.padding(horizontal = 20.dp, vertical = 8.dp), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            threads(state.completed, "completed", R.string.launched_completed, hostCount, rows)
            item(key = "footer") { SheetFooter(state.isLoading, state.loadFailed, onRetry) }
        }
    }
}

private fun LazyListScope.threads(threads: List<LaunchedThread>, section: String, title: Int, hostCount: Int, rows: ThreadsScreenRowScope) {
    if (threads.isEmpty()) return
    item(key = "section:$section") { GoatListSectionHeader(stringResource(title)) }
    items(threads, key = { "thread:$section:${it.thread.id}" }) { SheetThreadRow(it.sheetRow(hostCount), rows) }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun JobChips(state: JobSheetState) {
    val links = LocalUriHandler.current
    val context = LocalContext.current
    val navigator = LocalGoatNavigator.current
    FlowRow(Modifier.fillMaxWidth().padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        state.pullRequests.forEach { pr ->
            val (icon, word) = pr.look()
            val spoken = stringResource(R.string.thread_pr_single, pr.number, stringResource(word)) + ", " + pr.title
            GoatChip(
                "#" + pr.number, Modifier.semantics { contentDescription = spoken },
                leading = { Icon(icon, null, Modifier.size(14.dp), tint = GoatTheme.colors.iconMuted) }, onClick = { RichContentWebLinks.openBrowserOrSay(context, links, pr.url) },
            )
        }
        state.artifacts.forEach { artifact ->
            val route = GoatRoute.ArtifactViewer(
                GoatRouteParams(mapOf("environmentId" to state.ref.environmentId, "artifactId" to artifact.artifactId, "title" to artifact.title)),
            )
            GoatChip(artifact.title, onClick = if (navigator.canDraw(route)) ({ navigator.navigate(route) }) else null)
        }
    }
}

/** What a thread asks, answered with the card of the Inbox. Until the Inbox has the request, its thread is one tap away. */
@Composable
private fun JobRequest(thread: LaunchedThread, coreClient: GoatCoreClient, hostCount: Int, rows: ThreadsScreenRowScope) {
    val inbox = coreClient as? InboxQueueClient
    val open = { rows.onOpenThreadByRef(thread.thread.environmentId, thread.thread.id) }
    if (inbox == null) return SheetThreadRow(thread.sheetRow(hostCount), rows)
    val authorizer = LocalInboxBiometricAuthorizer.current
    val factory = remember(inbox, authorizer) {
        object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T = JobRequests(inbox, authorizer) as T
        }
    }
    val actions = viewModel<JobRequests>(key = "job-requests", factory = factory).actions
    val queue by inbox.inboxQueue.collectAsStateWithLifecycle()
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val answered by actions.actions.collectAsStateWithLifecycle()
    val item = remember(queue, workspace.hosts, thread.thread.id) { requestOf(thread, inboxLiveQueueItems(queue.items, workspace.hosts)) }
        ?: return SheetThreadRow(thread.sheetRow(hostCount), rows)
    Box(Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
        GoatInboxActionCard {
            Box(Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.Button, onClick = open), contentAlignment = Alignment.CenterStart) {
                Text(thread.thread.title, style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)
            }
            CompositionLocalProvider(LocalMarkdownClient provides coreClient) {
                InboxRequestBody(
                    item, true, actions, answered, onApprove = { actions.approve(item, it, grouped = false) }, onOpenThread = null,
                    onOpenSideChat = LocalGoatNavigator.current.inboxSideChatOpener(),
                )
            }
        }
    }
}

private fun RustJobStatus.label(): Int = when (this) {
    RustJobStatus.NEEDS_YOU -> R.string.launched_status_needs_you
    RustJobStatus.RUNNING -> R.string.launched_filter_running
    RustJobStatus.FAILED -> R.string.launched_status_failed
    RustJobStatus.DONE -> R.string.launched_status_done
}

/** The shape alone tells the states apart. */
private fun RustJobPullRequest.look(): Pair<ImageVector, Int> = when {
    state.equals("merged", ignoreCase = true) -> Icons.AutoMirrored.Outlined.MergeType to R.string.thread_pr_merged
    state.equals("closed", ignoreCase = true) -> Icons.Rounded.Block to R.string.thread_pr_closed
    isDraft -> Icons.Rounded.Edit to R.string.thread_pr_draft
    state.equals("open", ignoreCase = true) -> Icons.AutoMirrored.Outlined.CallSplit to R.string.thread_pr_open
    else -> Icons.AutoMirrored.Outlined.CallSplit to R.string.thread_pr_pending
}
