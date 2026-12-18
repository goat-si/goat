package si.goat.mobile.ui.features.pairing

import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.ConnectionRouteKind
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.HostConnectionSummary
import si.goat.mobile.core.PairingInputMode
import si.goat.mobile.core.PairingState
import si.goat.mobile.core.PenChannel

/**
 * Presentation state for the Pairing & Host Connection flow.
 *
 * Security invariant: [rawInput] lives strictly in memory inside [PairingViewModel] and is NEVER
 * serialized to Android `SavedStateHandle` or `rememberSaveable` Bundles.
 */
data class PairingUiState(
    val penChannel: PenChannel = PenChannel.RELEASE,
    val inputMode: PairingInputMode = PairingInputMode.PAIRING_URL,
    val rawInput: String = "",
    val isSubmitting: Boolean = false,
    val showHostSwitcherSheet: Boolean = false,
    val feedbackMessage: String? = null,
    val feedbackIsError: Boolean = false,
    val connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
    val pairingState: PairingState = PairingState.Ready,
    val hosts: List<HostConnectionSummary> = emptyList(),
    val activeHost: HostConnectionSummary? = null,
    val cutoverState: CutoverMigrationState = CutoverMigrationState.Pending,
    val isPreviewDemoActive: Boolean = false,
) {
    val routeKind: ConnectionRouteKind
        get() = when (val conn = connectionState) {
            is CoreConnectionState.Connected -> conn.routeKind
            else -> activeHost?.routeKind ?: ConnectionRouteKind.OFFLINE
        }

    val routeStatusHeadline: String
        get() = when (val conn = connectionState) {
            is CoreConnectionState.Connected -> "${conn.environmentName} · ${conn.routeKind.label}"
            is CoreConnectionState.Connecting -> "Connecting to ${conn.targetLabel}"
            is CoreConnectionState.Reconnecting -> "Reconnecting to ${conn.targetLabel} (attempt ${conn.attempt})"
            is CoreConnectionState.AuthExpired -> "Session expired on ${conn.environmentName}"
            is CoreConnectionState.Error -> "Connection error"
            is CoreConnectionState.Unbound -> "Core runtime unbound"
            CoreConnectionState.Disconnected -> "Offline · No active host"
        }

    val routeStatusDetail: String
        get() = when (val conn = connectionState) {
            is CoreConnectionState.Connected -> {
                val latency = conn.latencyMs?.let { " · ${it}ms" }.orEmpty()
                "${conn.transportLabel}$latency"
            }
            is CoreConnectionState.Connecting -> "Negotiating encrypted transport..."
            is CoreConnectionState.Reconnecting -> "Retrying direct LAN, Tailscale, and Pen relay routes."
            is CoreConnectionState.AuthExpired -> conn.message
            is CoreConnectionState.Error -> conn.message
            is CoreConnectionState.Unbound -> conn.reason
            CoreConnectionState.Disconnected -> "Pair a host or reconnect a saved machine."
        }

    val showsCutoverBanner: Boolean
        get() = when (cutoverState) {
            is CutoverMigrationState.Running,
            is CutoverMigrationState.Incomplete,
            is CutoverMigrationState.Failed,
            -> true
            is CutoverMigrationState.Completed -> cutoverState.report.migratedKeys.isNotEmpty()
            CutoverMigrationState.Pending,
            CutoverMigrationState.NoLegacyData,
            -> false
        }
}
