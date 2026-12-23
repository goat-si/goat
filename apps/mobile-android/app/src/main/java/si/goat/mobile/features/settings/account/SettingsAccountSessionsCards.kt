package si.goat.mobile.features.settings.account

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * Active temporary web sessions section matching RN ActiveWebSessionsSection.tsx:210-355.
 */
@Composable
internal fun ActiveWebSessionsCard(
    snapshot: SettingsSuiteSnapshot,
    state: SettingsSuiteUiState,
    viewModel: SettingsSuiteViewModel,
) {
    val colors = GoatTheme.colors
    val sessions = snapshot.webSessions
    val busy = state.revokingAllWebSessions || state.revokingWebSessionId != null
    var tickCount by remember { mutableLongStateOf(0L) }
    LaunchedEffect(sessions.isNotEmpty()) {
        while (sessions.isNotEmpty()) {
            delay(30_000L)
            tickCount += 1L
        }
    }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            stringResource(R.string.settings_suite_account_web_sessions),
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        val cardShape = RoundedCornerShape(GoatRadius.Card)
        Surface(
            color = colors.card,
            shape = cardShape,
            modifier = Modifier
                .fillMaxWidth()
                .border(GoatLayout.BorderWidth, colors.border, cardShape),
        ) {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Text(
                        stringResource(R.string.settings_suite_account_web_sessions_footer),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.weight(1f),
                    )
                    if (sessions.isNotEmpty()) {
                        AccountBorderedActionPill(
                            label = stringResource(
                                if (state.revokingAllWebSessions) {
                                    R.string.settings_suite_account_revoking
                                } else {
                                    R.string.settings_suite_account_revoke_all
                                },
                            ),
                            danger = true,
                            enabled = !busy,
                            onClick = viewModel::revokeAllWebSessions,
                        )
                    }
                }
                if (snapshot.webSessionsPendingRevokeNotice) {
                    val noticeShape = RoundedCornerShape(12.dp)
                    Surface(
                        color = colors.dangerSurface,
                        shape = noticeShape,
                        modifier = Modifier
                            .fillMaxWidth()
                            .border(GoatLayout.BorderWidth, colors.dangerBorder, noticeShape),
                    ) {
                        Text(
                            localizedSettingsText("Revocation queued: waiting for host acknowledgement; session will stop at expiry at latest."),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.danger,
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                        )
                    }
                }
                state.webSessionNotice?.let { notice ->
                    val noticeShape = RoundedCornerShape(12.dp)
                    Surface(
                        color = colors.screen,
                        shape = noticeShape,
                        modifier = Modifier
                            .fillMaxWidth()
                            .border(GoatLayout.BorderWidth, colors.border, noticeShape),
                    ) {
                        Text(
                            localizedSettingsText(notice),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foreground,
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                        )
                    }
                }
                snapshot.webSessionsError?.let { errorMsg ->
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            localizedSettingsText(errorMsg.ifBlank { "Could not load active web sessions." }),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.danger,
                        )
                        AccountBorderedActionPill(
                            label = stringResource(R.string.settings_suite_retry),
                            danger = false,
                            enabled = !busy,
                            onClick = viewModel::refreshAccountStatus,
                        )
                    }
                }
                when {
                    snapshot.webSessionsLoading && sessions.isEmpty() -> Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp, color = colors.foregroundMuted)
                        Text(localizedSettingsText("Checking active web sessions\u2026"), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                    // After a failed load the list is unknown, which is not the same as empty.
                    sessions.isEmpty() && snapshot.webSessionsError != null -> Unit
                    sessions.isEmpty() -> Text(
                        stringResource(R.string.settings_suite_account_no_web_sessions),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    else -> Column {
                        sessions.forEach { session ->
                            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                            val revoking = state.revokingWebSessionId == session.sessionId
                            val unnamedBrowser = localizedSettingsText("Temporary browser")
                            val browser = listOfNotNull(session.browserLabel, session.ipRegion)
                                .filter { it.isNotBlank() }
                                .joinToString(" \u00b7 ")
                                .ifBlank { unnamedBrowser }
                            val status = localizedSettingsText(if (session.connected) "Connected" else "Idle") + " \u00b7 " +
                                localizedSettingsText(session.remainingLabel)
                            Row(
                                Modifier.fillMaxWidth().padding(vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(
                                        session.origin,
                                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                        color = colors.foreground,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    Text(browser, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    Text(
                                        status,
                                        style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
                                        color = colors.foregroundMuted,
                                    )
                                }
                                AccountBorderedActionPill(
                                    label = stringResource(
                                        if (revoking) R.string.settings_suite_account_revoking else R.string.settings_suite_account_revoke,
                                    ),
                                    danger = true,
                                    enabled = !busy,
                                    onClick = { viewModel.revokeWebSession(session.sessionId) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
    // Keeps periodic tick active when sessions are displayed.
    if (tickCount < 0L) Unit
}

/**
 * Paired phones & mesh computers 1-tap revocation section matching RN MeshDevicesRevokeSection.tsx:154-257.
 */
@Composable
internal fun MeshDevicesRevokeCard(
    snapshot: SettingsSuiteSnapshot,
    state: SettingsSuiteUiState,
    viewModel: SettingsSuiteViewModel,
) {
    val colors = GoatTheme.colors
    val active = snapshot.devices.filter { !it.isCurrent && !it.revoked }
    val ordered = active.filter { it.isMeshComputer } + active.filter { !it.isMeshComputer }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            stringResource(R.string.settings_suite_account_paired_devices),
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        val cardShape = RoundedCornerShape(GoatRadius.Card)
        Surface(
            color = colors.card,
            shape = cardShape,
            modifier = Modifier
                .fillMaxWidth()
                .border(GoatLayout.BorderWidth, colors.border, cardShape),
        ) {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    stringResource(R.string.settings_suite_account_paired_devices_footer),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                state.deviceRevokeNotice?.let { notice ->
                    val noticeShape = RoundedCornerShape(12.dp)
                    Surface(
                        color = colors.screen,
                        shape = noticeShape,
                        modifier = Modifier
                            .fillMaxWidth()
                            .border(GoatLayout.BorderWidth, colors.border, noticeShape),
                    ) {
                        Text(
                            localizedSettingsText(notice),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foreground,
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                        )
                    }
                }
                if (ordered.isEmpty()) {
                    Text(
                        stringResource(R.string.settings_suite_account_no_devices),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                } else {
                    Column {
                        ordered.forEach { device ->
                            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                            val revoking = state.revokingDeviceId == device.id
                            Row(
                                Modifier.fillMaxWidth().padding(vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(
                                        device.displayName,
                                        style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                                        color = colors.foreground,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    val subtitle = device.subtitle().split(" \u00b7 ").map { localizedSettingsText(it) }.joinToString(" \u00b7 ")
                                    Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                }
                                AccountBorderedActionPill(
                                    label = localizedSettingsText(if (revoking) "Revoking\u2026" else "Revoke"),
                                    danger = true,
                                    enabled = state.revokingDeviceId == null,
                                    onClick = { viewModel.request(SettingsConfirmation.RevokeDevice(device.id, device.displayName)) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AccountBorderedActionPill(
    label: String,
    danger: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val pillShape = RoundedCornerShape(12.dp)
    Surface(
        color = colors.card,
        shape = pillShape,
        modifier = Modifier
            .heightIn(min = 40.dp)
            .border(GoatLayout.BorderWidth, if (danger) colors.dangerBorder else colors.border, pillShape)
            .alpha(if (enabled) 1f else 0.45f)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick),
    ) {
        Box(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelLarge,
                color = if (danger) colors.danger else colors.foreground,
            )
        }
    }
}
