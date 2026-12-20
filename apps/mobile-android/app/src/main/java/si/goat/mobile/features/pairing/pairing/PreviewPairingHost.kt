package si.goat.mobile.features.pairing.pairing

import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Demo [PairingHost] for the Preview build and tests: one saved hub, one paired Pen machine, and a Pen pairing
 * that walks dialling, requesting, the verification code, checking and paired. Nothing leaves the process.
 */
class PreviewPairingHost(
    initial: PairingConnectionsSnapshot = DEMO_CONNECTIONS,
    private val machines: MutableList<PenMachine> = DEMO_MACHINES.toMutableList(),
    /** Pause between demo pairing steps; tests run it on virtual time. */
    private val stepMillis: Long = 900L,
) : PairingHost {
    private val _connections = MutableStateFlow(initial)
    override val connections: StateFlow<PairingConnectionsSnapshot> = _connections.asStateFlow()

    private val _account = MutableStateFlow(AccountSessionSnapshot())
    override val accountSession: StateFlow<AccountSessionSnapshot> = _account.asStateFlow()

    private var cancelled = false

    override suspend fun connectHub(pairingUrl: String, routeFor: String?, preferRoute: Boolean): HubConnectResult {
        delay(stepMillis)
        val host = pairingUrl.substringAfter("://").substringBefore('/').substringBefore('#')
        if (host.isBlank()) return HubConnectResult.Failed("Failed to pair with the environment.", diagnosis = null)
        val id = "env-" + host.lowercase().filter { it.isLetterOrDigit() }.take(24)
        _connections.update { snapshot ->
            snapshot.copy(
                environments = snapshot.environments.filterNot { it.environmentId == id } +
                    SavedEnvironment(id, host, pairingUrl.substringBefore('#'), statusText = "Connected", phase = ConnectionPhase.CONNECTED),
            )
        }
        return HubConnectResult.Connected(id)
    }

    override suspend fun rememberHub(intent: ConnectHubIntent, environmentId: String): CoreActionResult {
        _connections.update { it.copy(storedHubId = environmentId) }
        return CoreActionResult.Accepted
    }

    override suspend fun removeEnvironment(environmentId: String): CoreActionResult {
        _connections.update { snapshot ->
            snapshot.copy(environments = snapshot.environments.filterNot { it.environmentId == environmentId })
        }
        return CoreActionResult.Accepted
    }

    override suspend fun runPenPairing(request: PenPairingRequest, onView: (PenPairingView) -> Unit): PenPairingOutcome {
        cancelled = false
        val nodeId = when (request) {
            is PenPairingRequest.Payload -> "node-" + request.payload.takeLast(6).lowercase()
            is PenPairingRequest.Resume -> request.nodeId
        }
        val steps = listOf(
            PenPairingView.Dialling(replacing = false),
            PenPairingView.Requesting,
            PenPairingView.Code(DEMO_CODE),
            PenPairingView.Checking(untilEpochMs = 0L),
        )
        for (view in steps) {
            if (cancelled) return PenPairingOutcome.Finished(null)
            onView(view)
            delay(stepMillis)
        }
        if (cancelled) return PenPairingOutcome.Finished(null)
        machines.removeAll { it.nodeId == nodeId }
        machines += PenMachine(nodeId = nodeId, label = "MacBook Pro", environmentId = "env-$nodeId", pairedAtEpochMs = 1L)
        return PenPairingOutcome.Finished(PenPairingView.Paired(deviceId = "device-$nodeId", machineNodeId = nodeId))
    }

    override suspend fun awaitPenIdentity(): PenIdentityOutcome = PenIdentityOutcome.COMPLETED

    override suspend fun cancelPenPairing(discardPending: Boolean) {
        cancelled = true
    }

    override suspend fun verifyPenRoute(routeFor: String, payload: String?, resumeNodeId: String?): String? = null

    override suspend fun inspectPenInvite(payload: String): String? =
        if (payload.contains("pair?pen=")) "192.168.1.24:47021" else null

    override suspend fun listPenMachines(): CoreValueResult<PenMachinesSnapshot> =
        CoreValueResult.Success(PenMachinesSnapshot(machines.toList()))

    override suspend fun recoverPenIdentities(): CoreActionResult = CoreActionResult.Accepted

    override suspend fun reconnectEnvironment(environmentId: String): CoreActionResult = updateEnvironmentWith(environmentId) {
        it.copy(statusText = "Connected", phase = ConnectionPhase.CONNECTED)
    }

    override suspend fun setEnvironmentEnabled(environmentId: String, enabled: Boolean): CoreActionResult =
        updateEnvironmentWith(environmentId) { it.copy(isEnabled = enabled) }

    override suspend fun updateEnvironment(environmentId: String, label: String, url: String): CoreActionResult =
        updateEnvironmentWith(environmentId) { it.copy(label = label, displayUrl = url) }

    override suspend fun setPullRequestRouting(environmentId: String, routing: PullRequestRouting): CoreActionResult =
        updateEnvironmentWith(environmentId) { it.copy(pullRequestRouting = routing) }

    override suspend fun beginAccountSignIn(): CoreActionResult {
        _account.update { it.copy(status = AccountSessionStatus.SIGNING_IN, browserFlow = AccountBrowserFlow.OPEN, error = null) }
        return CoreActionResult.Accepted
    }

    override suspend fun continueAccountSignIn(): CoreActionResult = beginAccountSignIn()

    override suspend fun cancelAccountSignIn(): CoreActionResult {
        _account.value = AccountSessionSnapshot()
        return CoreActionResult.Accepted
    }

    override suspend fun signOutAccount(): CoreActionResult = cancelAccountSignIn()

    private fun updateEnvironmentWith(id: String, change: (SavedEnvironment) -> SavedEnvironment): CoreActionResult {
        _connections.update { snapshot ->
            snapshot.copy(environments = snapshot.environments.map { if (it.environmentId == id) change(it) else it })
        }
        return CoreActionResult.Accepted
    }

    companion object {
        const val DEMO_CODE = "482913"

        val DEMO_CONNECTIONS = PairingConnectionsSnapshot(
            loaded = true,
            environments = listOf(
                SavedEnvironment(
                    environmentId = "env-studio",
                    label = "Mac Studio (Office)",
                    displayUrl = "https://studio.tail0b1c.ts.net",
                    statusText = "Connected",
                    phase = ConnectionPhase.CONNECTED,
                ),
            ),
            storedHubId = "env-studio",
        )

        val DEMO_MACHINES = listOf(
            PenMachine(
                nodeId = "node-studio",
                label = "Mac Studio (Office)",
                environmentId = "env-studio",
                direct = listOf("100.88.12.4:47021"),
                pairedAtEpochMs = 1L,
            ),
        )
    }
}
