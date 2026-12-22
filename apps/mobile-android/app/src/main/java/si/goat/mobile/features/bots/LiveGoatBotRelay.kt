package si.goat.mobile.features.bots

import org.json.JSONObject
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

    /** Null when nothing can carry the call: no computer is connected, or the Hub is not ready to take it. */
    fun carrier(route: BotTargetRoute, runtime: LiveGoatCoreClientRuntime): Carrier? {
        LiveGoatBotRouting.resolveDirectHubEnvironmentId(route, runtime)?.let { return Carrier(it, null, runtime) }
        val transport = route.transportEnvId?.takeIf(runtime::isDirectlyConnected) ?: return null
        if (!route.isRemoteHub || route.expectedPoolOwner?.nodeId != route.targetNodeId) return null
        return Carrier(transport, route, runtime)
    }
}
