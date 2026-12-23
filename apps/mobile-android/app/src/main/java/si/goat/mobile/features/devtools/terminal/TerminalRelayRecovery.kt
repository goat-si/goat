package si.goat.mobile.features.devtools.terminal

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.unwrapLiveCoreClient
import si.goat.mobile.features.devtools.HostSubscriptionError

/** The errors of one terminal's subscription. A client without a live host has none. */
private fun GoatCoreClient.terminalErrors(sessionId: String, subscription: () -> Pair<String?, String>?): Flow<HostSubscriptionError> {
    val runtime = unwrapLiveCoreClient()?.runtime ?: return emptyFlow()
    val scopeId = TerminalKey.parse(sessionId)?.scopeId ?: "terminal:$sessionId"
    return runtime.frames.terminalState.subscriptionErrors.all.filter { error ->
        val (host, subId) = subscription() ?: (null to "")
        // After a reconnect the host knows the subscription by a new id.
        error.subId == subId || runtime.connectedEnvironmentIds().any { id ->
            (host == null || host == id) && runtime.rpcCoordinator.subscriptionIdForScope(id, scopeId) == error.subId
        }
    }
}

/** False while the Hub that carries the terminal is away. Its next connection sends the subscription again. */
private fun GoatCoreClient.canReachTerminalHub(hub: String?): Boolean {
    val runtime = unwrapLiveCoreClient()?.runtime ?: return true
    return hub == null || runtime.isDirectlyConnected(hub)
}

/**
 * Brings one relayed terminal back. When its machine reboots or loses the Hub, the Hub gives up on the subscription and
 * answers remote_unreachable; the shell itself may well run on. The phone subscribes again after 1 s, 2 s, 4 s ... up to
 * 30 s, and at once when the machine is reported back. Twin of LiveRemoteThreadRecovery, which does this for threads.
 */
private class TerminalRelayRecovery(
    private val scope: CoroutineScope,
    private val output: TerminalRawOutput?,
    private val machineOnline: Flow<Boolean>,
    private val onLost: suspend () -> Unit,
    private val onRefused: (String) -> Unit,
    private val subscribe: suspend () -> Boolean,
) {
    private var attempts = 0
    private var retry: Job? = null

    suspend fun follow(errors: Flow<HostSubscriptionError>) {
        output?.let {
            scope.launch {
                it.attachment.map { attachment -> attachment.count }.distinctUntilChanged().drop(1).collect {
                    attempts = 0
                    retry?.cancel()
                }
            }
        }
        errors.collect { error ->
            retry?.cancel()
            if (error.code != REMOTE_UNREACHABLE) return@collect onRefused(error.message)
            onLost()
            retry = scope.launch {
                do {
                    val pauseMs = (BASE_PAUSE_MS shl attempts.coerceAtMost(MAX_SHIFT)).coerceAtMost(MAX_PAUSE_MS)
                    attempts += 1
                    withTimeoutOrNull(pauseMs) { machineOnline.distinctUntilChanged().drop(1).first { it } }
                } while (!subscribe())
            }
        }
    }

    private companion object {
        const val REMOTE_UNREACHABLE = "remote_unreachable"
        const val BASE_PAUSE_MS = 1_000L
        const val MAX_PAUSE_MS = 30_000L
        const val MAX_SHIFT = 5
    }
}

/**
 * Runs [TerminalRelayRecovery] for the terminal on screen until its screen lets go of it. [subscription] is the Hub and id
 * the terminal is followed under right now, [sessionId] its [TerminalKey.address]; [subscribe] replaces it and is false when it could not be sent.
 */
internal suspend fun GoatCoreClient.recoverRelayedTerminal(
    sessionId: String,
    machineId: String?,
    subscription: () -> Pair<String?, String>?,
    onRefused: (String) -> Unit,
    subscribe: suspend () -> Boolean,
) = coroutineScope {
    TerminalRelayRecovery(
        scope = this,
        output = terminalRawOutput(sessionId),
        machineOnline = workspace.map { current -> current.hosts.any { it.id == machineId && it.isOnline } },
        onLost = { reconnectTerminalSession(sessionId) },
        onRefused = { reason ->
            // The Hub follows this terminal no longer, so it does not stay "Reconnecting".
            val ended = JSONObject().put("terminalId", TerminalKey.rawId(sessionId)).put("status", "error").put("live", false)
            liveTerminalFrames()?.handleTerminalStatus(machineId.orEmpty(), ended)
            onRefused(reason)
        },
        subscribe = { !canReachTerminalHub(subscription()?.first) || subscribe() },
    ).follow(terminalErrors(sessionId, subscription))
}
