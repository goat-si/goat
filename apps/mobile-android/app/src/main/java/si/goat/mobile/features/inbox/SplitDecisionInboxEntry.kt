package si.goat.mobile.features.inbox

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** HomeScreen.tsx:885,942,1010 and DecisionInboxRow.tsx:8-31. The clock opens history separately. */
@Composable
internal fun SplitDecisionInboxEntry(client: GoatCoreClient) {
    val queue = client as? InboxQueueClient ?: return
    val navigator = LocalGoatNavigator.current
    if (!navigator.canDraw(GoatRoute.Decisions)) return
    val snapshot by queue.inboxQueue.collectAsStateWithLifecycle()
    val workspace by client.workspace.collectAsStateWithLifecycle()
    // The count matches the Decisions page it opens, which leaves out hosts that are not connected.
    val dedupedItems = remember(snapshot.items, workspace.hosts) {
        InboxFleetFanInDedup.deduplicateQueueItems(inboxLiveQueueItems(snapshot.items, workspace.hosts))
    }
    val total = dedupedItems.size
    if (total == 0) return
    val waiting = dedupedItems.count { !it.routedToAgent }
    val label = when (waiting) {
        0 -> stringResource(R.string.inbox_queue_with_agents, total)
        1 -> stringResource(R.string.decisions_route_one_waiting)
        else -> stringResource(R.string.decisions_route_waiting, waiting)
    }
    Row(
        modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button) { navigator.navigate(GoatRoute.Decisions) }
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, modifier = Modifier.weight(1f), style = MaterialTheme.typography.titleSmall,
            color = GoatTheme.colors.foreground)
        Icon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, contentDescription = null, tint = GoatTheme.colors.foregroundMuted)
    }
}
