package si.goat.mobile.features.settings.bot

import android.text.format.DateUtils
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.SettingsConnectorApproval
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.provideraccounts.ConnectorBrandChip

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ConnectorApprovalCard(
    approval: SettingsConnectorApproval,
    busy: Boolean,
    onApprove: (SettingsApprovalScope) -> Unit,
    onDeny: () -> Unit,
) {
    val colors = GoatTheme.colors
    val expired = rememberExpired(approval.expiresAtMs)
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
                ConnectorBrandChip(brandId = approval.connectorId.ifBlank { approval.name })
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
            } else if (approval.kind == SettingsConnectorApprovalKind.EXTERNAL_ACTION) {
                HeldActionDetails(approval)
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
            if (!approval.canApprove) Text(stringResource(R.string.connect_apps_state_unavailable), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            approval.expiresAtMs?.let { at ->
                val context = LocalContext.current
                val until = remember(at) { DateUtils.formatDateTime(context, at, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_ABBREV_ALL) }
                Text(
                    text = localizedSettingsText(if (expired) "This request has expired. Ask the bot to try again." else "Expires $until"),
                    style = MaterialTheme.typography.bodySmall,
                    color = if (expired) colors.danger else colors.foregroundMuted,
                )
            }
            FlowRow(
                modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                AutomationPillButton(label = localizedSettingsText("Deny"), enabled = !busy, onClick = onDeny)
                if (!approval.canApprove) return@FlowRow
                SettingsConnectorsLogic.standingChoices(approval).forEach { (scope, label) ->
                    AutomationPillButton(label = localizedSettingsText(label), enabled = !busy && !expired, onClick = { onApprove(scope) })
                }
                AutomationPillButton(
                    label = localizedSettingsText(SettingsConnectorsLogic.approveButtonLabel(approval)),
                    primary = true,
                    enabled = !busy && !expired,
                    onClick = { onApprove(SettingsApprovalScope.ONCE) },
                )
            }
        }
    }
}

/** What the bot wants to do, for whom, and why the computer asks (Web ConnectorApprovalCard.tsx external_action). */
@Composable
private fun HeldActionDetails(approval: SettingsConnectorApproval) {
    val colors = GoatTheme.colors
    HeldActionField("Connector / account", listOf(approval.connectorId, approval.accountId).filter { it.isNotBlank() }.joinToString(" / "))
    approval.target?.let { HeldActionField("Target", it) }
    if (approval.heldReason.isNotBlank()) {
        HeldActionField("Why this was held", localizedSettingsText(SettingsConnectorsLogic.heldReasonText(approval.heldReason)))
    }
    if (approval.bodyPreview.isNotBlank()) {
        Text(localizedSettingsText("Arguments"), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        Surface(color = colors.screen, shape = RoundedCornerShape(12.dp), modifier = Modifier.fillMaxWidth()) {
            Text(
                text = approval.bodyPreview,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                color = colors.foreground,
                modifier = Modifier.fillMaxWidth().padding(12.dp),
            )
        }
    }
}

@Composable
private fun HeldActionField(label: String, value: String) {
    val colors = GoatTheme.colors
    Column {
        Text(localizedSettingsText(label), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        Text(value, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
    }
}

/** True once the request's time is over, also when that happens while the card is on screen. */
@Composable
private fun rememberExpired(expiresAtMs: Long?): Boolean {
    var expired by remember(expiresAtMs) { mutableStateOf(expiresAtMs != null && expiresAtMs <= System.currentTimeMillis()) }
    LaunchedEffect(expiresAtMs) {
        if (expiresAtMs == null || expired) return@LaunchedEffect
        delay(expiresAtMs - System.currentTimeMillis())
        expired = true
    }
    return expired
}

@Composable
internal fun ConnectorGrantRow(grant: SettingsConnectorGrant, botName: String?, busy: Boolean, onRevoke: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f)) {
            val scope = grant.target ?: botName ?: grant.botId
            Text(listOfNotNull(grant.action, scope).joinToString(" \u2192 "), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Text("${grant.connectorId} \u00b7 ${grant.accountId}", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        AutomationPillButton(label = localizedSettingsText("Revoke"), enabled = !busy, onClick = onRevoke)
    }
}
