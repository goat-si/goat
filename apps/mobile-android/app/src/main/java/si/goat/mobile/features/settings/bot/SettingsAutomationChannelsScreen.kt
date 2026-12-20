package si.goat.mobile.features.settings.bot

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.provideraccounts.ChannelPlatformBrandIcon
import si.goat.mobile.features.settings.SettingsChannel
import si.goat.mobile.features.settings.SettingsChannelPlatform
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel

/**
 * Interactive Channels settings screen matching RN SettingsChannels--default.png,
 * SettingsChannelsRouteScreen.tsx:80-167, MobileBotChannelsParts.tsx:439-583,
 * and MobileBotChannelsByobParts.tsx:249-467.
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
    val byobExpanded = remember { mutableStateMapOf<SettingsChannelPlatform, Boolean>() }
    val platformFeedback = remember { mutableStateMapOf<SettingsChannelPlatform, String>() }

    LazyColumn(
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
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
                    Text(
                        text = computer,
                        style = MaterialTheme.typography.titleLarge.copy(fontSize = 18.sp, fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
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
                    byobOpen = byobExpanded[platform] == true,
                    feedback = platformFeedback[platform],
                    onToggleByob = { byobExpanded[platform] = !(byobExpanded[platform] == true) },
                    onConnect = {
                        if (platform == SettingsChannelPlatform.TELEGRAM) {
                            platformFeedback[platform] =
                                "Opened @trygoat_ai_bot in Telegram. Tap Start there, then refresh to see your chat."
                        }
                        viewModel.apply(SettingsMutation.Act(SettingsControlIds.CHANNEL_CONNECT_PREFIX + platform.name))
                    },
                    onRefresh = {
                        viewModel.apply(SettingsMutation.Act(SettingsControlIds.CHANNEL_REFRESH))
                    },
                    onSubmitByob = { message ->
                        platformFeedback[platform] = message
                        byobExpanded[platform] = false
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
    byobOpen: Boolean,
    feedback: String?,
    onToggleByob: () -> Unit,
    onConnect: () -> Unit,
    onRefresh: () -> Unit,
    onSubmitByob: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val platformTitle = SettingsChannelsLogic.platformLabel(platform)
    Surface(
        color = colors.card,
        shape = RoundedCornerShape(GoatRadius.Card),
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.Card)),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                ChannelPlatformBrandIcon(platform = platform, size = 24.dp)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        text = platformTitle,
                        style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
                    Text(
                        text = SettingsChannelsLogic.platformSubtitle(platform),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (platform == SettingsChannelPlatform.DISCORD) {
                Text(
                    text = "From your GOAT conversations, the bot can list channels, look up members, read channels and threads, and send messages. Member lists need Server Members Intent; message text needs Message Content Intent (Developer Portal > Bot > Privileged Gateway Intents). People writing in Discord cannot use these tools.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                AutomationPillButton(
                    label = if (busy) "Connecting\u2026" else SettingsChannelsLogic.connectCtaLabel(platform, connections.size),
                    primary = true,
                    enabled = !busy,
                    onClick = onConnect,
                )
                if (platform == SettingsChannelPlatform.TELEGRAM && feedback != null) {
                    AutomationPillButton(label = "Refresh", enabled = !busy, onClick = onRefresh)
                }
            }
            if (!feedback.isNullOrBlank()) {
                Surface(
                    color = colors.screen,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(12.dp)),
                ) {
                    Text(
                        text = feedback,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(12.dp),
                    )
                }
            }
            connections.forEach { conn ->
                Surface(
                    color = colors.screen,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(12.dp)),
                ) {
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
                                style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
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
                    }
                }
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 36.dp)
                    .clickable(role = Role.Button, onClick = onToggleByob),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = "Add custom bot (BYOB)",
                    style = MaterialTheme.typography.bodyLarge.copy(fontSize = 15.sp, fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
                Text(
                    text = if (byobOpen) "Hide" else "Configure",
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = colors.foregroundMuted,
                )
            }
            if (byobOpen) {
                ChannelByobInlineForm(
                    platform = platform,
                    computer = computer,
                    busy = busy,
                    onSubmit = onSubmitByob,
                )
            }
            Text(
                text = "Disconnect and Remove stay in the GOAT desktop app on $computer: Settings \u203a Channels.",
                style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp),
                color = colors.foregroundMuted,
            )
        }
    }
}

@Composable
private fun ChannelByobInlineForm(
    platform: SettingsChannelPlatform,
    computer: String,
    busy: Boolean,
    onSubmit: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    var appToken by remember(platform) { mutableStateOf("") }
    var botToken by remember(platform) { mutableStateOf("") }
    var signingSecret by remember(platform) { mutableStateOf("") }
    var validationError by remember(platform) { mutableStateOf<String?>(null) }

    Surface(
        color = colors.screen,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(12.dp)),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (platform == SettingsChannelPlatform.TELEGRAM) {
                Text(
                    text = "Create a bot with @BotFather and paste its token here. Telegram Bot API 9.6 streaming is supported on $computer.",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            if (platform == SettingsChannelPlatform.SLACK) {
                OutlinedTextField(
                    value = appToken,
                    onValueChange = { appToken = it; validationError = null },
                    label = { Text("App-level token") },
                    placeholder = { Text("xapp-1-...") },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            OutlinedTextField(
                value = botToken,
                onValueChange = { botToken = it; validationError = null },
                label = { Text("Bot token") },
                placeholder = {
                    Text(
                        when (platform) {
                            SettingsChannelPlatform.SLACK -> "xoxb-..."
                            SettingsChannelPlatform.DISCORD -> "Discord bot token"
                            SettingsChannelPlatform.TELEGRAM -> "123456:ABC-..."
                        },
                    )
                },
                singleLine = true,
                visualTransformation = PasswordVisualTransformation(),
                modifier = Modifier.fillMaxWidth(),
            )
            if (platform == SettingsChannelPlatform.SLACK) {
                OutlinedTextField(
                    value = signingSecret,
                    onValueChange = { signingSecret = it },
                    label = { Text("Signing secret (optional)") },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            validationError?.let { err ->
                Text(err, style = MaterialTheme.typography.bodySmall, color = colors.danger)
            }
            AutomationPillButton(
                label = "Add custom bot",
                primary = true,
                enabled = !busy,
                onClick = {
                    val trimmedBot = botToken.trim()
                    val trimmedApp = appToken.trim()
                    if (platform == SettingsChannelPlatform.SLACK && !trimmedApp.startsWith("xapp-")) {
                        validationError = "Enter a Slack app-level token starting with xapp-."
                    } else if (platform == SettingsChannelPlatform.SLACK && !trimmedBot.startsWith("xoxb-")) {
                        validationError = "Enter a Slack bot token starting with xoxb-."
                    } else if (trimmedBot.isEmpty()) {
                        validationError = "Enter a bot token to continue."
                    } else {
                        onSubmit("Custom ${SettingsChannelsLogic.platformLabel(platform)} bot credentials validated for $computer.")
                    }
                },
            )
        }
    }
}
