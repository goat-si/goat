package si.goat.mobile.features.settingssuite

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Interactive Channels settings screen (RN SettingsChannelsRouteScreen.tsx:80-167,
 * mobileBotChannels.ts:16-302, MobileBotChannelsParts.tsx:439-583).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SettingsChannelsScreen(
    snapshot: SettingsSuiteSnapshot,
    state: SettingsSuiteUiState,
    viewModel: SettingsSuiteViewModel,
) {
    val colors = GoatTheme.colors
    val computer = SettingsChannelsLogic.computerName(snapshot)
    val online = SettingsChannelsLogic.isComputerOnline(snapshot)
    val filter = state.channelPlatformFilter

    LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        if (computer == null) {
            item {
                Text(
                    text = "Pair a computer to connect Slack, Discord, or Telegram. Channels run on the computer GOAT Bot works from.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            return@LazyColumn
        }
        if (!online) {
            item {
                Text(
                    text = "$computer is offline. Channel settings show here when it's back.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            return@LazyColumn
        }

        item {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(computer, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                    Text(
                        text = SettingsChannelsLogic.summaryStatusLabel(snapshot.channels),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
                AutomationPillButton(
                    label = "Refresh",
                    enabled = !state.isMutating,
                    onClick = { viewModel.apply(SettingsMutation.Act(SettingsControlIds.CHANNEL_REFRESH)) },
                )
            }
        }

        item {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                AutomationPillButton(
                    label = "All",
                    primary = filter == null,
                    role = Role.Tab,
                    selectedState = filter == null,
                    onClick = { viewModel.setChannelPlatformFilter(null) },
                )
                SettingsChannelPlatform.entries.forEach { platform ->
                    val isSelected = filter == platform
                    AutomationPillButton(
                        label = SettingsChannelsLogic.platformLabel(platform),
                        primary = isSelected,
                        role = Role.Tab,
                        selectedState = isSelected,
                        onClick = { viewModel.setChannelPlatformFilter(platform) },
                    )
                }
            }
        }

        SettingsChannelsLogic.visiblePlatforms(filter).forEach { platform ->
            item(key = "platform-${platform.name}") {
                val connections = SettingsChannelsLogic.connectionsFor(snapshot.channels, platform)
                ChannelPlatformCard(
                    platform = platform,
                    computer = computer,
                    connections = connections,
                    busy = state.isMutating,
                    onConnect = {
                        viewModel.apply(SettingsMutation.Act(SettingsControlIds.CHANNEL_CONNECT_PREFIX + platform.name))
                    },
                    onDisconnect = { connectionId ->
                        viewModel.apply(SettingsMutation.Act(SettingsControlIds.CHANNEL_DISCONNECT_PREFIX + connectionId))
                    },
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ChannelPlatformCard(
    platform: SettingsChannelPlatform,
    computer: String,
    connections: List<SettingsChannel>,
    busy: Boolean,
    onConnect: () -> Unit,
    onDisconnect: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val platformTitle = SettingsChannelsLogic.platformLabel(platform)
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(platformTitle, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text(
                    text = SettingsChannelsLogic.platformSubtitle(platform),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            if (platform == SettingsChannelPlatform.DISCORD) {
                Text(
                    text = "From your GOAT conversations, the bot can list channels, look up members, read channels and threads, and send messages. Member lists need Server Members Intent; message text needs Message Content Intent (Developer Portal > Bot > Privileged Gateway Intents). People writing in Discord cannot use these tools.",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            AutomationPillButton(
                label = SettingsChannelsLogic.connectCtaLabel(platform, connections.size),
                primary = true,
                enabled = !busy,
                onClick = onConnect,
            )
            connections.forEach { conn ->
                Surface(color = colors.groupedCard, shape = RoundedCornerShape(GoatTokens.CardRadius)) {
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = conn.workspaceLabel.ifBlank { platformTitle },
                                style = MaterialTheme.typography.bodyLarge,
                                color = colors.foreground,
                                modifier = Modifier.weight(1f),
                            )
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                AutomationStatusBadge(label = conn.modeLabel)
                                AutomationStatusBadge(
                                    label = conn.status.label,
                                    tone = when (conn.status) {
                                        SettingsChannelStatus.CONNECTED -> "online"
                                        SettingsChannelStatus.ERROR -> "danger"
                                        else -> "neutral"
                                    },
                                )
                            }
                        }
                        Text(conn.accessLabel, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                        conn.lastError?.takeIf { it.isNotBlank() }?.let { err ->
                            Text(err, style = MaterialTheme.typography.bodySmall, color = colors.danger)
                        }
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            AutomationPillButton(
                                label = "Disconnect",
                                destructive = true,
                                enabled = !busy,
                                onClick = { onDisconnect(conn.connectionId) },
                            )
                        }
                    }
                }
            }
            Text(
                text = "Disconnect and Remove stay in the GOAT desktop app on $computer: Settings \u203a Channels.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
    }
}
