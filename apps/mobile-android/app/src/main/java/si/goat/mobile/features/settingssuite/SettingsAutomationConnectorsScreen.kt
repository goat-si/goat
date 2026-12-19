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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Interactive Connectors settings screen (RN SettingsConnectorsRouteScreen.tsx:86-713).
 * Renders rich Draft-to-Send and Install owner approval cards, installed connector status cards,
 * enable/disable/re-consent actions, and Off / Read / Read & Write access level pickers.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SettingsConnectorsScreen(
    snapshot: SettingsSuiteSnapshot,
    state: SettingsSuiteUiState,
    viewModel: SettingsSuiteViewModel,
    actions: SettingsActions,
) {
    val colors = GoatTheme.colors
    val bots = SettingsGoatBotLogic.activeBots(snapshot.goatBot)
    var selectedBotId by remember(bots) { mutableStateOf(bots.firstOrNull()?.id) }
    val selectedBot = bots.firstOrNull { it.id == selectedBotId } ?: bots.firstOrNull()

    LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        if (snapshot.environments.isEmpty() && snapshot.connectors.isEmpty() && snapshot.connectorApprovals.isEmpty()) {
            item {
                Text(
                    text = "Pair a computer to manage personal connectors, OAuth sign-in, and standing grants.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            return@LazyColumn
        }

        if (bots.size > 1) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "Bot connector scope",
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foregroundMuted,
                    )
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        bots.forEach { bot ->
                            val active = selectedBot?.id == bot.id
                            AutomationPillButton(
                                label = bot.name,
                                primary = active,
                                role = Role.RadioButton,
                                selectedState = active,
                                onClick = { selectedBotId = bot.id },
                            )
                        }
                    }
                }
            }
        }

        if (snapshot.connectorApprovals.isNotEmpty()) {
            item {
                Text(
                    text = "Pending owner approvals",
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foregroundMuted,
                )
            }
            snapshot.connectorApprovals.forEach { approval ->
                item(key = "approval-${approval.id}") {
                    ConnectorApprovalCard(
                        approval = approval,
                        busy = state.isMutating,
                        onApprove = { viewModel.apply(SettingsMutation.Act("connector.approve.${approval.id}")) },
                        onDeny = { viewModel.apply(SettingsMutation.Act("connector.deny.${approval.id}")) },
                    )
                }
            }
        }

        item {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = "Installed connectors (${snapshot.connectors.size})",
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foregroundMuted,
                )
                AutomationPillButton(
                    label = "Refresh",
                    enabled = !state.isMutating,
                    onClick = { viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_REFRESH)) },
                )
            }
        }

        if (snapshot.connectors.isEmpty()) {
            item {
                Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
                    Text(
                        text = "No connectors installed on this computer yet. Add official MCP or Google Workspace connectors from GOAT Desktop.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.fillMaxWidth().padding(16.dp),
                    )
                }
            }
        } else {
            snapshot.connectors.forEach { connector ->
                item(key = "connector-${connector.id}") {
                    ConnectorCard(
                        connector = connector,
                        botName = selectedBot?.name,
                        busy = state.isMutating,
                        onSetAccess = { access ->
                            viewModel.apply(SettingsMutation.SetConnectorAccess(connector.id, access))
                        },
                        onToggleEnabled = {
                            viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_TOGGLE_PREFIX + connector.id))
                        },
                        onReconsent = {
                            viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX + connector.id))
                        },
                    )
                }
            }
        }

        val channelsTarget = SettingsTarget.Page(SettingsRoute.CHANNELS)
        if (snapshot.channels.isNotEmpty() && actions.canOpen(channelsTarget)) {
            item {
                AutomationInsetSection(title = "Built-in integrations") {
                    AutomationValueRow(
                        label = "Channels",
                        subtitle = SettingsChannelsLogic.summaryStatusLabel(snapshot.channels),
                        value = "Open Channels",
                        enabled = true,
                        onClick = { actions.open(channelsTarget) },
                    )
                }
            }
        }
    }
}

@Composable
private fun ConnectorApprovalCard(
    approval: SettingsConnectorApproval,
    busy: Boolean,
    onApprove: () -> Unit,
    onDeny: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = SettingsConnectorsLogic.approvalTitle(approval),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                AutomationStatusBadge(label = SettingsConnectorsLogic.approvalBadge(approval))
            }
            SettingsConnectorsLogic.originLabel(approval)?.let { origin ->
                AutomationStatusBadge(label = origin)
            }
            if (approval.kind == SettingsConnectorApprovalKind.DRAFT_TO_SEND) {
                if (approval.fromLabel.isNotBlank()) {
                    Text("From: ${approval.fromLabel}", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                if (approval.to.isNotEmpty()) {
                    Text("To: ${approval.to.joinToString(", ")}", style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                }
                if (approval.cc.isNotEmpty()) {
                    Text("Cc: ${approval.cc.joinToString(", ")}", style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                }
                if (approval.bcc.isNotEmpty()) {
                    Text("Bcc: ${approval.bcc.joinToString(", ")}", style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                }
                if (approval.attachmentNames.isNotEmpty()) {
                    Text("Attachments: ${approval.attachmentNames.joinToString(", ")}", style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                }
                if (approval.subject.isNotBlank()) {
                    Text(approval.subject, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                }
                if (approval.bodyPreview.isNotBlank()) {
                    Surface(color = colors.groupedCard, shape = RoundedCornerShape(GoatTokens.CardRadius)) {
                        Text(
                            text = approval.bodyPreview,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foreground,
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                        )
                    }
                }
            } else {
                approval.serverUrl?.takeIf { it.isNotBlank() }?.let { url ->
                    Text(url, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                approval.command?.takeIf { it.isNotBlank() }?.let { cmd ->
                    Text("Command: $cmd", style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                }
                Text(
                    text = "Domains: ${approval.allowedDomains.joinToString(", ").ifEmpty { "None" }}",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                if (approval.scopes.isNotEmpty()) {
                    Text(
                        text = "Scopes: ${approval.scopes.joinToString(", ")}",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                Text(
                    text = SettingsConnectorsLogic.toolsSummary(approval),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            ) {
                AutomationPillButton(label = "Deny", enabled = !busy, onClick = onDeny)
                AutomationPillButton(
                    label = SettingsConnectorsLogic.approveButtonLabel(approval),
                    primary = true,
                    enabled = !busy,
                    onClick = onApprove,
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ConnectorCard(
    connector: SettingsConnector,
    botName: String?,
    busy: Boolean,
    onSetAccess: (SettingsConnectorAccess) -> Unit,
    onToggleEnabled: () -> Unit,
    onReconsent: () -> Unit,
) {
    val colors = GoatTheme.colors
    val isPending = connector.status == SettingsConnectorStatus.PENDING_APPROVAL
    val statusTone = when (connector.status) {
        SettingsConnectorStatus.CONNECTED, SettingsConnectorStatus.ACTIVE -> "online"
        SettingsConnectorStatus.NEEDS_SIGN_IN, SettingsConnectorStatus.NEEDS_RECONSENT -> "danger"
        else -> "neutral"
    }
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(connector.name, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                    connector.healthDetail?.takeIf { it.isNotBlank() }?.let { detail ->
                        Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                }
                AutomationStatusBadge(label = connector.status.label, tone = statusTone)
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (connector.status == SettingsConnectorStatus.NEEDS_RECONSENT) {
                    AutomationPillButton(label = "Approve", primary = true, enabled = !busy, onClick = onReconsent)
                }
                AutomationPillButton(
                    label = if (connector.enabled) "Disable" else "Enable",
                    enabled = !busy && !isPending,
                    onClick = onToggleEnabled,
                )
            }
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    text = if (botName != null) "$botName access:" else "Access:",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    SettingsConnectorAccess.entries.forEach { level ->
                        val active = connector.access == level
                        AutomationPillButton(
                            label = level.label,
                            primary = active,
                            enabled = !busy,
                            role = Role.RadioButton,
                            selectedState = active,
                            onClick = { onSetAccess(level) },
                        )
                    }
                }
            }
        }
    }
}
