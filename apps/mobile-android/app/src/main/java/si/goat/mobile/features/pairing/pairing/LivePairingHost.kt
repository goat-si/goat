package si.goat.mobile.features.pairing.pairing

import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.LiveCloudAuthAndQrController
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.storage.HostStorageFailure
import si.goat.mobile.core.transport.HostDialFailure
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PairingLinkParser
import si.goat.mobile.core.transport.PairingParseResult
import si.goat.mobile.core.transport.PairingSource
import si.goat.mobile.core.transport.ParsedPairingPayload
import si.goat.mobile.core.transport.SupervisorHostState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.machines.PhoneNetworkProbe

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
    /** The reconnect supervisor's state of a machine: attempts, next retry and last error. */
    private val supervisorStateFor: (String) -> SupervisorHostState = { SupervisorHostState.Disconnected },
    private val clockMs: () -> Long = { System.currentTimeMillis() },
    /** Whether this phone has any network. Null while Android does not say. */
    private val phoneOnline: () -> Boolean? = { PhoneNetworkProbe.isOnline(LiveSettingsSuiteRuntimeBindings.appContext) },
    phoneOnlineChanges: Flow<Boolean> = PhoneNetworkProbe.changes(LiveSettingsSuiteRuntimeBindings.appContext),
) : PairingHost {

    /** What Android reported last. A computer that is away says nothing about the network of this phone. */
    @Volatile
    private var isPhoneOnline: Boolean? = null

    @Volatile
    private var rememberedHubId: String? = null
    private val snapshotRevision = MutableStateFlow(0L)

    /** Each machine's last connection failure, kept while its retry runs and dropped once it connects or is switched off. */
    private val connectionFailures = ConcurrentHashMap<String, HostConnectionFailure>()

    init {
        pairingController.onDialObserved = { envId ->
            observeConnectionFailure(envId)
            snapshotRevision.update { it + 1L }
        }
    }

    override val accountSession: StateFlow<AccountSessionSnapshot> = cloudAuth.accountSession

    private val _connections = MutableStateFlow(buildConnectionsSnapshot(workspaceFlow.value))
    override val connections: StateFlow<PairingConnectionsSnapshot> = _connections.asStateFlow()

    init {
        scope.launch {
            val hostSignal = workspaceFlow.map(PairingWorkspaceSignal::from).distinctUntilChanged()
            combine(hostSignal, snapshotRevision) { _, _ -> }.collectLatest {
                publishConnections()
                // The runtime publishes a failed dial before the supervisor records it, and a machine that never connected
                // changes nothing else. So each change is read once more, and on while a dial runs, then the timer stops.
                var reads = 0
                do {
                    delay(CONNECTION_REREAD_INTERVAL_MS)
                    publishConnections()
                    reads += 1
                } while (reads < MAX_CONNECTION_REREADS && isAnyMachineDialing())
            }
        }
    }

    private fun publishConnections() {
        _connections.value = buildConnectionsSnapshot(workspaceFlow.value)
    }

    private fun isAnyMachineDialing(): Boolean =
        pairingController.allHosts().any { it.isEnabled && supervisorStateFor(it.environmentId) is SupervisorHostState.Connecting }

    init {
        scope.launch {
            phoneOnlineChanges.collect { isOnline ->
                isPhoneOnline = isOnline
                snapshotRevision.update { it + 1L }
            }
        }
    }

    override suspend fun connectHub(
        pairingUrl: String,
        routeFor: String?,
        preferRoute: Boolean,
    ): HubConnectResult {
        val trimmed = pairingUrl.trim()
        if (trimmed.isEmpty()) {
            return HubConnectResult.Failed("Enter a GOAT2 pairing link or QR code.", diagnosis = null)
        }
        val compiledRelays = pairingController.compiledRelaysForParsing()
        return when (val parsed = PairingLinkParser.parse(trimmed, compiledRelays, clockMs() / 1000L)) {
            is PairingParseResult.Invalid -> HubConnectResult.Failed(pairingParseErrorCopy(parsed), diagnosis = null)
            is PairingParseResult.Valid -> when (val payload = parsed.payload) {
                is ParsedPairingPayload.PenQr -> {
                    if (!routeFor.isNullOrBlank()) {
                        verifyPenRoute(routeFor, trimmed, resumeNodeId = null)?.let { mismatch ->
                            return HubConnectResult.Failed(mismatch, diagnosis = null)
                        }
                    }
                    when (val outcome = runExplained(trimmed) {}) {
                        is PenPairingOutcome.Failed -> HubConnectResult.Failed(outcome.message, outcome.diagnosis)
                        is PenPairingOutcome.Finished -> when (val view = outcome.view) {
                            is PenPairingView.Paired -> {
                                val envId = pairingController.lastPairedEnvironmentId
                                    ?: pairingController.allHosts().firstOrNull { it.nodeId == (view.machineNodeId ?: payload.qr.nodeId) }?.environmentId
                                    ?: return HubConnectResult.Failed("Pairing completed without an environment id.", diagnosis = null)
                                snapshotRevision.update { it + 1L }
                                HubConnectResult.Connected(envId)
                            }
                            is PenPairingView.Refused -> HubConnectResult.Failed(view.reason, diagnosis = null)
                            is PenPairingView.NotPaired -> explained(view.reason, trimmed).let { HubConnectResult.Failed(it.message, it.diagnosis) }
                            PenPairingView.NotConfirmed -> HubConnectResult.Failed(
                                "Pairing timed out waiting for confirmation on your computer.",
                                diagnosis = null,
                            )
                            else -> HubConnectResult.Failed("Pairing cancelled.", diagnosis = null)
                        }
                    }
                }
                is ParsedPairingPayload.DirectHostUrl -> HubConnectResult.Unsupported(
                    "Direct HTTP/HTTPS pairing requires a GOAT2 Pen QR payload from your computer.",
                )
                is ParsedPairingPayload.ManualCode -> HubConnectResult.Failed(
                    "GOAT2 pairs via QR code or goat2://pair link (the 6-digit code confirms an active pairing).",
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
    ): PenPairingOutcome = runPenPairing(request, scanned = false, confirmNewKeys = { false }, onView = onView)

    override suspend fun runPenPairing(
        request: PenPairingRequest, scanned: Boolean, confirmNewKeys: suspend (machine: String) -> Boolean, onView: (PenPairingView) -> Unit,
    ): PenPairingOutcome = when (request) {
        is PenPairingRequest.Payload ->
            runExplained(request.payload, if (scanned) PairingSource.CAMERA else PairingSource.LINK, confirmNewKeys, onView)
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

    private suspend fun runExplained(
        payload: String,
        source: PairingSource = PairingSource.LINK,
        confirmNewKeys: suspend (String) -> Boolean = { false },
        onView: (PenPairingView) -> Unit,
    ): PenPairingOutcome =
        when (val outcome = pairingController.runPenPairingForHost(payload, source, confirmNewKeys, onView)) {
            is PenPairingOutcome.Failed -> explained(outcome.message, payload)
            is PenPairingOutcome.Finished -> outcome
        }

    private fun explained(message: String, payload: String): PenPairingOutcome.Failed = explainPairingFailure(
        message = message,
        payload = payload,
        compiledRelays = pairingController.compiledRelaysForParsing(),
        nowSeconds = clockMs() / 1000L,
        offline = phoneOnline() == false,
    )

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
        val expected = pairingController.allHosts().firstOrNull { it.environmentId == target || it.nodeId == target }
        val expectedNodeId = expected?.nodeId ?: target
        val resolvedNodeId = when {
            !payload.isNullOrBlank() -> pairingController.inspectPenInviteNodeId(payload)
                ?: return "This QR code is not a valid Pen pairing invite."
            !resumeNodeId.isNullOrBlank() -> resumeNodeId.trim()
            else -> return null
        }
        // Both keys are compared before anything is dialled.
        val scannedKey = payload?.takeIf { it.isNotBlank() }?.let(pairingController::inspectPenInviteNoiseKey)
        val isAnotherKey = expected != null && scannedKey != null && scannedKey != expected.remoteNoisePubB64
        return if ((resolvedNodeId.isNotBlank() && resolvedNodeId != expectedNodeId) || isAnotherKey) {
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

    private fun observeConnectionFailure(environmentId: String): HostConnectionFailure? {
        val next = when (val state = supervisorStateFor(environmentId)) {
            is SupervisorHostState.Backoff -> HostConnectionFailure(state.lastError, state.attempt, state.retryAtMs)
            is SupervisorHostState.CircuitOpen -> HostConnectionFailure(state.reason, state.consecutiveFailures, state.cooldownUntilMs)
            is SupervisorHostState.Connecting ->
                connectionFailures[environmentId]?.copy(attempts = state.attempt, retryAtMs = null, retrying = true)
            is SupervisorHostState.Suspended -> connectionFailures[environmentId]?.copy(retryAtMs = null, retrying = false)
            is SupervisorHostState.Connected, SupervisorHostState.Disconnected -> null
        }
        if (next == null) connectionFailures.remove(environmentId) else connectionFailures[environmentId] = next
        return next
    }

    private fun buildConnectionsSnapshot(snapshot: WorkspaceSnapshot): PairingConnectionsSnapshot {
        val persistedByEnv = pairingController.allHosts().associateBy { it.environmentId }
        val envs = snapshot.hosts.map { host ->
            val persisted = persistedByEnv[host.id]
            val enabled = persisted?.isEnabled ?: true
            val failure = if (persisted == null || !enabled || host.isOnline) {
                connectionFailures.remove(host.id)
                null
            } else {
                observeConnectionFailure(host.id)
            }
            val phase = when {
                !enabled -> ConnectionPhase.OFFLINE
                host.authExpired -> ConnectionPhase.ERROR
                host.isOnline -> ConnectionPhase.CONNECTED
                failure?.retrying == true -> ConnectionPhase.RECONNECTING
                host.isActive && snapshot.connectionState is CoreConnectionState.Connecting -> ConnectionPhase.CONNECTING
                host.isActive && snapshot.connectionState is CoreConnectionState.AuthExpired -> ConnectionPhase.ERROR
                else -> ConnectionPhase.OFFLINE
            }
            val statusText = when {
                !enabled -> "Off"
                phase == ConnectionPhase.CONNECTED -> "Connected · ${host.routeKind.label}"
                phase == ConnectionPhase.CONNECTING -> "Connecting…"
                phase == ConnectionPhase.RECONNECTING -> "Reconnecting…"
                phase == ConnectionPhase.ERROR -> "Pairing refused — re-pair required"
                else -> "Offline"
            }
            val displayUrl = persisted?.direct?.firstOrNull()?.takeIf { it.isNotBlank() }
                ?: persisted?.relays?.firstOrNull()?.takeIf { it.isNotBlank() }
                ?: host.endpointSummary.takeIf { it.isNotBlank() }
                ?: host.routeKind.label
            val label = persisted?.label?.takeIf { it.isNotBlank() } ?: host.name
            val diagnosis = persisted?.takeIf { enabled }?.let {
                diagnoseHostConnection(
                    host = label, routeKind = it.routeKind, refused = phase == ConnectionPhase.ERROR,
                    failure = failure, dialFailure = pairingController.lastDialFailure(host.id),
                )
            }
            SavedEnvironment(
                environmentId = host.id,
                label = label,
                displayUrl = displayUrl,
                isEnabled = enabled,
                isRelayManaged = persisted == null,
                statusText = statusText,
                phase = phase,
                connectionFailed = phase == ConnectionPhase.ERROR || diagnosis != null,
                diagnosis = diagnosis,
                retryAttempt = failure?.attempts ?: 0,
                canRetry = persisted != null,
                machineKind = inferEnvironmentMachineKind(label),
                pullRequestRouting = pairingController.getPullRequestRouting(host.id),
            )
        }
        return PairingConnectionsSnapshot(
            attached = true,
            loaded = true,
            environments = envs,
            // The computer in use. Never just the first one saved: "Change machine" removes the computer that is named here.
            storedHubId = snapshot.hosts.firstOrNull { it.isActive }?.id
                ?: rememberedHubId?.takeIf { id -> envs.any { it.environmentId == id } }
                ?: envs.singleOrNull()?.environmentId,
            networkOffline = (isPhoneOnline ?: phoneOnline()) == false,
        )
    }

    companion object {
        private const val CONNECTION_REREAD_INTERVAL_MS = 1_000L
        /** Outlasts the 30 s socket dial (LiveGoatCoreClientRuntimeSocketLifecycle.openSerially). */
        private const val MAX_CONNECTION_REREADS = 45
        private const val IDENTITY_WAIT_TIMEOUT_MS = 8_000L
        private const val IDENTITY_POLL_INTERVAL_MS = 100L
        internal const val ACCOUNT_SIGN_IN_UNAVAILABLE_MESSAGE =
            "GOAT Cloud sign-in is not attached on this build yet. Pair by scanning a QR code or pasting a pairing link."
    }
}

/** Projection of [WorkspaceSnapshot] containing only host/connection fields used by [LivePairingHost]. */
internal data class PairingWorkspaceHostEntry(
    val id: String,
    val name: String,
    val isOnline: Boolean,
    val isActive: Boolean,
    val authExpired: Boolean,
    val routeKind: ConnectionRouteKind,
    val endpointSummary: String,
)

internal data class PairingWorkspaceSignal(
    val hosts: List<PairingWorkspaceHostEntry>,
    val connectionState: CoreConnectionState,
    val isOffline: Boolean,
) {
    companion object {
        fun from(snapshot: WorkspaceSnapshot): PairingWorkspaceSignal = PairingWorkspaceSignal(
            hosts = snapshot.hosts.map { h ->
                PairingWorkspaceHostEntry(
                    id = h.id,
                    name = h.name,
                    isOnline = h.isOnline,
                    isActive = h.isActive,
                    authExpired = h.authExpired,
                    routeKind = h.routeKind,
                    endpointSummary = h.endpointSummary,
                )
            },
            connectionState = snapshot.connectionState,
            isOffline = snapshot.isOffline,
        )
    }
}

/** What the reconnect supervisor knows about a machine that is not connected. */
internal data class HostConnectionFailure(
    val reason: String,
    val attempts: Int,
    val retryAtMs: Long?,
    val retrying: Boolean = false,
)

private fun inferEnvironmentMachineKind(label: String): EnvironmentMachineKind {
    val lower = label.trim().lowercase(Locale.ROOT)
    return when {
        lower.contains("mac studio") || lower.contains("studio mac") -> EnvironmentMachineKind.MAC_STUDIO
        lower.contains("mac mini") -> EnvironmentMachineKind.MAC_MINI
        lower.contains("macbook") || lower.contains("laptop") || lower.contains("notebook") || lower.contains("thinkpad") ->
            EnvironmentMachineKind.LAPTOP
        lower.contains("imac") || lower.contains("windows") || lower.contains("desktop") || lower.contains("workstation") ->
            EnvironmentMachineKind.DESKTOP
        lower.contains("cloud") || lower.contains("vm") -> EnvironmentMachineKind.CLOUD
        lower.contains("linux") || lower.contains("ubuntu") || lower.contains("debian") || lower.contains("wsl") ->
            EnvironmentMachineKind.LINUX
        else -> EnvironmentMachineKind.SERVER
    }
}

private enum class PenHop { DEVICE, RELAY, SERVER }

/**
 * RN presentConnectionDiagnosis (packages/goat2-client/runtime/connection/diagnosis.ts:172-240) over Pen's hops: this phone,
 * the Pen relay on relay routes, then GOAT on the machine. Null when nothing has failed. A hop before the failed one reads
 * "Not checked" unless the failure itself proved that it answered.
 */
internal fun diagnoseHostConnection(
    host: String,
    routeKind: ConnectionRouteKind,
    refused: Boolean,
    failure: HostConnectionFailure?,
    dialFailure: HostDialFailure?,
): ConnectionDiagnosis? {
    if (!refused && failure == null) return null
    val reason = failure?.reason.orEmpty()
    val failedHop: PenHop
    var provenHops = false
    val headline: String
    val steps: List<String>
    val cause: String
    when {
        dialFailure?.phoneKeyMissing == true -> {
            failedHop = PenHop.DEVICE
            headline = "This device could not prepare the connection"
            steps = listOf("Pair this phone with $host again.")
            cause = "phone_key_missing"
        }
        dialFailure != null -> {
            // The dial threw on this phone, so nothing was sent to the machine.
            failedHop = PenHop.DEVICE
            headline = "This device could not prepare the connection"
            steps = listOf("Restart GOAT on this device.", "If it keeps failing, remove $host from this device and add it again.")
            cause = "dial_failed"
        }
        refused -> {
            failedHop = PenHop.SERVER
            provenHops = true
            headline = "GOAT on $host did not accept this device"
            steps = listOf("Make sure GOAT is running on $host.", "If GOAT is running on $host, pair this phone with it again.")
            cause = "authentication"
        }
        reason == "ERR_PEN_OVER_CAP" || reason == RELAY_BUSY -> {
            failedHop = PenHop.RELAY
            provenHops = true
            headline = "The relay is limiting connections to $host"
            steps = listOf("Wait a minute. GOAT retries on its own.", "On the same network, add a direct address for $host.")
            cause = reason
        }
        reason == MACHINE_OFFLINE -> {
            // The relay answered and said that the machine is not connected to it.
            failedHop = PenHop.SERVER
            provenHops = true
            headline = "$host is offline"
            steps = listOf("Turn on $host and connect it to the internet.", "Make sure GOAT is running on $host.")
            cause = reason
        }
        else -> {
            failedHop = PenHop.SERVER
            // A dropped or timed-out socket does not say which side lost it, so the text blames neither.
            headline = "This device can't reach GOAT on $host"
            steps = listOf(
                "Check this device's internet connection.",
                "Make sure GOAT is running on $host.",
                "Retry. If it keeps failing, copy the diagnostics.",
            )
            cause = reason
        }
    }
    val relayPath = routeKind == ConnectionRouteKind.PEN_RELAY || failedHop == PenHop.RELAY
    val hops = PenHop.entries.filter { it != PenHop.RELAY || relayPath }.map { hop ->
        ConnectionDiagnosisHop(
            label = when (hop) {
                PenHop.DEVICE -> "This device"
                PenHop.RELAY -> "Pen relay"
                PenHop.SERVER -> "GOAT on $host"
            },
            result = when {
                hop == failedHop -> ConnectionHopResult.FAILED
                hop < failedHop && provenHops -> ConnectionHopResult.OK
                else -> ConnectionHopResult.UNCHECKED
            },
        )
    }
    val facts = buildList {
        // A host may put a sentence in its refusal: only a plain code is shown as the cause.
        add("Cause" to if (SAFE_CAUSE.matches(cause)) cause else "unknown")
        failure?.attempts?.takeIf { it > 0 }?.let { add("Attempts" to it.toString()) }
        failure?.retryAtMs?.let { add("Next retry" to utcIso(it)) }
        add("Route" to if (relayPath) ConnectionRouteKind.PEN_RELAY.label else routeKind.label)
        add("App version" to BuildConfig.VERSION_NAME)
        dialFailure?.code?.let { add("Error" to it) }
    }
    return ConnectionDiagnosis(
        headline = headline, hops = hops, steps = steps, facts = facts, moreInfoUrl = null,
        copyText = (
            listOf("GOAT connection to $host: $headline", "") + hops.map { "${it.label}: ${copyMark(it.result)}" } + "" +
                facts.map { (label, value) -> "$label: $value" }
            ).joinToString("\n"),
    )
}

/** java.time needs API 26 and the app supports 24. */
private fun utcIso(epochMs: Long): String = SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", Locale.US)
    .apply { timeZone = TimeZone.getTimeZone("UTC") }
    .format(Date(epochMs))

private val SAFE_CAUSE = Regex("[A-Za-z0-9_-]{1,64}|closed \\d{4}")

/** The relay's own close codes, as the reconnect supervisor keeps them. */
private const val MACHINE_OFFLINE = "closed 4404"
private const val RELAY_BUSY = "closed 4429"

private fun copyMark(result: ConnectionHopResult): String = when (result) {
    ConnectionHopResult.OK -> "ok"
    ConnectionHopResult.FAILED -> "FAILED"
    ConnectionHopResult.UNCHECKED -> "not checked"
}
