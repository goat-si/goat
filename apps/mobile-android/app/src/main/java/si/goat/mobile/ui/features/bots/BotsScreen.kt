package si.goat.mobile.ui.features.bots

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
import si.goat.mobile.core.BotRunStatus
import si.goat.mobile.core.BotSummary
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun BotsScreen(
    snapshot: WorkspaceSnapshot,
    onOpenPairing: () -> Unit,
    onSelectBot: (BotSummary) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    if (snapshot.bots.isEmpty()) {
        BotsEmptyState(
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
        items(
            items = snapshot.bots,
            key = { bot -> "bot:${bot.id}" },
            contentType = { "bot-card" },
        ) { bot ->
            BotRosterCard(
                bot = bot,
                onClick = { onSelectBot(bot) },
            )
        }
    }
}

@Composable
private fun BotRosterCard(
    bot: BotSummary,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val statusColor = when (bot.status) {
        BotRunStatus.ONLINE, BotRunStatus.RUNNING -> colors.statusOnline
        BotRunStatus.NEEDS_ATTENTION -> colors.attention
        BotRunStatus.IDLE, BotRunStatus.OFFLINE -> colors.foregroundTertiary
    }

    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(40.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(colors.groupedCard),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    painter = painterResource(R.drawable.ic_goat_bots),
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }

            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = bot.name,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .size(8.dp)
                            .clip(CircleShape)
                            .background(statusColor),
                    )
                    Text(
                        text = "${bot.environmentName} · ${bot.statusDetail}",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            if (bot.activeThreadCount > 0) {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = colors.groupedCard,
                ) {
                    Text(
                        text = bot.activeThreadCount.toString(),
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foreground,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun BotsEmptyState(
    connectionState: CoreConnectionState,
    onOpenPairing: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val headline = when (connectionState) {
        is CoreConnectionState.Unbound -> "No bots connected yet"
        is CoreConnectionState.Disconnected -> "Pair a GOAT 2 host"
        is CoreConnectionState.Connecting -> "Connecting to ${connectionState.targetLabel}"
        is CoreConnectionState.Connected -> "No active bots on ${connectionState.environmentName}"
        is CoreConnectionState.Error -> "Could not load bot roster"
    }
    val detail = when (connectionState) {
        is CoreConnectionState.Unbound -> connectionState.reason
        is CoreConnectionState.Error -> connectionState.message
        else -> "Pair a desktop or cloud environment to monitor bots and jump straight into their threads."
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
                    painter = painterResource(R.drawable.ic_goat_bots),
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
                    text = detail,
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
