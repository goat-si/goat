package si.goat.mobile.features.settings.machines

import androidx.annotation.StringRes
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Bolt
import androidx.compose.material.icons.outlined.Cloud
import androidx.compose.material.icons.outlined.Hub
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.WifiOff
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

/** Words for the direct connection cards (apps/mobile/src/features/settings/DirectConnectionView.tsx:63-160). */
@StringRes
internal fun directDiagnosisTitle(kind: DirectDiagnosisKind?): Int = when (kind) {
    DirectDiagnosisKind.DIRECT -> R.string.b22_direct_title_direct
    DirectDiagnosisKind.RELAY_ONLY -> R.string.b22_direct_title_relay
    DirectDiagnosisKind.TAILNET_UNREACHABLE -> R.string.b22_direct_title_tailnet
    DirectDiagnosisKind.AUTH_MISMATCH -> R.string.b22_direct_title_auth
    DirectDiagnosisKind.OFFLINE -> R.string.b22_direct_title_offline
    null -> R.string.b22_direct_title_checking
}

internal fun directDiagnosisIcon(kind: DirectDiagnosisKind?): ImageVector = when (kind) {
    DirectDiagnosisKind.DIRECT -> Icons.Outlined.Bolt
    DirectDiagnosisKind.RELAY_ONLY -> Icons.Outlined.Cloud
    DirectDiagnosisKind.TAILNET_UNREACHABLE -> Icons.Outlined.Hub
    DirectDiagnosisKind.AUTH_MISMATCH -> Icons.Outlined.Lock
    DirectDiagnosisKind.OFFLINE -> Icons.Outlined.WifiOff
    null -> Icons.Outlined.Refresh
}

@StringRes
internal fun directDiagnosisAdvice(reason: DirectDiagnosisReason): Int = when (reason) {
    DirectDiagnosisReason.DIRECT -> R.string.b22_direct_reason_direct
    DirectDiagnosisReason.NO_CANDIDATES -> R.string.b22_direct_reason_no_candidates
    DirectDiagnosisReason.HOST_OFF -> R.string.b22_direct_reason_host_off
    DirectDiagnosisReason.PHONE_TAILNET_OFF -> R.string.b22_direct_reason_phone_tailnet_off
    DirectDiagnosisReason.RELAY_FIRST -> R.string.b22_direct_reason_relay_first
    DirectDiagnosisReason.MACHINE_SILENT -> R.string.b22_direct_reason_machine_silent
    DirectDiagnosisReason.NOT_LISTED -> R.string.b22_direct_reason_not_listed
    DirectDiagnosisReason.NOT_ADMITTED -> R.string.b22_direct_reason_not_admitted
    DirectDiagnosisReason.GOAT_NOT_RUNNING -> R.string.b22_direct_reason_goat_not_running
    DirectDiagnosisReason.PHONE_OFFLINE -> R.string.b22_direct_reason_phone_offline
    DirectDiagnosisReason.MACHINE_OFFLINE -> R.string.b22_direct_reason_machine_offline
    DirectDiagnosisReason.MACHINE_UNREACHABLE -> R.string.b22_direct_reason_machine_unreachable
}

@StringRes
internal fun zeroDirectCauseText(cause: ZeroDirectCause): Int = when (cause) {
    ZeroDirectCause.LAN_MODE_OFF -> R.string.b22_direct_cause_lan_mode_off
    ZeroDirectCause.PERMISSION_DENIED -> R.string.b22_direct_cause_permission_denied
    ZeroDirectCause.MDNS_NOT_FOUND -> R.string.b22_direct_cause_mdns_not_found
    ZeroDirectCause.TIMEOUT -> R.string.b22_direct_cause_timeout
}

@StringRes
internal fun directModeLabel(mode: EnvironmentDirectMode): Int = when (mode) {
    EnvironmentDirectMode.OFF -> R.string.b22_direct_mode_off
    EnvironmentDirectMode.TAILNET -> R.string.b22_direct_mode_tailnet
    EnvironmentDirectMode.LAN_AND_TAILNET -> R.string.b22_direct_mode_lan
}

@Composable
internal fun directModeNoteText(note: DirectModeNote, machine: String): String = when (note) {
    DirectModeNote.RelayOnly -> stringResource(R.string.b22_direct_note_relay_only)
    DirectModeNote.Relayless -> stringResource(R.string.b22_direct_note_relayless)
    DirectModeNote.Leased -> stringResource(R.string.b22_direct_note_leased, machine)
    is DirectModeNote.Failed -> stringResource(R.string.b22_direct_note_failed, note.message)
    is DirectModeNote.Listening -> stringResource(R.string.b22_direct_note_listening, note.address)
}

@Composable
internal fun environmentUpdateProblemText(problem: EnvironmentUpdateProblem, machine: String): String {
    val known = when (problem.reason) {
        EnvironmentUpdateProblemReason.HOST_TOO_OLD -> R.string.b22_update_host_too_old
        EnvironmentUpdateProblemReason.RELAY_SLOW -> R.string.b22_update_relay_slow
        EnvironmentUpdateProblemReason.NO_ANSWER -> R.string.b22_update_no_answer
        EnvironmentUpdateProblemReason.STILL_CHECKING -> R.string.b22_update_still_checking
        EnvironmentUpdateProblemReason.UNREACHABLE -> R.string.b22_update_unreachable
        EnvironmentUpdateProblemReason.UPDATE_ON_MACHINE -> R.string.b22_update_on_machine
        null -> return problem.message?.takeIf { it.isNotBlank() } ?: stringResource(R.string.b22_update_check_error)
    }
    return stringResource(known, machine)
}
