package si.goat.mobile.features.devtools.terminal

import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.unwrapLiveCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.features.devtools.TerminalCursor
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.resolveTerminalTransportAndMachine
import si.goat.mobile.features.devtools.subscribeLiveTerminalSession
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** The `after` of subscribe_terminal: the host sends what came later, instead of the whole buffer again. */
internal fun TerminalCursor.wire(): JSONObject = JSONObject().put("epoch", epoch).put("position", byteOffset)

/** Lets the terminal state look up which subscription a frame answers, and keeps the place to resume from up to date. */
internal fun LiveGoatCoreClientRuntime.connectTerminalFrames(state: LiveTerminalFrameState) {
    state.routes.currentSubscriptionId = rpcCoordinator::subscriptionIdForScope
    state.routes.computerOfNode = { node -> frames.localNodeIdToEnvironmentIdSnapshot()[node] ?: node }
    // A new connection sends the subscription again by itself, from this position.
    state.onPosition = { key, position ->
        state.routes.transportOf(key)?.let { rpcCoordinator.updateSubscriptionCursor(it, key.scopeId, position.wire().toString()) }
    }
}

/** Subscribes to [key] over [transportEnv], after the output this phone already holds. Null when it could not be sent. */
internal fun LiveGoatCoreClientRuntime.followTerminal(key: TerminalKey, transportEnv: String?, params: JSONObject): String? {
    val state = frames.terminalState
    val transport = resolveAttachedSocket(transportEnv)?.environmentId ?: transportEnv.orEmpty()
    state.routes.follow(key, transport)
    val after = state.resumePosition(key.address)?.wire()?.toString()
    val subId = subscribeOnHostWithId(key.scopeId, transportEnv, LiveGoatCoreClientDevSurfaces.TOPIC_SUBSCRIBE_TERMINAL, params, after)
    if (subId == null) state.routes.release(key, null) else state.routes.bind(key, subId)
    return subId
}

/** What a terminal screen holds while it follows a terminal. */
internal class TerminalSubscription(private val key: TerminalKey?, val transportEnvironmentId: String?, val subId: String) {
    fun end(client: GoatCoreClient) {
        key?.let { client.liveTerminalFrames()?.routes?.release(it, subId) }
        (client as? LiveViewHostRpc)?.unsubscribeLiveViewTopic(transportEnvironmentId, subId)
    }
}

/** Follows the terminal [sessionId] of [environmentId]. Null, after [onFailure], when no subscription could be sent. */
internal suspend fun GoatCoreClient.followTerminal(
    sessionId: String,
    session: TerminalSessionItem?,
    rawThreadId: String?,
    environmentId: String?,
    onFailure: (String) -> Unit,
): TerminalSubscription? {
    val runtime = unwrapLiveCoreClient()?.runtime
    if (runtime == null || environmentId.isNullOrBlank()) {
        return subscribeLiveTerminalSession(this, sessionId, session, rawThreadId, environmentId, onFailure)
            ?.let { (transport, subId) -> TerminalSubscription(null, transport, subId) }
    }
    val key = TerminalKey(environmentId, sessionId)
    val (transport, machineRef) = resolveTerminalTransportAndMachine(this, environmentId)
    val params = JSONObject().put("terminalId", sessionId)
        .put("cols", (session?.dimensions?.cols ?: 80).coerceIn(20, 500))
        .put("rows", (session?.dimensions?.rows ?: 24).coerceIn(5, 200))
        .put("resizeNotifications", true)
    rawThreadId?.let { params.put("threadId", it) }
    machineRef?.let { params.put("machine", it) }
    runtime.followTerminal(key, transport, params)?.let { return TerminalSubscription(key, transport, it) }
    val selected = runCatching { selectTerminalSession(key.address) }.getOrNull()
    if (selected is CoreValueResult.Failure) onFailure(selected.message)
    return null
}
