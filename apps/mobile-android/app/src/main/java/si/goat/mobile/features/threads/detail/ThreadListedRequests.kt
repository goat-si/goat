package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.components.GoatInboxActionPill
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot

/**
 * Reads the secrets and handoffs of a thread that the Inbox lists only as a summary, for as long as the thread is open. The Inbox does the same
 * for an open card. Without it the thread knows neither the id of the request nor what it asks for.
 */
internal class ThreadListedRequests(threadId: String, private val client: InboxQueueClient?, queue: StateFlow<InboxQueueSnapshot>, scope: CoroutineScope) {
    init {
        val thread = HostScopedThreadId.parse(threadId)
        if (client != null) {
            val opened = HashSet<String>()
            scope.launch {
                queue.collect { snapshot ->
                    val requests = snapshot.items.filter { it.kind in READ_KINDS && ThreadRequestWireParser.matchesThread(it, thread.threadId, thread.environmentId) }
                    val listed = requests.mapTo(HashSet()) { it.id }
                    for (gone in opened - listed) {
                        opened -= gone
                        client.closeInboxRequest(gone)
                    }
                    // A card this phone answered before stays as it was when it closed, so every one is followed again on the first look.
                    for (request in requests) if (opened.add(request.id) || request.requestState == InboxPhase.NEEDS_LOADING) client.openInboxRequest(request.id)
                }
            }.invokeOnCompletion { opened.forEach(client::closeInboxRequest) }
        }
    }

    fun retry(item: InboxQueueItem) {
        client?.retryInboxRequest(item.id)
    }

    private companion object {
        val READ_KINDS = setOf(InboxQueueKind.SECRET, InboxQueueKind.HANDOFF)
    }
}

/** The request behind this summary was answered or closed, and the list of the hub still shows it. */
internal fun InboxQueueItem.isClosedSummary(): Boolean = requestId.isNullOrBlank() && requestState in setOf(InboxPhase.RESOLVED, InboxPhase.STALE)

/** A request whose thread was not read yet: what it is about, what it waits for, and nothing that could be answered. */
@Composable
internal fun ThreadRequestSummaryCard(item: InboxQueueItem, onRetry: () -> Unit) {
    val colors = GoatTheme.colors
    val machine = item.machineLabel.ifBlank { item.machineId }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(item.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        Text(
            when (item.requestState) {
                InboxPhase.UNREACHABLE -> stringResource(R.string.b26_inbox_failed, machine)
                InboxPhase.OWNER_ONLY -> stringResource(R.string.b26_inbox_owner_only, machine)
                else -> stringResource(R.string.b26_inbox_loading, machine)
            },
            Modifier.semantics { liveRegion = LiveRegionMode.Polite }, style = PendingNoteStyle, color = colors.foregroundMuted,
        )
        if (item.requestState == InboxPhase.UNREACHABLE) GoatInboxActionPill(stringResource(R.string.action_retry), primary = true, enabled = true, onClick = onRetry)
    }
}
