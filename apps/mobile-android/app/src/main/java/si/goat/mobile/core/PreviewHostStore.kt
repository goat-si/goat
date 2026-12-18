package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import java.util.concurrent.atomic.AtomicInteger

/**
 * In-memory pairing and multi-host connection reducer backing [PreviewGoatCoreClient].
 */
internal class PreviewHostStore(
    private val penChannel: PenChannel,
    private val sequence: AtomicInteger,
    private val workspace: MutableStateFlow<WorkspaceSnapshot>,
    private val pairingState: MutableStateFlow<PairingState>,
    private val onOfflineChanged: (Boolean) -> Unit,
) {
    fun setOfflineMode(offline: Boolean) {
        workspace.update { current ->
            val activeHost = current.hosts.firstOrNull { it.isActive }
            val nextConnection = if (offline) {
                CoreConnectionState.Disconnected
            } else if (activeHost != null) {
                CoreConnectionState.Connected(
                    environmentId = activeHost.id,
                    environmentName = activeHost.name,
                    transportLabel = activeHost.endpointSummary,
                    routeKind = activeHost.routeKind,
                    latencyMs = activeHost.latencyMs,
                )
            } else {
                CoreConnectionState.Disconnected
            }
            current.copy(isOffline = offline, connectionState = nextConnection)
        }
        onOfflineChanged(offline)
    }

    fun simulateConnectionState(state: CoreConnectionState) {
        val offline = state is CoreConnectionState.Disconnected ||
            state is CoreConnectionState.Reconnecting ||
            state is CoreConnectionState.Error
        workspace.update { current ->
            current.copy(connectionState = state, isOffline = offline)
        }
        onOfflineChanged(offline)
        if (state is CoreConnectionState.AuthExpired) {
            pairingState.value = PairingState.AuthExpired(state.environmentName, state.message)
        }
    }

    fun submitPairingLink(rawLink: String): CoreActionResult {
        val trimmed = rawLink.trim()
        if (trimmed.isEmpty()) {
            pairingState.value = PairingState.Failed("Enter a GOAT 2 pairing link or code.")
            return CoreActionResult.Rejected("Enter a GOAT 2 pairing link or code.")
        }
        val isSupportedUrl = trimmed.startsWith("goat2://pair") ||
            trimmed.startsWith("goat2-native://pair") ||
            trimmed.startsWith("goat2-native-dev://pair") ||
            trimmed.startsWith("https://pair.goat.si/")
        val isManualCode = trimmed.matches(Regex("^[A-Za-z0-9_-]{6,64}$"))
        if (!isSupportedUrl && !isManualCode) {
            val message = "Unrecognized pairing payload. Paste a GOAT 2 pairing URL or 6+ character code."
            pairingState.value = PairingState.Failed(message)
            return CoreActionResult.Rejected(message)
        }

        val route = when {
            trimmed.contains("lan", ignoreCase = true) -> ConnectionRouteKind.DIRECT_LAN
            trimmed.contains("tailscale", ignoreCase = true) -> ConnectionRouteKind.TAILSCALE
            else -> ConnectionRouteKind.PEN_RELAY
        }
        val hostNumber = sequence.incrementAndGet()
        val hostName = "Paired Host #$hostNumber"
        val hostId = "host-paired-$hostNumber"
        val newHost = HostConnectionSummary(
            id = hostId,
            name = hostName,
            routeKind = route,
            endpointSummary = "${route.label} · ${penChannel.wireName}",
            isActive = true,
            isOnline = true,
            latencyMs = when (route) {
                ConnectionRouteKind.DIRECT_LAN -> 6
                ConnectionRouteKind.TAILSCALE -> 24
                else -> 58
            },
            activeBotCount = 1,
            activeThreadCount = 1,
        )
        workspace.update { current ->
            current.copy(
                connectionState = CoreConnectionState.Connected(
                    environmentId = hostId,
                    environmentName = hostName,
                    transportLabel = newHost.endpointSummary,
                    routeKind = route,
                    latencyMs = newHost.latencyMs,
                ),
                activeEnvironmentName = hostName,
                hosts = current.hosts.map { it.copy(isActive = false) } + newHost,
                isOffline = false,
            )
        }
        onOfflineChanged(false)
        pairingState.value = PairingState.Paired(environmentName = hostName, routeKind = route)
        return CoreActionResult.Accepted
    }

    fun switchActiveHost(hostId: String): CoreActionResult {
        val target = workspace.value.hosts.find { it.id == hostId }
            ?: return CoreActionResult.Rejected("Host not found.")
        workspace.update { current ->
            val nextState = when {
                target.authExpired -> CoreConnectionState.AuthExpired(
                    environmentName = target.name,
                    message = "Host pairing token expired. Re-pair to resume live updates.",
                )
                !target.isOnline -> CoreConnectionState.Disconnected
                else -> CoreConnectionState.Connected(
                    environmentId = target.id,
                    environmentName = target.name,
                    transportLabel = target.endpointSummary,
                    routeKind = target.routeKind,
                    latencyMs = target.latencyMs,
                )
            }
            current.copy(
                connectionState = nextState,
                activeEnvironmentName = target.name,
                hosts = current.hosts.map { it.copy(isActive = it.id == hostId) },
                isOffline = !target.isOnline,
            )
        }
        onOfflineChanged(!target.isOnline)
        pairingState.value = if (target.authExpired) {
            PairingState.AuthExpired(target.name, "Session expired on ${target.name}.")
        } else {
            PairingState.Paired(target.name, target.routeKind)
        }
        return CoreActionResult.Accepted
    }

    fun reconnectActiveHost(): CoreActionResult {
        val active = workspace.value.hosts.firstOrNull { it.isActive }
            ?: return CoreActionResult.Rejected("No paired host selected.")
        if (active.authExpired) {
            return CoreActionResult.Rejected("Authorization expired; submit a fresh pairing link.")
        }
        workspace.update { current ->
            current.copy(
                hosts = current.hosts.map { host ->
                    if (host.id == active.id) host.copy(isOnline = true) else host
                },
            )
        }
        setOfflineMode(false)
        return CoreActionResult.Accepted
    }

    fun disconnectHost(hostId: String): CoreActionResult {
        val target = workspace.value.hosts.find { it.id == hostId }
            ?: return CoreActionResult.Rejected("Host not found.")
        workspace.update { current ->
            val hosts = current.hosts.map {
                if (it.id == hostId) it.copy(isOnline = false) else it
            }
            val nextConnection = if (target.isActive) CoreConnectionState.Disconnected else current.connectionState
            current.copy(
                hosts = hosts,
                connectionState = nextConnection,
                isOffline = target.isActive || current.isOffline,
            )
        }
        if (target.isActive) onOfflineChanged(true)
        return CoreActionResult.Accepted
    }

    fun removeHost(hostId: String): CoreActionResult {
        if (workspace.value.hosts.none { it.id == hostId }) {
            return CoreActionResult.Rejected("Host not found.")
        }
        workspace.update { current ->
            val remaining = current.hosts.filterNot { it.id == hostId }
            val nextActive = remaining.firstOrNull()
            val normalized = remaining.mapIndexed { idx, host -> host.copy(isActive = idx == 0) }
            val nextConn = if (nextActive == null) {
                CoreConnectionState.Disconnected
            } else {
                CoreConnectionState.Connected(
                    environmentId = nextActive.id,
                    environmentName = nextActive.name,
                    transportLabel = nextActive.endpointSummary,
                    routeKind = nextActive.routeKind,
                    latencyMs = nextActive.latencyMs,
                )
            }
            current.copy(
                hosts = normalized,
                activeEnvironmentName = nextActive?.name,
                connectionState = nextConn,
            )
        }
        if (workspace.value.hosts.isEmpty()) {
            pairingState.value = PairingState.Ready
        }
        return CoreActionResult.Accepted
    }
}
