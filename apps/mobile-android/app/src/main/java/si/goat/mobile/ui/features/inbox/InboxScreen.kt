package si.goat.mobile.ui.features.inbox

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.InboxItem
import si.goat.mobile.core.InboxItemKind
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun InboxScreen(
    snapshot: WorkspaceSnapshot,
    coreClient: GoatCoreClient,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    var feedbackMessage by remember { mutableStateOf<String?>(null) }

    if (snapshot.inboxItems.isEmpty()) {
        InboxEmptyState(
            connectionState = snapshot.connectionState,
            onOpenPairing = onOpenPairing,
            modifier = modifier,
        )
        return
    }

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (feedbackMessage != null) {
            item(key = "inbox-feedback", contentType = "feedback-banner") {
                Surface(
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    color = colors.warningSurface,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.warningBorder),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = feedbackMessage.orEmpty(),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.warning,
                        modifier = Modifier.padding(14.dp),
                    )
                }
            }
        }

        items(
            items = snapshot.inboxItems,
            key = { item -> "inbox:${item.id}" },
            contentType = { item -> item.kind },
        ) { item ->
            InboxCard(
                item = item,
                onOpen = { onOpenThread(item.threadId) },
                onRespond = { approve ->
                    scope.launch {
                        when (val result = coreClient.respondToInboxItem(item.id, approve)) {
                            CoreActionResult.Accepted -> feedbackMessage = null
                            is CoreActionResult.Unavailable -> feedbackMessage = result.reason
                            is CoreActionResult.Rejected -> feedbackMessage = result.message
                        }
                    }
                },
            )
        }
    }
}

@Composable
private fun InboxCard(
    item: InboxItem,
    onOpen: () -> Unit,
    onRespond: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    val (badgeSurface, badgeText, badgeLabel) = when (item.kind) {
        InboxItemKind.APPROVAL -> Triple(colors.attentionSurface, colors.attention, "Approval")
        InboxItemKind.DECISION -> Triple(colors.attentionSurface, colors.attention, "Decision")
        InboxItemKind.FAILURE -> Triple(colors.dangerSurface, colors.danger, "Failed")
        InboxItemKind.MENTION -> Triple(colors.groupedCard, colors.foreground, "Update")
    }

    Surface(
        onClick = onOpen,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = badgeSurface,
                ) {
                    Text(
                        text = badgeLabel,
                        style = MaterialTheme.typography.labelSmall,
                        color = badgeText,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
                Text(
                    text = item.environmentName,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.weight(1f),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = item.createdRelativeLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                )
            }

            Text(
                text = item.title,
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
            Text(
                text = item.summary,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )

            if (item.requiresAction) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.padding(top = 4.dp),
                ) {
                    Button(
                        onClick = { onRespond(true) },
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Approve")
                    }
                    OutlinedButton(
                        onClick = { onRespond(false) },
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Decline", color = colors.foreground)
                    }
                }
            }
        }
    }
}

@Composable
private fun InboxEmptyState(
    connectionState: CoreConnectionState,
    onOpenPairing: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val isUnbound = connectionState is CoreConnectionState.Unbound

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(24.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Icon(
                    painter = painterResource(R.drawable.ic_goat_inbox),
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(28.dp),
                )
                Text(
                    text = if (isUnbound) "Inbox awaiting connection" else "All caught up",
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                )
                Text(
                    text = if (isUnbound) {
                        (connectionState as CoreConnectionState.Unbound).reason
                    } else {
                        "Approvals, decisions, and agent handoffs that need your input appear here."
                    },
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
                if (isUnbound) {
                    Button(
                        onClick = onOpenPairing,
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = stringResource(R.string.action_pair_machine))
                    }
                }
            }
        }
    }
}
