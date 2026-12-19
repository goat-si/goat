package si.goat.mobile.features.settingssuite

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Active web sessions", style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
        Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        "Temporary read-only browser logins approved from this phone.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.weight(1f),
                    )
                    if (sessions.isNotEmpty()) {
                        TextButton(onClick = viewModel::revokeAllWebSessions, enabled = !busy) {
                            Text(
                                if (state.revokingAllWebSessions) "Revoking\u2026" else "Revoke all",
                                color = colors.danger,
                            )
                        }
                    }
                }
                if (snapshot.webSessionsPendingRevokeNotice) {
                    Surface(color = colors.dangerSurface, shape = RoundedCornerShape(12.dp)) {
                        Text(
                            "Revocation queued: waiting for host acknowledgement; session will stop at expiry at latest.",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.danger,
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                        )
                    }
                }
                state.webSessionNotice?.let { notice ->
                    Surface(color = colors.groupedCard, shape = RoundedCornerShape(12.dp)) {
                        Text(
                            notice,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foreground,
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                        )
                    }
                }
                snapshot.webSessionsError?.let { errorMsg ->
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(
                            errorMsg.ifBlank { "Could not load active web sessions." },
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.danger,
                        )
                        TextButton(onClick = viewModel::refreshAccountStatus) { Text("Retry") }
                    }
                }
                when {
                    snapshot.webSessionsLoading && sessions.isEmpty() -> Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp, color = colors.foregroundMuted)
                        Text("Checking active web sessions\u2026", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                    sessions.isEmpty() -> Text(
                        "No active temporary web sessions.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    else -> Column {
                        sessions.forEachIndexed { index, session ->
                            if (index > 0) HorizontalDivider(color = colors.divider)
                            val revoking = state.revokingWebSessionId == session.sessionId
                            val browser = listOfNotNull(session.browserLabel, session.ipRegion)
                                .filter { it.isNotBlank() }
                                .joinToString(" \u00b7 ")
                                .ifBlank { "Temporary browser" }
                            val status = (if (session.connected) "Connected" else "Idle") + " \u00b7 " + session.remainingLabel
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
                                    Text(status, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                }
                                TextButton(
                                    onClick = { viewModel.revokeWebSession(session.sessionId) },
                                    enabled = !busy,
                                ) {
                                    Text(if (revoking) "Revoking\u2026" else "Revoke", color = colors.danger)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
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
        Text("Paired devices", style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
        Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    "1-tap revocation immediately removes a device and rotates account keys.",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                state.deviceRevokeNotice?.let { notice ->
                    Surface(color = colors.groupedCard, shape = RoundedCornerShape(12.dp)) {
                        Text(
                            notice,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foreground,
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                        )
                    }
                }
                if (ordered.isEmpty()) {
                    Text(
                        "No other paired phones or mesh computers listed.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                } else {
                    Column {
                        ordered.forEachIndexed { index, device ->
                            if (index > 0) HorizontalDivider(color = colors.divider)
                            val revoking = state.revokingDeviceId == device.id
                            Row(
                                Modifier.fillMaxWidth().padding(vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(device.displayName, style = MaterialTheme.typography.bodyMedium, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    Text(device.subtitle(), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                }
                                TextButton(
                                    onClick = { viewModel.request(SettingsConfirmation.RevokeDevice(device.id, device.displayName)) },
                                    enabled = state.revokingDeviceId == null,
                                ) {
                                    Text(if (revoking) "Revoking\u2026" else "Revoke", color = colors.danger)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
