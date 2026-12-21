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
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.pairing.pairing.PairingDiagnosis
import si.goat.mobile.features.pairing.pairing.PairingDiagnosticStepId
import si.goat.mobile.features.pairing.pairing.PairingDiagnosticStepState
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Step title matching RN `pairingDiagnosticStepTitle` (`pairingDiagnosticsCopy.ts:4-17`).
 */
fun pairingDiagnosticStepTitle(
    id: PairingDiagnosticStepId,
    tailnet: Boolean,
): String = when (id) {
    PairingDiagnosticStepId.NETWORK -> if (tailnet) "Tailscale" else "Network"
    PairingDiagnosticStepId.HUB -> "Hub responds"
    PairingDiagnosticStepId.TOKEN -> "Pairing code"
}

/**
 * Failure guidance copy matching RN `pairingDiagnosticsCopy` (`pairingDiagnosticsCopy.ts:26-61`),
 * Android branch (`isIos = false`).
 */
fun pairingDiagnosticsCopy(
    diagnosis: PairingDiagnosis,
    errorMessage: String,
): String = when (diagnosis.failedStep) {
    PairingDiagnosticStepId.NETWORK -> when {
        diagnosis.offline ->
            "This phone is offline. Connect to Wi\u2011Fi or cellular, then try again."
        diagnosis.tailnet ->
            "Can't reach the hub over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the hub. If it is on, check the hub is awake."
        else ->
            "Can't reach this address. Check the phone is on the same network as the hub, or use the hub's Tailscale QR code."
    }
    PairingDiagnosticStepId.HUB ->
        "The address answered, but not as a GOAT hub this app can use. Check the address and that GOAT on the hub is up to date."
    PairingDiagnosticStepId.TOKEN ->
        "The hub rejected the pairing code. It may be used or expired. Show a new QR code on the hub and scan again."
    null -> errorMessage
}

private fun stepStateAccessibilityLabel(state: PairingDiagnosticStepState): String = when (state) {
    PairingDiagnosticStepState.PASSED -> "Passed"
    PairingDiagnosticStepState.FAILED -> "Failed"
    PairingDiagnosticStepState.UNCHECKED -> "Not checked"
}

/**
 * Step-by-step hub pairing diagnostics card.
 *
 * Ports `apps/mobile/src/features/connection/PairingDiagnostics.tsx` (Android branch: no iOS
 * Local Network Settings button).
 */
@Composable
fun PairingDiagnosticsCard(
    diagnosis: PairingDiagnosis,
    errorMessage: String,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    PairingCard(
        modifier = modifier.semantics { liveRegion = LiveRegionMode.Polite },
        contentPadding = PaddingValues(0.dp),
        verticalSpacing = 0.dp,
    ) {
        diagnosis.steps.forEachIndexed { index, step ->
            key(step.id) {
                if (index > 0) {
                    PairingRowDivider()
                }
                val icon = when (step.state) {
                    PairingDiagnosticStepState.PASSED -> Icons.Rounded.CheckCircle
                    PairingDiagnosticStepState.FAILED -> Icons.Rounded.Cancel
                    PairingDiagnosticStepState.UNCHECKED -> Icons.Rounded.RadioButtonUnchecked
                }
                val tint = if (step.state == PairingDiagnosticStepState.FAILED) {
                    colors.danger
                } else {
                    colors.foregroundMuted
                }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 52.dp)
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.Top,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Icon(
                        imageVector = icon,
                        contentDescription = stepStateAccessibilityLabel(step.state),
                        tint = tint,
                        modifier = Modifier.size(22.dp),
                    )
                    Column(
                        modifier = Modifier.weight(1f),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = pairingDiagnosticStepTitle(step.id, diagnosis.tailnet),
                            style = PairingText.base,
                            color = colors.foreground,
                        )
                        if (step.state == PairingDiagnosticStepState.FAILED) {
                            Text(
                                text = pairingDiagnosticsCopy(diagnosis, errorMessage),
                                style = PairingText.sm,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            }
        }
    }
}
