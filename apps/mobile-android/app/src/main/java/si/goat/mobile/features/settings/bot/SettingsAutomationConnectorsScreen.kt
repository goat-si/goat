package si.goat.mobile.features.settings.bot

import androidx.compose.foundation.border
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
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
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
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.provideraccounts.ConnectorBrandChip
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsChannelPlatform
import si.goat.mobile.features.settings.SettingsConnector
import si.goat.mobile.features.settings.SettingsConnectorAccess
import si.goat.mobile.features.settings.SettingsConnectorApproval
import si.goat.mobile.features.settings.SettingsConnectorStatus
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget

/**
 * Interactive Connectors settings screen matching RN SettingsConnectors--default.png and
 * SettingsConnectorsRouteScreen.tsx:86-713.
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
    var oauthFallbackOpen by remember { mutableStateOf(false) }
    var oauthStateInput by remember { mutableStateOf("") }
    var oauthCodeInput by remember { mutableStateOf("") }
    var oauthFeedback by remember { mutableStateOf<String?>(null) }
    var pendingOAuthComplete by remember { mutableStateOf(false) }
    var sawOAuthCompleteBusy by remember { mutableStateOf(false) }

    LaunchedEffect(state.isMutating, pendingOAuthComplete) {
        if (pendingOAuthComplete) {
            if (state.isMutating) {
                sawOAuthCompleteBusy = true
            } else if (sawOAuthCompleteBusy) {
                oauthFeedback = if (state.actionErrorMessage == null) {
                    "OAuth callback completed."
                } else {
                    null
                }
                pendingOAuthComplete = false
                sawOAuthCompleteBusy = false
            }
        }
    }

    LazyColumn(
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (snapshot.environments.isEmpty() && snapshot.connectors.isEmpty() && snapshot.connectorApprovals.isEmpty()) {
            item {
                Text(
                    text = localizedSettingsText("Pair a computer to manage personal connectors, OAuth sign-in, and standing grants."),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            return@LazyColumn
        }

        if (bots.size > 1) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    ConnectorSectionLabel(localizedSettingsText("BOT CONNECTOR SCOPE"))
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
                                onClick = {
                                    selectedBotId = bot.id
                                    viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_BOT_SELECT_PREFIX + bot.id))
                                },
                            )
                        }
                    }
                }
            }
        }

        if (snapshot.connectorApprovals.isNotEmpty()) {
            item { ConnectorSectionLabel(localizedSettingsText("PENDING OWNER APPROVALS")) }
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
                ConnectorSectionLabel(localizedSettingsText("INSTALLED CONNECTORS (${snapshot.connectors.size})"))
                AutomationPillButton(
                    label = localizedSettingsText("Refresh"),
                    enabled = !state.isMutating,
                    onClick = { viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_REFRESH)) },
                )
            }
        }

        if (snapshot.connectors.isEmpty()) {
            item {
                Surface(
                    color = colors.screen,
                    shape = RoundedCornerShape(GoatRadius.Card),
                    modifier = Modifier
                        .fillMaxWidth()
                        .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.Card)),
                ) {
                    Text(
                        text = localizedSettingsText("No connectors installed on this computer yet. Add official MCP or Google Workspace connectors from GOAT Desktop."),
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
                        actionErrorMessage = state.actionErrorMessage,
                        onSetAccess = { access ->
                            viewModel.apply(SettingsMutation.SetConnectorAccess(connector.id, access, selectedBot?.id))
                        },
                        onToggleEnabled = {
                            viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_TOGGLE_PREFIX + connector.id))
                        },
                        onReconsent = {
                            viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX + connector.id))
                        },
                        onOAuthLogin = {
                            viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX + connector.id))
                        },
                        onSaveSecret = { slot, value ->
                            viewModel.apply(SettingsMutation.SaveConnectorSecret(connector.id, slot, value))
                        },
                    )
                }
            }
        }

        item { ConnectorSectionLabel(localizedSettingsText("BUILT-IN INTEGRATIONS")) }

        val builtInIntegrations = builtInIntegrationsFor(snapshot)
        builtInIntegrations.forEach { integration ->
            item(key = "builtin-${integration.id}") {
                val target = SettingsTarget.Page(integration.route)
                BuiltInIntegrationCard(
                    integration = integration,
                    enabled = actions.canOpen(target),
                    onOpen = { if (actions.canOpen(target)) actions.open(target) },
                )
            }
        }

        item(key = "manual-oauth-fallback") {
            Surface(
                color = colors.screen,
                shape = RoundedCornerShape(GoatRadius.Card),
                modifier = Modifier
                    .fillMaxWidth()
                    .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.Card)),
            ) {
                Column(
                    modifier = Modifier.fillMaxWidth().padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = localizedSettingsText("Manual OAuth callback fallback"),
                            style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                            color = colors.foreground,
                            modifier = Modifier.weight(1f),
                        )
                        AutomationPillButton(
                            label = localizedSettingsText(if (oauthFallbackOpen) "Hide" else "Open"),
                            onClick = { oauthFallbackOpen = !oauthFallbackOpen },
                        )
                    }
                    if (oauthFallbackOpen) {
                        OutlinedTextField(
                            value = oauthStateInput,
                            onValueChange = { oauthStateInput = it; oauthFeedback = null },
                            label = { Text(localizedSettingsText("OAuth state")) },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        OutlinedTextField(
                            value = oauthCodeInput,
                            onValueChange = { oauthCodeInput = it; oauthFeedback = null },
                            label = { Text(localizedSettingsText("Authorization code")) },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        oauthFeedback?.let { msg ->
                            Text(localizedSettingsText(msg), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                        }
                        AutomationPillButton(
                            label = localizedSettingsText("Complete sign-in"),
                            primary = true,
                            enabled = !state.isMutating && oauthStateInput.trim().isNotEmpty() && oauthCodeInput.trim().isNotEmpty(),
                            onClick = {
                                val submittedState = oauthStateInput.trim()
                                val submittedCode = oauthCodeInput.trim()
                                oauthFeedback = "Submitting OAuth callback\u2026"
                                pendingOAuthComplete = true
                                oauthStateInput = ""
                                oauthCodeInput = ""
                                viewModel.apply(SettingsMutation.CompleteConnectorOAuth(submittedState, submittedCode))
                            },
                        )
                    }
                }
            }
        }
    }
}

internal data class BuiltInIntegrationItem(
    val id: String,
    val title: String,
    val connected: Boolean,
    val ctaLabel: String,
    val route: SettingsRoute,
)

internal fun builtInIntegrationsFor(snapshot: SettingsSuiteSnapshot): List<BuiltInIntegrationItem> {
    fun channelConnected(platform: SettingsChannelPlatform): Boolean =
        snapshot.channels.any { it.platform == platform && it.connected && it.status != SettingsChannelStatus.DISABLED }

    val githubConnected = snapshot.connectors.any {
        it.id.contains("github", ignoreCase = true) && it.status == SettingsConnectorStatus.CONNECTED
    }
    return listOf(
        BuiltInIntegrationItem("github", "GitHub", githubConnected, "Open Source Control", SettingsRoute.SOURCE_CONTROL),
        BuiltInIntegrationItem("slack", "Slack", channelConnected(SettingsChannelPlatform.SLACK), "Open Channels", SettingsRoute.CHANNELS),
        BuiltInIntegrationItem("discord", "Discord", channelConnected(SettingsChannelPlatform.DISCORD), "Open Channels", SettingsRoute.CHANNELS),
        BuiltInIntegrationItem("telegram", "Telegram", channelConnected(SettingsChannelPlatform.TELEGRAM), "Open Channels", SettingsRoute.CHANNELS),
    )
}

@Composable
private fun ConnectorSectionLabel(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.labelMedium.copy(
            fontSize = 12.sp,
            fontWeight = FontWeight.SemiBold,
        ),
        color = GoatTheme.colors.foregroundMuted,
    )
}

@Composable
private fun BuiltInIntegrationCard(
    integration: BuiltInIntegrationItem,
    enabled: Boolean,
    onOpen: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        color = colors.screen,
        shape = RoundedCornerShape(GoatRadius.Card),
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.Card)),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                ConnectorBrandChip(brandId = integration.id)
                Text(
                    text = integration.title,
                    style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                AutomationStatusBadge(label = localizedSettingsText("Built-in"))
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                AutomationStatusBadge(
                    label = localizedSettingsText(if (integration.connected) "Connected" else "Not connected"),
                    tone = if (integration.connected) "online" else "neutral",
                )
                AutomationPillButton(
                    label = localizedSettingsText(integration.ctaLabel),
                    enabled = enabled,
                    onClick = onOpen,
                )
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
    Surface(
        color = colors.card,
        shape = RoundedCornerShape(GoatRadius.Card),
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.Card)),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                ConnectorBrandChip(brandId = approval.name)
                Text(
                    text = localizedSettingsText(SettingsConnectorsLogic.approvalTitle(approval)),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                AutomationStatusBadge(label = localizedSettingsText(SettingsConnectorsLogic.approvalBadge(approval)))
            }
            // A request that names no role reads as "subagent", in the reader's language.
            val role = approval.originRole ?: localizedSettingsText("subagent")
            SettingsConnectorsLogic.originLabel(approval.copy(originRole = role))?.let { origin ->
                AutomationStatusBadge(label = localizedSettingsText(origin))
            }
            if (approval.kind == SettingsConnectorApprovalKind.DRAFT_TO_SEND) {
                if (approval.fromLabel.isNotBlank()) {
                    Text("${localizedSettingsText("From:")} ${approval.fromLabel}", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                if (approval.to.isNotEmpty()) {
                    Text("${localizedSettingsText("To:")} ${approval.to.joinToString(", ")}", style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                }
                if (approval.cc.isNotEmpty()) {
                    Text("${localizedSettingsText("Cc:")} ${approval.cc.joinToString(", ")}", style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                }
                if (approval.bcc.isNotEmpty()) {
                    Text("${localizedSettingsText("Bcc:")} ${approval.bcc.joinToString(", ")}", style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                }
                if (approval.attachmentNames.isNotEmpty()) {
                    Text(localizedSettingsText("Attachments: ${approval.attachmentNames.joinToString(", ")}"), style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                }
                if (approval.subject.isNotBlank()) {
                    Text(approval.subject, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                }
                if (approval.bodyPreview.isNotBlank()) {
                    Surface(
                        color = colors.screen,
                        shape = RoundedCornerShape(12.dp),
                        modifier = Modifier
                            .fillMaxWidth()
                            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(12.dp)),
                    ) {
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
                    Text(localizedSettingsText("Command: $cmd"), style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                }
                Text(
                    text = localizedSettingsText(
                        "Domains: ${approval.allowedDomains.joinToString(", ").ifEmpty { localizedSettingsText("None") }}",
                    ),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                if (approval.scopes.isNotEmpty()) {
                    Text(
                        text = localizedSettingsText("Scopes: ${approval.scopes.joinToString(", ")}"),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                if (approval.subject.isNotBlank()) {
                    Text(
                        text = approval.subject,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                if (approval.bodyPreview.isNotBlank()) {
                    Surface(
                        color = colors.screen,
                        shape = RoundedCornerShape(12.dp),
                        modifier = Modifier
                            .fillMaxWidth()
                            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(12.dp)),
                    ) {
                        Text(
                            text = approval.bodyPreview,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foreground,
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                        )
                    }
                }
                val hasToolCounts = approval.readToolCount > 0 || approval.writeToolCount > 0 || approval.externalSendToolCount > 0
                if (hasToolCounts || approval.bodyPreview.isBlank()) {
                    Text(
                        text = localizedSettingsText(SettingsConnectorsLogic.toolsSummary(approval)),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Row(
                modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            ) {
                AutomationPillButton(label = localizedSettingsText("Deny"), enabled = !busy, onClick = onDeny)
                AutomationPillButton(
                    label = localizedSettingsText(SettingsConnectorsLogic.approveButtonLabel(approval)),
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
    actionErrorMessage: String?,
    onSetAccess: (SettingsConnectorAccess) -> Unit,
    onToggleEnabled: () -> Unit,
    onReconsent: () -> Unit,
    onOAuthLogin: () -> Unit,
    onSaveSecret: (slotName: String, value: String) -> Unit,
) {
    val colors = GoatTheme.colors
    val isPending = connector.status == SettingsConnectorStatus.PENDING_APPROVAL
    var secretOpen by remember(connector.id) { mutableStateOf(false) }
    var secretSlot by remember(connector.id) { mutableStateOf("api_key") }
    var secretValue by remember(connector.id) { mutableStateOf("") }
    var secretSaved by remember(connector.id) { mutableStateOf(false) }
    var pendingSecretSave by remember(connector.id) { mutableStateOf(false) }
    var sawSecretSaveBusy by remember(connector.id) { mutableStateOf(false) }

    LaunchedEffect(busy, pendingSecretSave) {
        if (pendingSecretSave) {
            if (busy) {
                sawSecretSaveBusy = true
            } else if (sawSecretSaveBusy) {
                secretSaved = actionErrorMessage == null
                pendingSecretSave = false
                sawSecretSaveBusy = false
            }
        }
    }

    Surface(
        color = colors.card,
        shape = RoundedCornerShape(GoatRadius.Card),
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.Card)),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                ConnectorBrandChip(brandId = connector.id.ifBlank { connector.name })
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(connector.name, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                    connector.healthDetail?.takeIf { it.isNotBlank() }?.let { detail ->
                        Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                }
                AutomationStatusBadge(label = localizedSettingsText(connector.status.label))
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (connector.status == SettingsConnectorStatus.NEEDS_RECONSENT) {
                    AutomationPillButton(label = localizedSettingsText("Approve"), primary = true, enabled = !busy, onClick = onReconsent)
                }
                if (connector.oauthSupported) {
                    val oauthLabel = when (connector.status) {
                        SettingsConnectorStatus.NEEDS_SIGN_IN -> "Sign in"
                        else -> "Re-authenticate"
                    }
                    AutomationPillButton(label = localizedSettingsText(oauthLabel), enabled = !busy && !isPending, onClick = onOAuthLogin)
                }
                AutomationPillButton(
                    label = localizedSettingsText(if (connector.enabled) "Disable" else "Enable"),
                    enabled = !busy && !isPending,
                    onClick = onToggleEnabled,
                )
                AutomationPillButton(
                    label = localizedSettingsText(if (secretOpen) "Hide secret" else "Set secret"),
                    enabled = !busy,
                    onClick = { secretOpen = !secretOpen; secretSaved = false },
                )
            }
            if (secretOpen) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = secretSlot,
                        onValueChange = { secretSlot = it },
                        label = { Text(localizedSettingsText("Secret slot")) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = secretValue,
                        onValueChange = { secretValue = it },
                        label = { Text(localizedSettingsText("Secret value")) },
                        singleLine = true,
                        visualTransformation = PasswordVisualTransformation(),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    AutomationPillButton(
                        label = localizedSettingsText("Save secret"),
                        primary = true,
                        enabled = !busy && secretSlot.trim().isNotEmpty() && secretValue.trim().isNotEmpty(),
                        onClick = {
                            val slot = secretSlot.trim()
                            val secret = secretValue
                            secretValue = ""
                            secretOpen = false
                            secretSaved = false
                            pendingSecretSave = true
                            onSaveSecret(slot, secret)
                        },
                    )
                }
            }
            if (secretSaved) {
                Text(localizedSettingsText("Secret saved to host vault."), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = localizedSettingsText(if (botName != null) "$botName access:" else "Access:"),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.align(Alignment.CenterVertically),
                )
                SettingsConnectorAccess.entries.forEach { level ->
                    val active = connector.access == level
                    AutomationPillButton(
                        label = localizedSettingsText(level.label),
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
