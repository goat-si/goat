package si.goat.mobile.features.pairing.flow

import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.features.pairing.pairing.PAIRING_DAMAGED_COPY
import si.goat.mobile.features.pairing.pairing.PAIRING_EXPIRED_COPY
import si.goat.mobile.features.pairing.pairing.PAIRING_GOAT_NOT_RUNNING_COPY
import si.goat.mobile.features.pairing.pairing.PAIRING_NETWORK_UNREACHABLE_COPY
import si.goat.mobile.features.pairing.pairing.PAIRING_REFUSED_COPY
import si.goat.mobile.features.pairing.pairing.PAIRING_RELAY_LIMIT_COPY
import si.goat.mobile.features.pairing.pairing.PAIRING_RELAY_NOT_ALLOWED_COPY
import si.goat.mobile.features.pairing.pairing.PAIRING_TAILNET_UNREACHABLE_COPY
import si.goat.mobile.features.pairing.pairing.PairingDiagnosis
import si.goat.mobile.features.pairing.pairing.PairingDiagnosticStepId
import si.goat.mobile.features.pairing.pairing.PairingDiagnosticStepState
import si.goat.mobile.designsystem.l10n.appCopy

/** The pairing state keeps English sentences, and the screen shows them in the person's language. */
private val PAIRING_FAILURE_TEXT: Map<String, Int> = mapOf(
    PAIRING_EXPIRED_COPY to R.string.b22_pairing_expired,
    PAIRING_RELAY_NOT_ALLOWED_COPY to R.string.b22_pairing_relay_not_allowed,
    PAIRING_DAMAGED_COPY to R.string.b22_pairing_damaged,
    PAIRING_REFUSED_COPY to R.string.b22_pairing_refused,
    PAIRING_TAILNET_UNREACHABLE_COPY to R.string.b22_pairing_tailnet_unreachable,
    PAIRING_NETWORK_UNREACHABLE_COPY to R.string.b22_pairing_network_unreachable,
    PAIRING_GOAT_NOT_RUNNING_COPY to R.string.b22_pairing_goat_not_running,
    PAIRING_RELAY_LIMIT_COPY to R.string.b22_pairing_relay_limit,
)

@Composable
internal fun localizedPairingFailure(message: String): String = PAIRING_FAILURE_TEXT[message]?.let { stringResource(it) } ?: appCopy().message(message)

@StringRes
internal fun pairingStepTitleRes(id: PairingDiagnosticStepId, tailnet: Boolean): Int = when (id) {
    PairingDiagnosticStepId.NETWORK -> if (tailnet) R.string.b22_pairing_step_tailscale else R.string.b22_pairing_step_network
    PairingDiagnosticStepId.HUB -> R.string.b22_pairing_step_hub
    PairingDiagnosticStepId.TOKEN -> R.string.b22_pairing_step_code
}

@StringRes
internal fun pairingStepStateRes(state: PairingDiagnosticStepState): Int = when (state) {
    PairingDiagnosticStepState.PASSED -> R.string.b22_pairing_state_passed
    PairingDiagnosticStepState.FAILED -> R.string.b22_pairing_state_failed
    PairingDiagnosticStepState.UNCHECKED -> R.string.b22_pairing_state_unchecked
}

/** The advice under the failed step, or null when the failure names no step. */
@StringRes
internal fun pairingAdviceRes(diagnosis: PairingDiagnosis): Int? = when (diagnosis.failedStep) {
    PairingDiagnosticStepId.NETWORK -> when {
        diagnosis.offline -> R.string.b22_pairing_advice_offline
        diagnosis.tailnet -> R.string.b22_pairing_advice_tailnet
        else -> R.string.b22_pairing_advice_network
    }
    PairingDiagnosticStepId.HUB -> R.string.b22_pairing_advice_hub
    PairingDiagnosticStepId.TOKEN -> R.string.b22_pairing_advice_code
    null -> null
}
