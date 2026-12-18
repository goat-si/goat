package si.goat.mobile.ui.features.threads

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.PullRequestBadgeState
import si.goat.mobile.core.ThreadSummary
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun ThreadsScreen(
    snapshot: WorkspaceSnapshot,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    if (snapshot.threads.isEmpty()) {
        ThreadsEmptyState(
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
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        items(
            items = snapshot.threads,
            key = { thread -> "thread:${thread.id}" },
            contentType = { "thread-row" },
        ) { thread ->
            ThreadRowCard(
                thread = thread,
                onClick = { onOpenThread(thread.id) },
            )
        }
    }
}

@Composable
private fun ThreadRowCard(
    thread: ThreadSummary,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors

    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (thread.needsAttention || thread.isRunning) {
                    Box(
                        modifier = Modifier
                            .size(8.dp)
                            .clip(CircleShape)
                            .background(
                                if (thread.needsAttention) colors.attention else colors.statusOnline,
                            ),
                    )
                }
                Text(
                    text = thread.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = thread.updatedRelativeLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "${thread.projectName} · ${thread.environmentName}",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )

                val prState = thread.pullRequestState
                val prNumber = thread.pullRequestNumber
                if (prState != null && prNumber != null) {
                    PullRequestStateBadge(state = prState, number = prNumber)
                }

                if (thread.unreadCount > 0) {
                    Surface(
                        shape = RoundedCornerShape(10.dp),
                        color = colors.groupedCard,
                    ) {
                        Text(
                            text = thread.unreadCount.toString(),
                            style = GoatTokens.TabularNumericStyle,
                            color = colors.foreground,
                            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun PullRequestStateBadge(
    state: PullRequestBadgeState,
    number: Int,
) {
    val colors = GoatTheme.colors
    val (bg, fg) = when (state) {
        PullRequestBadgeState.OPEN -> colors.prOpenSurface to colors.prOpen
        PullRequestBadgeState.MERGED -> colors.prMergedSurface to colors.prMerged
        PullRequestBadgeState.CLOSED -> colors.prClosedSurface to colors.prClosed
    }
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = bg,
    ) {
        Text(
            text = "#$number",
            style = GoatTokens.TabularNumericStyle,
            color = fg,
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
        )
    }
}

@Composable
private fun ThreadsEmptyState(
    connectionState: CoreConnectionState,
    onOpenPairing: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val headline = when (connectionState) {
        is CoreConnectionState.Unbound -> "Threads ready for M1-INT core"
        is CoreConnectionState.Connected -> "No threads in ${connectionState.environmentName}"
        is CoreConnectionState.Error -> "Connection interrupted"
        else -> "Connect a host to view threads"
    }
    val body = when (connectionState) {
        is CoreConnectionState.Unbound -> connectionState.reason
        is CoreConnectionState.Error -> connectionState.message
        else -> "Pair a desktop machine or sign in to resume recent conversations and queued runs."
    }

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
                    painter = painterResource(R.drawable.ic_goat_threads),
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(28.dp),
                )
                Text(
                    text = headline,
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                )
                Text(
                    text = body,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
                Spacer(modifier = Modifier.height(4.dp))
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
