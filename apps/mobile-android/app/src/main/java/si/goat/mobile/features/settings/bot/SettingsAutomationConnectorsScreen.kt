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
import androidx.compose.material3.HorizontalDivider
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
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.provideraccounts.ConnectorBrandChip
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsChannelPlatform
import si.goat.mobile.features.settings.SettingsConnector
import si.goat.mobile.features.settings.SettingsConnectorAccess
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
    // The access levels belong to the bot the service last read them for, so that bot is the one shown as chosen.
    // A bot that is not in this list is never named as another one.
    val selectedBot = if (snapshot.connectorBotId == null) bots.firstOrNull() else bots.firstOrNull { it.id == snapshot.connectorBotId }
    var oauthNotice by remember { mutableStateOf<ConnectorOAuthOutcome?>(null) }
    val oauthReturn by ConnectorOAuthReturns.result.collectAsStateWithLifecycle()
    LaunchedEffect(oauthReturn) {
        val returned = oauthReturn ?: return@LaunchedEffect
        oauthNotice = returned.outcome
        ConnectorOAuthReturns.consume(returned)
        viewModel.load(preserveStatus = true)
    }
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

        oauthNotice?.let { outcome ->
            item(key = "oauth-notice") {
                Text(
                    text = localizedSettingsText(outcome.notice),
                    style = MaterialTheme.typography.bodyMedium,
                    color = if (outcome == ConnectorOAuthOutcome.ERROR) colors.danger else colors.foreground,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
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
                                enabled = !state.isMutating,
                                onClick = { viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_BOT_SELECT_PREFIX + bot.id)) },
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
                        onApprove = { scope ->
                            val prefix = when (scope) {
                                SettingsApprovalScope.ONCE -> "connector.approve."
                                SettingsApprovalScope.ALWAYS_FOR_TARGET -> SettingsControlIds.CONNECTOR_ALWAYS_TARGET_PREFIX
                                SettingsApprovalScope.ALWAYS_FOR_BOT -> SettingsControlIds.CONNECTOR_ALWAYS_BOT_PREFIX
                            }
                            viewModel.apply(SettingsMutation.Act(prefix + approval.id))
                        },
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
                        text = localizedSettingsText(
                            if (snapshot.connectorsReachable) {
                                "No connectors installed on this computer yet. Add official MCP or Google Workspace connectors from GOAT Desktop."
                            } else {
                                "Connect to this computer directly first."
                            },
                        ),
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
                            oauthNotice = null
                            viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX + connector.id))
                        },
                        onSignOut = {
                            viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_SIGN_OUT_PREFIX + connector.id))
                        },
                        onSaveSecret = { slot, value ->
                            viewModel.apply(SettingsMutation.SaveConnectorSecret(connector.id, slot, value))
                        },
                    )
                }
            }
        }

        if (snapshot.connectorGrants.isNotEmpty()) {
            item(key = "standing-grants") {
                AutomationInsetSection(
                    title = "Standing grants",
                    footer = "Bots can repeat these actions without asking. Revoke one to be asked again.",
                ) {
                    snapshot.connectorGrants.forEachIndexed { index, grant ->
                        if (index > 0) HorizontalDivider(color = colors.divider)
                        ConnectorGrantRow(
                            grant = grant,
                            botName = bots.firstOrNull { it.id == grant.botId }?.name,
                            busy = state.isMutating,
                            onRevoke = { viewModel.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_GRANT_REVOKE_PREFIX + grant.key)) },
                        )
                    }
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
internal fun ConnectorSectionLabel(text: String) {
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
    onSignOut: () -> Unit,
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
                AutomationStatusBadge(label = localizedSettingsText(connector.status.label), tone = connector.status.badgeTone)
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (connector.status == SettingsConnectorStatus.NEEDS_RECONSENT) {
                    AutomationPillButton(label = localizedSettingsText("Approve"), primary = true, enabled = !busy, onClick = onReconsent)
                }
                if (connector.oauthSupported) {
                    val needsSignIn = !connector.signedIn || connector.status == SettingsConnectorStatus.NEEDS_SIGN_IN
                    val oauthLabel = if (needsSignIn) "Sign in" else "Re-authenticate"
                    AutomationPillButton(label = localizedSettingsText(oauthLabel), enabled = !busy && !isPending, onClick = onOAuthLogin)
                    if (connector.signedIn) {
                        AutomationPillButton(label = localizedSettingsText("Sign out"), enabled = !busy, onClick = onSignOut)
                    }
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
                    val active = connector.accessKnown && connector.access == level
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
