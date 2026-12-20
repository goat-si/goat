package si.goat.mobile.core.pairing

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.LiveGoatCoreClientPairing
import si.goat.mobile.core.WorkspaceSnapshot

/**
 * Live `M3-INT` implementation of [PairingHost] bridging the A5 (`#6611`) Pairing & Connections
 * screens (`IncomingPenLinkCard`, 6-digit `PenPairingView.Code` confirmation, `ConnectionsRouteScreen`)
 * directly onto [LiveGoatCoreClientPairing] and the Rust `PenPairingService` / `PenTransportManager`.
 */
internal class LivePairingHost(
    private val scope: CoroutineScope,
    private val workspaceFlow: StateFlow<WorkspaceSnapshot>,
    private val pairingController: LiveGoatCoreClientPairing,
    private val isConnected: (String) -> Boolean,
    private val isAuthExpired: () -> Boolean,
    private val onSelectHost: suspend (String) -> CoreActionResult,
    private val onReconnectHost: suspend (String) -> CoreActionResult,
    private val onForgetHost: suspend (String) -> CoreActionResult,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) : PairingHost {

    @Volatile
    private var rememberedHubId: String? = null

    private val _accountSession = MutableStateFlow(AccountSessionSnapshot())
    override val accountSession: StateFlow<AccountSessionSnapshot> = _accountSession.asStateFlow()

    override val connections: StateFlow<PairingConnectionsSnapshot> = workspaceFlow
        .map { snapshot -> buildConnectionsSnapshot(snapshot) }
        .stateIn(
            scope = scope,
            started = SharingStarted.Eagerly,
            initialValue = buildConnectionsSnapshot(workspaceFlow.value),
        )

    override suspend fun rememberHub(intent: ConnectHubIntent, environmentId: String): CoreActionResult {
        val trimmed = environmentId.trim()
        if (trimmed.isEmpty()) return CoreActionResult.Rejected("Missing environment id.")
        if (pairingController.getHost(trimmed) != null) {
            val result = onSelectHost(trimmed)
            if (result != CoreActionResult.Accepted) return result
        }
        rememberedHubId = trimmed
        return CoreActionResult.Accepted
    }

    override suspend fun inspectPenInvite(payload: String): String? =
        pairingController.inspectPenInviteAddress(payload)

    override suspend fun runPenPairing(
        request: PenPairingRequest,
        onView: (PenPairingView) -> Unit,
    ): PenPairingOutcome = when (request) {
        is PenPairingRequest.Payload -> pairingController.runPenPairingForHost(request.payload, onView)
        is PenPairingRequest.Resume -> {
            val host = pairingController.allHosts().firstOrNull { it.nodeId == request.nodeId }
            if (host != null) {
                val paired = PenPairingView.Paired(deviceId = host.deviceId, machineNodeId = host.nodeId)
                onView(paired)
                PenPairingOutcome.Finished(paired)
            } else {
                PenPairingOutcome.Finished(PenPairingView.PendingUnresolved(request.nodeId))
            }
        }
    }

    override suspend fun awaitPenIdentity(): PenIdentityOutcome {
        val targetEnvId = pairingController.lastPairedEnvironmentId
            ?: pairingController.allHosts().lastOrNull()?.environmentId
            ?: return PenIdentityOutcome.PENDING
        val deadlineMs = clockMs() + IDENTITY_WAIT_TIMEOUT_MS
        while (clockMs() < deadlineMs) {
            if (isAuthExpired()) return PenIdentityOutcome.REFUSED
            val ws = workspaceFlow.value
            val envOnline = isConnected(targetEnvId) &&
                ws.hosts.any { it.id == targetEnvId && it.isOnline }
            if (envOnline || (ws.connectionState is CoreConnectionState.Connected &&
                    (ws.connectionState as CoreConnectionState.Connected).environmentId == targetEnvId)
            ) {
                return PenIdentityOutcome.COMPLETED
            }
            delay(IDENTITY_POLL_INTERVAL_MS)
        }
        return if (isAuthExpired()) PenIdentityOutcome.REFUSED else PenIdentityOutcome.PENDING
    }

    override suspend fun cancelPenPairing(discardPending: Boolean) {
        pairingController.cancelActivePenPairing()
    }

    override suspend fun discardPendingPen(nodeId: String?) {
        pairingController.cancelActivePenPairing()
    }

    override suspend fun verifyPenRoute(routeFor: String, payload: String?, resumeNodeId: String?): String? {
        val target = routeFor.trim()
        if (target.isEmpty()) return null
        val expectedNodeId = pairingController.allHosts()
            .firstOrNull { it.environmentId == target || it.nodeId == target }
            ?.nodeId
            ?: target
        val resolvedNodeId = when {
            !payload.isNullOrBlank() -> pairingController.inspectPenInviteNodeId(payload)
                ?: return "This QR code is not a valid Pen pairing invite."
            !resumeNodeId.isNullOrBlank() -> resumeNodeId.trim()
            else -> return null
        }
        return if (resolvedNodeId.isNotBlank() && resolvedNodeId != expectedNodeId) {
            "This QR code belongs to a different machine."
        } else {
            null
        }
    }

    override suspend fun beginAccountSignIn(): CoreActionResult {
        _accountSession.update { it.copy(error = ACCOUNT_SIGN_IN_UNAVAILABLE_MESSAGE) }
        return CoreActionResult.Unavailable(ACCOUNT_SIGN_IN_UNAVAILABLE_MESSAGE)
    }

    override suspend fun continueAccountSignIn(): CoreActionResult {
        _accountSession.update { it.copy(error = ACCOUNT_SIGN_IN_UNAVAILABLE_MESSAGE) }
        return CoreActionResult.Unavailable(ACCOUNT_SIGN_IN_UNAVAILABLE_MESSAGE)
    }

    override suspend fun cancelAccountSignIn(): CoreActionResult {
        _accountSession.update { it.copy(browserFlow = AccountBrowserFlow.NONE, error = null) }
        return CoreActionResult.Accepted
    }

    override suspend fun connectAccountMachine(nodeId: String): CoreActionResult {
        _accountSession.update { it.copy(error = ACCOUNT_SIGN_IN_UNAVAILABLE_MESSAGE) }
        return CoreActionResult.Unavailable(ACCOUNT_SIGN_IN_UNAVAILABLE_MESSAGE)
    }

    override suspend fun signOutAccount(): CoreActionResult {
        _accountSession.update { it.copy(error = ACCOUNT_SIGN_IN_UNAVAILABLE_MESSAGE) }
        return CoreActionResult.Unavailable(ACCOUNT_SIGN_IN_UNAVAILABLE_MESSAGE)
    }

    override suspend fun listPenMachines(): CoreValueResult<PenMachinesSnapshot> {
        val machines = pairingController.allHosts().map { host ->
            PenMachine(
                nodeId = host.nodeId,
                label = host.label,
                environmentId = host.environmentId,
                relays = host.relays,
                direct = host.direct,
                pairedAtEpochMs = 1L,
            )
        }
        return CoreValueResult.Success(PenMachinesSnapshot(machines = machines))
    }

    override suspend fun recoverPenIdentities(): CoreActionResult {
        val hosts = pairingController.allHosts()
        if (hosts.isEmpty()) return CoreActionResult.Accepted
        hosts.forEach { host ->
            val result = onReconnectHost(host.environmentId)
            if (result != CoreActionResult.Accepted) return result
        }
        return CoreActionResult.Accepted
    }

    override suspend fun reconnectEnvironment(environmentId: String): CoreActionResult =
        onReconnectHost(environmentId)

    override suspend fun removeEnvironment(environmentId: String): CoreActionResult =
        onForgetHost(environmentId)

    private fun buildConnectionsSnapshot(snapshot: WorkspaceSnapshot): PairingConnectionsSnapshot {
        val persistedByEnv = pairingController.allHosts().associateBy { it.environmentId }
        val envs = snapshot.hosts.map { host ->
            val persisted = persistedByEnv[host.id]
            val phase = when {
                host.authExpired -> ConnectionPhase.ERROR
                host.isOnline -> ConnectionPhase.CONNECTED
                host.isActive && snapshot.connectionState is CoreConnectionState.Connecting -> ConnectionPhase.CONNECTING
                host.isActive && snapshot.connectionState is CoreConnectionState.AuthExpired -> ConnectionPhase.ERROR
                else -> ConnectionPhase.OFFLINE
            }
            val statusText = when (phase) {
                ConnectionPhase.CONNECTED -> "Connected · ${host.routeKind.label}"
                ConnectionPhase.CONNECTING -> "Connecting…"
                ConnectionPhase.ERROR -> "Pairing refused — re-pair required"
                else -> "Offline"
            }
            val displayUrl = persisted?.direct?.firstOrNull()?.takeIf { it.isNotBlank() }
                ?: persisted?.relays?.firstOrNull()?.takeIf { it.isNotBlank() }
                ?: host.endpointSummary.takeIf { it.isNotBlank() }
                ?: host.routeKind.label
            SavedEnvironment(
                environmentId = host.id,
                label = host.name,
                displayUrl = displayUrl,
                isEnabled = true,
                isRelayManaged = persisted == null,
                statusText = statusText,
                phase = phase,
                connectionFailed = phase == ConnectionPhase.ERROR,
                canRetry = persisted != null,
            )
        }
        return PairingConnectionsSnapshot(
            attached = true,
            loaded = true,
            environments = envs,
            storedHubId = rememberedHubId?.takeIf { id -> envs.any { it.environmentId == id } }
                ?: envs.firstOrNull()?.environmentId,
            networkOffline = snapshot.isOffline,
        )
    }

    companion object {
        private const val IDENTITY_WAIT_TIMEOUT_MS = 8_000L
        private const val IDENTITY_POLL_INTERVAL_MS = 100L
        internal const val ACCOUNT_SIGN_IN_UNAVAILABLE_MESSAGE =
            "GOAT Cloud sign-in is not attached on this build yet. Pair by scanning a QR code or pasting a pairing link."
    }
}
