package si.goat.mobile.features.inbox

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.designsystem.components.GoatInboxActionPill
import si.goat.mobile.designsystem.theme.GoatTheme

/** Reads the request behind a summary for as long as its card is on screen. */
@Composable
internal fun InboxRequestEffect(item: InboxQueueItem, actions: InboxQueueViewModel) {
    DisposableEffect(item.id, actions) {
        actions.openRequest(item)
        onDispose { actions.closeRequest(item) }
    }
    // A card that was complete can come back as a summary while it is open.
    LaunchedEffect(item.id, item.requestState) { if (item.requestState == InboxPhase.NEEDS_LOADING) actions.openRequest(item) }
}

/** The card while its request is not on this phone: what it is about, what it waits for, and nothing that could be answered. */
@Composable
internal fun InboxRequestPlaceholder(item: InboxQueueItem, actions: InboxQueueViewModel) {
    val colors = GoatTheme.colors
    val machine = item.machineLabel.ifBlank { item.machineId }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(inboxItemTitle(item), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        Text(
            when (item.requestState) {
                InboxPhase.UNREACHABLE -> stringResource(R.string.b26_inbox_failed, machine)
                InboxPhase.STALE -> stringResource(R.string.b28_inbox_closed)
                InboxPhase.RESOLVED -> stringResource(R.string.inbox_queue_waiting_update)
                InboxPhase.OWNER_ONLY -> stringResource(R.string.b26_inbox_owner_only, machine)
                else -> stringResource(R.string.b26_inbox_loading, machine)
            },
            Modifier.semantics { liveRegion = LiveRegionMode.Polite }, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted,
        )
        if (item.requestState == InboxPhase.UNREACHABLE || item.requestState == InboxPhase.STALE) Row {
            GoatInboxActionPill(stringResource(R.string.action_retry), primary = true, enabled = true) { actions.retryRequest(item) }
        }
    }
}

/** Why a request that is here cannot be answered. */
@Composable
internal fun InboxNotResumable(item: InboxQueueItem) {
    if (item.isRequestLive()) return
    val ended = item.responseCapability == InboxResponseCapability.NOT_RESUMABLE
    Text(
        stringResource(if (ended) R.string.inbox_queue_not_resumable else R.string.b26_inbox_open_thread),
        style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted,
    )
}
