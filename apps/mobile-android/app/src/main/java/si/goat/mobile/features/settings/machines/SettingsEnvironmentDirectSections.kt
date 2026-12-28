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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Bolt
import androidx.compose.material.icons.outlined.DeleteOutline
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.settings.localizedSettingsText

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
    val kind = direct.diagnosis?.kind
    // A probe helps only while the relay carries the session and there is an address to dial (DirectConnectionSection.tsx:204).
    val canTryDirect = detail.connected && kind != DirectDiagnosisKind.DIRECT && direct.savedAddresses.isNotEmpty()
    val tryingDirect = state.pendingAction == "direct-probe"

    DetailSectionCard(localizedSettingsText("Direct connection")) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = directDiagnosisIcon(kind),
                    contentDescription = null,
                    tint = if (kind == DirectDiagnosisKind.AUTH_MISMATCH) colors.danger else colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
                Text(
                    text = stringResource(directDiagnosisTitle(kind)),
                    style = MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp, fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
            }
            direct.diagnosis?.let { diagnosis ->
                Text(
                    text = stringResource(directDiagnosisAdvice(diagnosis.reason), detail.label),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            direct.zeroDirectCause?.let { cause ->
                Text(
                    text = stringResource(zeroDirectCauseText(cause), detail.label),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
                GoatSelectionContainer {
                    Text(
                        text = stringResource(R.string.b22_direct_cause_code, cause.code),
                        style = GoatTokens.MonoStyle,
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (detail.connected && kind != null) {
                val path = if (kind == DirectDiagnosisKind.DIRECT) R.string.b22_direct_path_direct else R.string.b22_direct_path_relay
                Text(
                    text = stringResource(R.string.b22_direct_active_path, stringResource(path)),
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                )
            }
            if (direct.relays.isNotEmpty()) {
                GoatSelectionContainer {
                    Text(
                        text = stringResource(R.string.b22_direct_relays, direct.relays.joinToString(", ")),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Surface(
                color = if (canTryDirect) colors.secondarySurface else colors.groupedCard,
                shape = RoundedCornerShape(12.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 44.dp)
                    .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(12.dp))
                    .clickable(enabled = canTryDirect && !tryingDirect, role = Role.Button) {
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
                        text = localizedSettingsText(if (tryingDirect) "Trying direct connection\u2026" else "Try direct connection"),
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
    DetailSectionCard(localizedSettingsText("This computer's direct mode")) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (!direct.modeReported) {
                Text(
                    text = stringResource(
                        if (detail.connected) R.string.b22_direct_mode_not_reported else R.string.b22_direct_mode_unknown,
                        detail.label,
                    ),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
                return@Column
            }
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
                                    text = stringResource(directModeLabel(mode)),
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
            val notes = direct.modeNotes.ifEmpty {
                listOfNotNull(
                    direct.listenerError?.takeIf { it.isNotBlank() }?.let(DirectModeNote::Failed)
                        ?: direct.listenerAddress?.takeIf { it.isNotBlank() }?.let(DirectModeNote::Listening),
                )
            }
            notes.forEach { note ->
                GoatSelectionContainer {
                    Text(
                        text = directModeNoteText(note, detail.label),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Text(
                text = stringResource(R.string.b22_direct_mode_change, detail.label),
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

    DetailSectionCard(localizedSettingsText("Direct addresses")) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (addresses.isEmpty()) {
                Text(
                    text = localizedSettingsText("No direct addresses saved on this phone yet."),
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
                            val origin = localizedSettingsText(if (entry.addedOnPhone) "Added on this phone" else "From pairing")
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
                                    contentDescription = localizedSettingsText("Remove ${entry.address}"),
                                    tint = colors.foregroundMuted,
                                )
                            }
                        }
                    }
                }
            }
            validationError?.let { err ->
                Text(localizedSettingsText(err), style = MaterialTheme.typography.bodySmall, color = colors.danger)
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it; validationError = null },
                    placeholder = { Text(localizedSettingsText("IP address or name.ts.net, with an optional port")) },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                )
                AutomationPillButton(
                    label = localizedSettingsText("Add"),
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
