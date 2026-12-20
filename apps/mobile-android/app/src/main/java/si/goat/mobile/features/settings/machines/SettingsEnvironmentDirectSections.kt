package si.goat.mobile.features.settings.machines

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Bolt
import androidx.compose.material.icons.outlined.Cloud
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.WifiOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.bot.AutomationPillButton

/**
 * Direct connection, computer's direct mode, and direct addresses cards matching
 * RN SettingsEnvironmentDetail--default-hub-relay.png and DirectConnectionView.tsx:177-335.
 */
@Composable
internal fun EnvironmentDirectConnectionSection(
    detail: EnvironmentDetailData,
    state: SettingsEnvironmentDetailUiState,
    viewModel: SettingsEnvironmentDetailViewModel,
) {
    val colors = GoatTheme.colors
    val direct = detail.directConnection
    val isDirect = direct.activePath.equals("Direct", ignoreCase = true)
    val statusIcon = when {
        !detail.connected -> Icons.Outlined.WifiOff
        isDirect -> Icons.Outlined.Bolt
        else -> Icons.Outlined.Cloud
    }
    val statusTitle = when {
        !detail.connected -> "Offline"
        isDirect -> "Direct connection"
        else -> "Through a relay"
    }
    val tryingDirect = state.pendingAction == "direct-probe"

    DetailSectionCard("Direct connection") {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = statusIcon,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
                Text(
                    text = statusTitle,
                    style = MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp, fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
            }
            if (!isDirect) {
                Text(
                    text = "${detail.label} gave this phone no direct address. Add a direct address below, or turn on direct connections on the computer.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
                Text(
                    text = "This phone did not find ${detail.label} on this network. Check that both are on the same Wi-Fi and that GOAT is open on ${detail.label}.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            } else {
                Text(
                    text = "Traffic between this phone and ${detail.label} travels directly over your local network or Tailnet.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            direct.causeCode?.takeIf { it.isNotBlank() }?.let { cause ->
                SelectionContainer {
                    Text(
                        text = "Cause: $cause",
                        style = GoatTokens.MonoStyle,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Text(
                text = "Active path: ${direct.activePath}",
                style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                color = colors.foreground,
            )
            if (direct.relays.isNotEmpty()) {
                SelectionContainer {
                    Text(
                        text = "Relays this phone dials: ${direct.relays.joinToString(", ")}",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Surface(
                color = if (detail.connected) colors.secondarySurface else colors.groupedCard,
                shape = RoundedCornerShape(12.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 44.dp)
                    .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(12.dp))
                    .clickable(enabled = detail.connected && !tryingDirect, role = Role.Button) {
                        viewModel.tryDirectConnection()
                    },
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.Center,
                ) {
                    if (tryingDirect) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                            color = colors.foreground,
                        )
                        Spacer(Modifier.width(8.dp))
                    } else {
                        Icon(
                            imageVector = Icons.Outlined.Bolt,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(6.dp))
                    }
                    Text(
                        text = if (tryingDirect) "Trying direct connection\u2026" else "Try direct connection",
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                    )
                }
            }
        }
    }
}

@Composable
internal fun EnvironmentDirectModeSection(
    detail: EnvironmentDetailData,
) {
    val colors = GoatTheme.colors
    val direct = detail.directConnection
    DetailSectionCard("This computer's direct mode") {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Surface(
                color = colors.screen,
                shape = RoundedCornerShape(12.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    EnvironmentDirectMode.entries.forEach { mode ->
                        val active = direct.directMode == mode
                        Surface(
                            color = if (active) colors.card else Color.Transparent,
                            shape = RoundedCornerShape(9.dp),
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(min = 44.dp)
                                .then(
                                    if (active) {
                                        Modifier.border(GoatLayout.HairlineWidth, colors.border, RoundedCornerShape(9.dp))
                                    } else {
                                        Modifier
                                    },
                                ),
                        ) {
                            Box(
                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 6.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    text = mode.label,
                                    style = MaterialTheme.typography.labelMedium.copy(
                                        fontWeight = if (active) FontWeight.SemiBold else FontWeight.Normal,
                                    ),
                                    color = if (active) colors.foreground else colors.foregroundMuted,
                                    textAlign = TextAlign.Center,
                                )
                            }
                        }
                    }
                }
            }
            direct.listenerError?.takeIf { it.isNotBlank() }?.let { err ->
                SelectionContainer {
                    Text(
                        text = err,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            } ?: direct.listenerAddress?.takeIf { it.isNotBlank() }?.let { addr ->
                Text(
                    text = "Listening on $addr",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            Text(
                text = "Change this on ${detail.label}: Settings \u203a Machines \u203a Direct connections.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
    }
}

@Composable
internal fun EnvironmentDirectAddressesSection(
    detail: EnvironmentDetailData,
    viewModel: SettingsEnvironmentDetailViewModel,
) {
    val colors = GoatTheme.colors
    val addresses = detail.directConnection.savedAddresses
    var draft by remember(detail.environmentId) { mutableStateOf("") }
    var validationError by remember(detail.environmentId) { mutableStateOf<String?>(null) }

    DetailSectionCard("Direct addresses") {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (addresses.isEmpty()) {
                Text(
                    text = "No direct addresses saved on this phone yet.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            } else {
                addresses.forEachIndexed { index, entry ->
                    if (index > 0) {
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(entry.address, style = GoatTokens.MonoStyle, color = colors.foreground)
                            val origin = if (entry.addedOnPhone) "Added on this phone" else "From pairing"
                            Text(
                                text = "${entry.networkLabel} \u00b7 $origin",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                        if (entry.addedOnPhone) {
                            IconButton(onClick = { viewModel.removeDirectAddress(entry.address) }) {
                                Icon(
                                    imageVector = Icons.Outlined.DeleteOutline,
                                    contentDescription = "Remove ${entry.address}",
                                    tint = colors.foregroundMuted,
                                )
                            }
                        }
                    }
                }
            }
            validationError?.let { err ->
                Text(err, style = MaterialTheme.typography.bodySmall, color = colors.danger)
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it; validationError = null },
                    placeholder = { Text("IP address or name.ts.net, with an optional port") },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                )
                AutomationPillButton(
                    label = "Add",
                    primary = true,
                    enabled = draft.trim().isNotEmpty(),
                    onClick = {
                        val err = viewModel.addDirectAddress(draft)
                        validationError = err
                        if (err == null) draft = ""
                    },
                )
            }
        }
    }
}
