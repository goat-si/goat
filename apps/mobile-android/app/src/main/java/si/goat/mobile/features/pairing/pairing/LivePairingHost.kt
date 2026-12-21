package si.goat.mobile.features.pairing.pairing

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.LiveCloudAuthAndQrController
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.storage.HostStorageFailure
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PairingLinkParser
import si.goat.mobile.core.transport.PairingParseResult
import si.goat.mobile.core.transport.ParsedPairingPayload
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Live `M3-INT` implementation of [PairingHost] bridging the A5 (`#6611`) Pairing & Connections
 * screens directly onto [LiveGoatCoreClientPairing] + Rust `PenPairingService` and
 * [LiveCloudAuthAndQrController] (`CloudAuthManagerHandle` + `DpopSignerBridge`).
 */
internal class LivePairingHost(
    private val scope: CoroutineScope,
    private val workspaceFlow: StateFlow<WorkspaceSnapshot>,
    private val pairingController: LiveGoatCoreClientPairing,
    private val cloudAuth: LiveCloudAuthAndQrController,
    private val isConnected: (String) -> Boolean,
    private val isAuthExpired: () -> Boolean,
    private val onSelectHost: suspend (String) -> CoreActionResult,
    private val onReconnectHost: suspend (String) -> CoreActionResult,
    private val onForgetHost: suspend (String) -> CoreActionResult,
    private val onSetEnvironmentEnabled: suspend (String, Boolean) -> CoreActionResult = { envId, enabled ->
        if (pairingController.setHostEnabled(envId, enabled) == null) {
            CoreActionResult.Rejected("Unknown environment '$envId'.")
        } else if (enabled) {
            onReconnectHost(envId)
        } else {
            CoreActionResult.Accepted
        }
    },
    private val onUpdateEnvironment: suspend (String, String, String) -> CoreActionResult = { envId, label, url ->
        val cleanLabel = label.trim()
        val urlCheck = LiveGoatCoreClientPairing.validateHostUrl(url, pairingController.compiledRelaysForParsing())
        when {
            cleanLabel.isEmpty() -> CoreActionResult.Rejected("Enter a machine label.")
            urlCheck is LiveGoatCoreClientPairing.HostUrlValidation.Invalid ->
                CoreActionResult.Rejected(urlCheck.reason)
            pairingController.updateHost(envId, cleanLabel, url) == null ->
                CoreActionResult.Rejected("Unknown environment '$envId'.")
            else -> CoreActionResult.Accepted
        }
    },
    private val fleetDependentsProvider: (String) -> List<String> = { emptyList() },
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) : PairingHost {

    @Volatile
    private var rememberedHubId: String? = null
    private val snapshotRevision = MutableStateFlow(0L)

    override val accountSession: StateFlow<AccountSessionSnapshot> = cloudAuth.accountSession

    override val connections: StateFlow<PairingConnectionsSnapshot> = combine(workspaceFlow, snapshotRevision) { ws, _ ->
        buildConnectionsSnapshot(ws)
    }.stateIn(scope, SharingStarted.Eagerly, buildConnectionsSnapshot(workspaceFlow.value))

    override suspend fun connectHub(
        pairingUrl: String,
        routeFor: String?,
        preferRoute: Boolean,
    ): HubConnectResult {
        val trimmed = pairingUrl.trim()
        if (trimmed.isEmpty()) {
            return HubConnectResult.Failed("Enter a GOAT 2 pairing link or QR code.", diagnosis = null)
        }
        val compiledRelays = pairingController.compiledRelaysForParsing()
        return when (val parsed = PairingLinkParser.parse(trimmed, compiledRelays, clockMs() / 1000L)) {
            is PairingParseResult.Invalid -> HubConnectResult.Failed(parsed.reason, diagnosis = null)
            is PairingParseResult.Valid -> when (val payload = parsed.payload) {
                is ParsedPairingPayload.PenQr -> {
                    if (!routeFor.isNullOrBlank()) {
                        verifyPenRoute(routeFor, trimmed, resumeNodeId = null)?.let { mismatch ->
                            return HubConnectResult.Failed(mismatch, diagnosis = null)
                        }
                    }
                    when (val outcome = pairingController.runPenPairingForHost(trimmed) {}) {
                        is PenPairingOutcome.Failed -> HubConnectResult.Failed(outcome.message, diagnosis = null)
                        is PenPairingOutcome.Finished -> when (val view = outcome.view) {
                            is PenPairingView.Paired -> {
                                val envId = pairingController.lastPairedEnvironmentId
                                    ?: pairingController.allHosts().firstOrNull { it.nodeId == (view.machineNodeId ?: payload.qr.nodeId) }?.environmentId
                                    ?: return HubConnectResult.Failed("Pairing completed without an environment id.", diagnosis = null)
                                snapshotRevision.update { it + 1L }
                                HubConnectResult.Connected(envId)
                            }
                            is PenPairingView.Refused -> HubConnectResult.Failed(view.reason, diagnosis = null)
                            is PenPairingView.NotPaired -> HubConnectResult.Failed(view.reason, diagnosis = null)
                            PenPairingView.NotConfirmed -> HubConnectResult.Failed(
                                "Pairing timed out waiting for confirmation on your computer.",
                                diagnosis = null,
                            )
                            else -> HubConnectResult.Failed("Pairing cancelled.", diagnosis = null)
                        }
                    }
                }
                is ParsedPairingPayload.DirectHostUrl -> HubConnectResult.Unsupported(
                    "Direct HTTP/HTTPS pairing requires a GOAT 2 Pen QR payload from your computer.",
                )
                is ParsedPairingPayload.ManualCode -> HubConnectResult.Failed(
                    "GOAT 2 pairs via QR code or goat2://pair link (the 6-digit code confirms an active pairing).",
                    diagnosis = null,
                )
                is ParsedPairingPayload.PenTokenLink -> HubConnectResult.Failed(
                    "Pairing link is missing a binary Pen QR payload. Scan the QR shown on your computer.",
                    diagnosis = null,
                )
            }
        }
    }

    override suspend fun hubDependentsNotice(environmentId: String, hubLabel: String): String? {
        val labels = fleetDependentsProvider(environmentId).map { it.trim() }.filter { it.isNotEmpty() }
        if (labels.isEmpty()) return null
        val joined = if (labels.size <= 1) labels.first() else "${labels.dropLast(1).joinToString(", ")} and ${labels.last()}"
        val one = labels.size == 1
        return "$joined ${if (one) "is" else "are"} reached only through $hubLabel, so " +
            "${if (one) "it goes" else "they go"} too, with ${if (one) "its" else "their"} drafts and unsent messages."
    }

    override suspend fun rememberHub(intent: ConnectHubIntent, environmentId: String): CoreActionResult {
        val trimmed = environmentId.trim()
        if (trimmed.isEmpty()) return CoreActionResult.Rejected("Missing environment id.")
        if (pairingController.getHost(trimmed) != null) {
            val result = onSelectHost(trimmed)
            if (result != CoreActionResult.Accepted) return result
        }
        rememberedHubId = trimmed
        snapshotRevision.update { it + 1L }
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
            val view = if (host != null) {
                PenPairingView.Paired(deviceId = host.deviceId, machineNodeId = host.nodeId)
            } else {
                PenPairingView.PendingUnresolved(request.nodeId)
            }
            if (host != null) onView(view)
            PenPairingOutcome.Finished(view)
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
            val envOnline = isConnected(targetEnvId) && ws.hosts.any { it.id == targetEnvId && it.isOnline }
            if (envOnline || (ws.connectionState as? CoreConnectionState.Connected)?.environmentId == targetEnvId) {
                return PenIdentityOutcome.COMPLETED
            }
            delay(IDENTITY_POLL_INTERVAL_MS)
        }
        return if (isAuthExpired()) PenIdentityOutcome.REFUSED else PenIdentityOutcome.PENDING
    }

    override suspend fun cancelPenPairing(discardPending: Boolean) = pairingController.cancelActivePenPairing()

    override suspend fun discardPendingPen(nodeId: String?) = pairingController.cancelActivePenPairing()

    override suspend fun verifyPenRoute(routeFor: String, payload: String?, resumeNodeId: String?): String? {
        val target = routeFor.trim()
        if (target.isEmpty()) return null
        val expectedNodeId = pairingController.allHosts()
            .firstOrNull { it.environmentId == target || it.nodeId == target }?.nodeId ?: target
        val resolvedNodeId = when {
            !payload.isNullOrBlank() -> pairingController.inspectPenInviteNodeId(payload)
                ?: return "This QR code is not a valid Pen pairing invite."
            !resumeNodeId.isNullOrBlank() -> resumeNodeId.trim()
            else -> return null
        }
        return if (resolvedNodeId.isNotBlank() && resolvedNodeId != expectedNodeId) {
            "This QR code belongs to a different machine."
        } else null
    }

    override suspend fun beginAccountSignIn(): CoreActionResult = cloudAuth.beginAccountSignIn()
    override suspend fun continueAccountSignIn(): CoreActionResult = cloudAuth.continueAccountSignIn()
    override suspend fun cancelAccountSignIn(): CoreActionResult = cloudAuth.cancelAccountSignIn()
    override suspend fun connectAccountMachine(nodeId: String): CoreActionResult = cloudAuth.connectAccountMachine(nodeId)
    override suspend fun signOutAccount(): CoreActionResult = cloudAuth.signOutAccount()

    override suspend fun listPenMachines(): CoreValueResult<PenMachinesSnapshot> = CoreValueResult.Success(
        PenMachinesSnapshot(
            machines = pairingController.allHosts().map { host ->
                PenMachine(host.nodeId, host.label, host.environmentId, host.relays, host.direct, pairedAtEpochMs = 1L)
            },
        ),
    )

    override suspend fun recoverPenIdentities(): CoreActionResult {
        pairingController.allHosts().filter { it.isEnabled }.forEach { host ->
            val result = onReconnectHost(host.environmentId)
            if (result != CoreActionResult.Accepted) return result
        }
        return CoreActionResult.Accepted
    }

    override suspend fun reconnectEnvironment(environmentId: String): CoreActionResult =
        onReconnectHost(environmentId).also { snapshotRevision.update { rev -> rev + 1L } }

    override suspend fun removeEnvironment(environmentId: String): CoreActionResult =
        onForgetHost(environmentId).also { snapshotRevision.update { rev -> rev + 1L } }

    override suspend fun setEnvironmentEnabled(environmentId: String, enabled: Boolean): CoreActionResult =
        onSetEnvironmentEnabled(environmentId, enabled).also { snapshotRevision.update { rev -> rev + 1L } }

    override suspend fun updateEnvironment(environmentId: String, label: String, url: String): CoreActionResult =
        onUpdateEnvironment(environmentId, label, url).also { snapshotRevision.update { rev -> rev + 1L } }

    override suspend fun setPullRequestRouting(environmentId: String, routing: PullRequestRouting): CoreActionResult {
        val known = pairingController.getHost(environmentId) != null ||
            workspaceFlow.value.hosts.any { it.id == environmentId }
        if (!known) return CoreActionResult.Rejected("Unknown environment '$environmentId'.")
        return try {
            pairingController.setPullRequestRouting(environmentId, routing)
            snapshotRevision.update { it + 1L }
            CoreActionResult.Accepted
        } catch (failure: HostStorageFailure) {
            CoreActionResult.Unavailable(failure.message.orEmpty())
        }
    }

    private fun buildConnectionsSnapshot(snapshot: WorkspaceSnapshot): PairingConnectionsSnapshot {
        val persistedByEnv = pairingController.allHosts().associateBy { it.environmentId }
        val envs = snapshot.hosts.map { host ->
            val persisted = persistedByEnv[host.id]
            val enabled = persisted?.isEnabled ?: true
            val phase = when {
                !enabled -> ConnectionPhase.OFFLINE
                host.authExpired -> ConnectionPhase.ERROR
                host.isOnline -> ConnectionPhase.CONNECTED
                host.isActive && snapshot.connectionState is CoreConnectionState.Connecting -> ConnectionPhase.CONNECTING
                host.isActive && snapshot.connectionState is CoreConnectionState.AuthExpired -> ConnectionPhase.ERROR
                else -> ConnectionPhase.OFFLINE
            }
            val statusText = when {
                !enabled -> "Off"
                phase == ConnectionPhase.CONNECTED -> "Connected · ${host.routeKind.label}"
                phase == ConnectionPhase.CONNECTING -> "Connecting…"
                phase == ConnectionPhase.ERROR -> "Pairing refused — re-pair required"
                else -> "Offline"
            }
            val displayUrl = persisted?.direct?.firstOrNull()?.takeIf { it.isNotBlank() }
                ?: persisted?.relays?.firstOrNull()?.takeIf { it.isNotBlank() }
                ?: host.endpointSummary.takeIf { it.isNotBlank() }
                ?: host.routeKind.label
            SavedEnvironment(
                environmentId = host.id,
                label = persisted?.label?.takeIf { it.isNotBlank() } ?: host.name,
                displayUrl = displayUrl,
                isEnabled = enabled,
                isRelayManaged = persisted == null,
                statusText = statusText,
                phase = phase,
                connectionFailed = phase == ConnectionPhase.ERROR,
                canRetry = persisted != null,
                pullRequestRouting = pairingController.getPullRequestRouting(host.id),
            )
        }
        return PairingConnectionsSnapshot(
            attached = true,
            loaded = true,
            environments = envs,
            storedHubId = rememberedHubId?.takeIf { id -> envs.any { it.environmentId == id } } ?: envs.firstOrNull()?.environmentId,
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
