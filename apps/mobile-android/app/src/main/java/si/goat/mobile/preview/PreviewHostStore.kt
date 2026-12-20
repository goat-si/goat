package si.goat.mobile.preview

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import java.net.URI
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.ParsedPairingPayload
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.models.WorkspaceSnapshot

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
            val updatedHosts = current.hosts.map { host ->
                if (host.isActive) host.copy(isOnline = !offline) else host
            }
            val activeHost = updatedHosts.firstOrNull { it.isActive }
            val nextConnection = deriveConnectionState(activeHost, forceOffline = offline)
            current.copy(
                hosts = updatedHosts,
                isOffline = offline || activeHost == null || !activeHost.isOnline,
                connectionState = nextConnection,
            )
        }
        onOfflineChanged(workspace.value.isOffline)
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
        val parsed = parsePairingPayload(trimmed)
        if (parsed == null) {
            val message = "Unrecognized pairing payload. Paste a valid GOAT 2 pairing URL or 6+ character code."
            pairingState.value = PairingState.Failed(message)
            return CoreActionResult.Rejected(message)
        }

        val route = parsed.routeKind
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
                connectionState = deriveConnectionState(newHost),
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
            val updatedHosts = current.hosts.map { it.copy(isActive = it.id == hostId) }
            val nextActive = updatedHosts.first { it.id == hostId }
            current.copy(
                connectionState = deriveConnectionState(nextActive),
                activeEnvironmentName = nextActive.name,
                hosts = updatedHosts,
                isOffline = !nextActive.isOnline,
            )
        }
        syncDerivedSideEffects()
        return CoreActionResult.Accepted
    }

    fun reconnectActiveHost(): CoreActionResult {
        val active = workspace.value.hosts.firstOrNull { it.isActive }
            ?: return CoreActionResult.Rejected("No paired host selected.")
        if (active.authExpired) {
            return CoreActionResult.Rejected("Authorization expired; submit a fresh pairing link.")
        }
        workspace.update { current ->
            val updatedHosts = current.hosts.map { host ->
                if (host.id == active.id) host.copy(isOnline = true) else host
            }
            val refreshed = updatedHosts.first { it.id == active.id }
            current.copy(
                hosts = updatedHosts,
                connectionState = deriveConnectionState(refreshed),
                isOffline = false,
            )
        }
        syncDerivedSideEffects()
        return CoreActionResult.Accepted
    }

    fun disconnectHost(hostId: String): CoreActionResult {
        val target = workspace.value.hosts.find { it.id == hostId }
            ?: return CoreActionResult.Rejected("Host not found.")
        workspace.update { current ->
            val hosts = current.hosts.map {
                if (it.id == hostId) it.copy(isOnline = false) else it
            }
            val active = hosts.firstOrNull { it.isActive }
            current.copy(
                hosts = hosts,
                connectionState = deriveConnectionState(active),
                isOffline = active == null || !active.isOnline,
            )
        }
        syncDerivedSideEffects()
        return CoreActionResult.Accepted
    }

    fun removeHost(hostId: String): CoreActionResult {
        if (workspace.value.hosts.none { it.id == hostId }) {
            return CoreActionResult.Rejected("Host not found.")
        }
        workspace.update { current ->
            val remaining = current.hosts.filterNot { it.id == hostId }
            val preservedActiveId = remaining.firstOrNull { it.isActive }?.id ?: remaining.firstOrNull()?.id
            val normalized = remaining.map { host -> host.copy(isActive = host.id == preservedActiveId) }
            val nextActive = normalized.firstOrNull { it.isActive }
            current.copy(
                hosts = normalized,
                activeEnvironmentName = nextActive?.name,
                connectionState = deriveConnectionState(nextActive),
                isOffline = nextActive == null || !nextActive.isOnline,
            )
        }
        syncDerivedSideEffects()
        return CoreActionResult.Accepted
    }

    private fun syncDerivedSideEffects() {
        val ws = workspace.value
        val active = ws.hosts.firstOrNull { it.isActive }
        onOfflineChanged(ws.isOffline)
        pairingState.value = when {
            active == null -> PairingState.Ready
            active.authExpired -> PairingState.AuthExpired(
                active.name,
                "Session expired on ${active.name}.",
            )
            else -> PairingState.Paired(active.name, active.routeKind)
        }
    }

    private fun deriveConnectionState(
        host: HostConnectionSummary?,
        forceOffline: Boolean = false,
    ): CoreConnectionState = when {
        host == null || forceOffline || !host.isOnline -> CoreConnectionState.Disconnected
        host.authExpired -> CoreConnectionState.AuthExpired(
            environmentName = host.name,
            message = "Host pairing token expired. Re-pair to resume live updates.",
        )
        else -> CoreConnectionState.Connected(
            environmentId = host.id,
            environmentName = host.name,
            transportLabel = host.endpointSummary,
            routeKind = host.routeKind,
            latencyMs = host.latencyMs,
        )
    }

    private data class ParsedPairingPayload(val routeKind: ConnectionRouteKind)

    private fun parsePairingPayload(raw: String): ParsedPairingPayload? {
        if (raw.matches(Regex("^[A-Za-z0-9_-]{6,64}$"))) {
            return ParsedPairingPayload(routeKind = ConnectionRouteKind.PEN_RELAY)
        }
        val uri = runCatching { URI(raw) }.getOrNull() ?: return null
        val scheme = uri.scheme?.lowercase() ?: return null
        val authority = uri.authority?.lowercase().orEmpty()
        val isCustomScheme = scheme in CUSTOM_PAIRING_SCHEMES &&
            authority == "pair" &&
            (uri.path.isNullOrEmpty() || uri.path == "/")
        val isHttpsLink = scheme == "https" && authority == "pair.goat.si"
        if (!isCustomScheme && !isHttpsLink) return null

        val queryParams = parseQueryParams(uri.rawQuery)
        val penToken = queryParams["pen"]?.trim().orEmpty()
        if (penToken.length < 4 || !penToken.matches(Regex("^[A-Za-z0-9_-]+$"))) {
            return null
        }
        val route = when (queryParams["route"]?.lowercase()) {
            "lan", "direct_lan" -> ConnectionRouteKind.DIRECT_LAN
            "tailscale" -> ConnectionRouteKind.TAILSCALE
            else -> ConnectionRouteKind.PEN_RELAY
        }
        return ParsedPairingPayload(routeKind = route)
    }

    private fun parseQueryParams(rawQuery: String?): Map<String, String> {
        if (rawQuery.isNullOrBlank()) return emptyMap()
        return rawQuery.split('&').mapNotNull { part ->
            val idx = part.indexOf('=')
            if (idx <= 0) return@mapNotNull null
            part.substring(0, idx) to part.substring(idx + 1)
        }.toMap()
    }

    companion object {
        private val CUSTOM_PAIRING_SCHEMES = setOf("goat2", "goat2-native", "goat2-native-dev")
    }
}
