package si.goat.mobile.features.bots

import java.util.UUID
import org.json.JSONObject
import si.goat.mobile.features.bots.pool.BotPoolMachine
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** Fields of `BotProfile` the member editor writes and the roster row does not carry (crates/goat2-contracts/src/bot.rs). */
data class BotProfileSettings(
    val instructions: String = "",
    /** Null when the host left it out, which means full access. */
    val runtimeMode: String? = null,
    val finalConfirm: Boolean = false,
    val defaultWorkMachineId: String? = null,
    /** BotProfile.tools as sent. Null for a bot without limits. */
    val toolsJson: String? = null,
)

/** How the open bot chat reaches the bot's host, and what only that host knows. */
data class GoatBotHostLink(
    /** The paired computer that carries the calls. */
    val transportEnvironmentId: String,
    /** `machine` and `expectedPoolOwner` for a bot whose home is another computer behind the paired one; else null. */
    val relayRouteJson: String? = null,
    val machines: List<BotPoolMachine> = emptyList(),
    val settings: BotProfileSettings = BotProfileSettings(),
    /** Providers of the bot's computer that cannot run a model now, for example because they are signed out. */
    val unreadyProviderIds: Set<String> = emptySet(),
    /** Changes with every briefing status the computer pushes. */
    val proactiveStatus: String? = null,
) {
    val isDirect: Boolean get() = relayRouteJson == null

    /** Adds the relay fields that bring [params] to the bot's own host. */
    fun routed(params: JSONObject): JSONObject {
        val route = relayRouteJson?.let(::JSONObject) ?: return params
        route.keys().forEach { params.put(it, route.get(it)) }
        return params
    }
}

/** One call to the bot's host over the client the rich content scope already carries. */
internal suspend fun LiveViewHostRpc.botCall(link: GoatBotHostLink, method: String, params: JSONObject): CoreValueResult<String> =
    performLiveViewRpc(link.transportEnvironmentId, method, link.routed(params), "crq-${UUID.randomUUID()}")
