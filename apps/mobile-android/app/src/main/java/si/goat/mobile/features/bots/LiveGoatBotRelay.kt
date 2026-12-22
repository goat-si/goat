package si.goat.mobile.features.bots

import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.LiveGoatBotRouting.withRoute

/**
 * Carries clear_session, reset_bot_memory and bot_chat_tab to the bot's own host. The paired computer forwards them to a
 * Hub it is not (crates/goat2-host phone_roster.rs), so the phone needs no connection of its own to that Hub.
 */
internal object LiveGoatBotRelay {

    class Carrier(val environmentId: String, private val relay: BotTargetRoute?, private val runtime: LiveGoatCoreClientRuntime) {
        /** Names the Hub on a relayed frame. [withOwner] adds the Pool record the host compares before it forwards. */
        fun address(params: JSONObject, withOwner: Boolean): JSONObject =
            relay?.let { params.withRoute(it, runtime, includeExpectedPoolOwner = withOwner) } ?: params
    }

    /**
     * Follows the open chat of a bot whose Hub is reached through [route]'s computer. The subscription goes into the app's
     * thread registry, where LiveRemoteThreadRecovery finds it when the computer answers remote_unreachable and opens it
     * again. The registry can only address a Hub the computer has listed. Until then the chat follows on its own, once per
     * connection as recorded in [unlisted].
     */
    fun follow(
        route: BotTargetRoute,
        rawThreadId: String,
        socketId: String,
        unlisted: MutableMap<String, String>,
        runtime: LiveGoatCoreClientRuntime,
    ) {
        val hub = route.effectiveEnvId ?: return
        val transport = route.transportEnvId ?: return
        val scoped = HostScopedThreadId(hub, rawThreadId)
        val ownScope = "bot-thread:${scoped.compositeId}"
        if (runtime.frames.fleetState.relayHubForMachine(hub) == null && runtime.frames.remoteCardHub(hub) == null) {
            if (unlisted.put(scoped.compositeId, socketId) == socketId) return
            val params = JSONObject().put("threadId", rawThreadId).withRoute(route, runtime, includeExpectedPoolOwner = false)
            runtime.subscribeOnHost(ownScope, transport, LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD, params)
            return
        }
        if (unlisted.remove(scoped.compositeId) != null) {
            val subId = runtime.rpcCoordinator.subscriptionIdForScope(transport, ownScope)
            runtime.rpcCoordinator.removeScope(transport, ownScope)
            if (subId != null) runtime.unsubscribeOnHost(transport, subId)
        }
        runtime.ensureThreadSubscribed(scoped, loadInitialPage = false)
    }

    /** Null when nothing can carry the call: no computer is connected, or the Hub is not ready to take it. */
    fun carrier(route: BotTargetRoute, runtime: LiveGoatCoreClientRuntime): Carrier? {
        LiveGoatBotRouting.resolveDirectHubEnvironmentId(route, runtime)?.let { return Carrier(it, null, runtime) }
        val transport = route.transportEnvId?.takeIf(runtime::isDirectlyConnected) ?: return null
        if (!route.isRemoteHub || route.expectedPoolOwner?.nodeId != route.targetNodeId) return null
        return Carrier(transport, route, runtime)
    }
}
