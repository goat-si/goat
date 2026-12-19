package si.goat.mobile.ui.features.pairing

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Confirmation card shown when an incoming Pen pairing deep link opens the pairing route.
 *
 * Ports `apps/mobile/src/features/connection/IncomingPenLinkCard.tsx`. The caller inspects the
 * invite via `PairingHost.inspectPenInvite` and passes [machine], [inspecting], and [valid].
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun IncomingPenLinkCard(
    machine: String?,
    inspecting: Boolean,
    valid: Boolean,
    disabled: Boolean,
    onConfirm: () -> Unit,
    onCancel: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val resolvedMachine = machine?.takeIf { it.isNotEmpty() }
    val invalid = !valid || (!inspecting && resolvedMachine == null)
    val canConfirm = !invalid && !inspecting && resolvedMachine != null

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .background(colors.card)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            text = if (invalid) {
                "Invalid pairing link. Scan the QR code again."
            } else {
                "Pair with this machine?"
            },
            style = PairingText.baseSemibold,
            color = colors.foreground,
            modifier = Modifier.semantics { heading() },
        )
        if (canConfirm) {
            Text(
                text = "Unverified machine · $resolvedMachine",
                style = PairingText.sm,
                color = colors.foreground,
            )
            Text(
                text = "Continue only if you expected this invitation. Confirm the code on that machine before you approve.",
                style = PairingText.sm,
                color = colors.foregroundMuted,
            )
        }
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (canConfirm) {
                PairingPill(
                    label = "Continue pairing",
                    onClick = onConfirm,
                    tone = PairingPillTone.Primary,
                    enabled = !disabled,
                )
            }
            PairingPill(
                label = "Cancel",
                onClick = onCancel,
                tone = PairingPillTone.Secondary,
            )
        }
    }
}
