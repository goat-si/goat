package si.goat.mobile.features.pairing.flow

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.DesktopWindows
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.pairing.pairing.PenMachine
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.l10n.appCopy

private data class MachineSubtitle(
    val text: String,
    val needsIdentityRetry: Boolean,
    val isRefused: Boolean,
)

private fun formatMachineSubtitle(
    machine: PenMachine,
    relayCount: Int,
): MachineSubtitle {
    if (machine.refusedAtEpochMs != null) {
        return MachineSubtitle(
            text = "Removed on machine · scan QR to pair again",
            needsIdentityRetry = false,
            isRefused = true,
        )
    }
    if (machine.environmentId.isNullOrEmpty() || machine.label.isNullOrEmpty()) {
        return MachineSubtitle(
            text = "Completing setup…",
            needsIdentityRetry = true,
            isRefused = false,
        )
    }
    val relaySuffix = when (relayCount) {
        0 -> "Tailscale or same network"
        1 -> "1 relay"
        else -> "$relayCount relays"
    }
    return MachineSubtitle(
        text = "Paired · $relaySuffix",
        needsIdentityRetry = false,
        isRefused = false,
    )
}

/**
 * Paired Pen machines list section with loading, error, identity-retry, and refused states.
 *
 * Ports `PairedPenMachinesSection` from `apps/mobile/src/features/connection/PairingViewCard.tsx`.
 */
@Composable
fun PairedPenMachinesSection(
    machines: List<PenMachine>,
    loading: Boolean = false,
    error: String? = null,
    retrying: Boolean = false,
    onRetryIdentity: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    if (!loading && error.isNullOrEmpty() && machines.isEmpty()) {
        return
    }
    val colors = GoatTheme.colors
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        PairingSectionLabel(text = tr("Paired machines"))
        if (loading && machines.isEmpty()) {
            PairingCard(
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 14.dp),
                verticalSpacing = 0.dp,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    CircularProgressIndicator(
                        strokeWidth = 2.dp,
                        color = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        text = tr("Loading paired machines…"),
                        style = PairingText.sm,
                        color = colors.foregroundMuted,
                    )
                }
            }
        }
        if (machines.isNotEmpty()) {
            PairingCard(
                contentPadding = PaddingValues(0.dp),
                verticalSpacing = 0.dp,
            ) {
                machines.forEachIndexed { index, machine ->
                    key(machine.nodeId) {
                        if (index > 0) {
                            PairingRowDivider()
                        }
                        val status = formatMachineSubtitle(
                            machine = machine,
                            relayCount = machine.relays.size,
                        )
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 56.dp)
                                .padding(horizontal = 16.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Row(
                                modifier = Modifier.weight(1f),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.DesktopWindows,
                                    contentDescription = null,
                                    tint = if (status.isRefused) colors.danger else colors.foregroundMuted,
                                    modifier = Modifier.size(20.dp),
                                )
                                Column(
                                    modifier = Modifier.weight(1f),
                                    verticalArrangement = Arrangement.spacedBy(2.dp),
                                ) {
                                    Text(
                                        text = machine.label?.takeIf { it.isNotEmpty() } ?: machine.nodeId,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        style = PairingText.base,
                                        color = colors.foreground,
                                    )
                                    Text(
                                        text = tr(status.text),
                                        style = PairingText.sm,
                                        color = if (status.isRefused) colors.danger else colors.foregroundMuted,
                                    )
                                }
                            }
                            if (status.needsIdentityRetry && onRetryIdentity != null) {
                                PairingPill(
                                    label = if (retrying) tr("Retrying…") else tr("Retry"),
                                    onClick = onRetryIdentity,
                                    tone = PairingPillTone.Secondary,
                                    enabled = !retrying,
                                )
                            }
                        }
                    }
                }
            }
        }
        if (!error.isNullOrEmpty()) {
            PairingCaption(
                text = tr.message(error),
                color = colors.danger,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
    }
}
