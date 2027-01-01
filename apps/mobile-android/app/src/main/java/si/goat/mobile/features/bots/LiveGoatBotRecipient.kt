package si.goat.mobile.features.bots

import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

/** Which bot a chat is with. A chat opened without a bot is with the main bot of its computer, never with a member. */
internal class LiveGoatBotRecipient(private val botId: String?, private val runtime: LiveGoatCoreClientRuntime) {
    fun select(listed: Collection<LiveBotProfile>, poolMainId: String? = null): LiveBotProfile? =
        if (botId.isNullOrBlank()) listed.firstOrNull { it.entry.isMain } ?: listed.firstOrNull { it.entry.id == poolMainId }
        else listed.firstOrNull { it.entry.id == botId }

    /** Null while nobody has said which bot is the main. Its usual id is no answer, because a former main keeps it as a member. */
    fun named(route: BotTargetRoute, profile: LiveBotProfile?): String? =
        profile?.entry?.id?.takeIf { it.isNotBlank() }
            ?: botId?.takeIf { it.isNotBlank() }
            ?: route.hostStatus?.poolMain?.botId?.takeIf { it.isNotBlank() }
            ?: route.transportEnvId?.takeIf { !route.isRemoteHub }?.let(runtime.frames.botRoster::lastMain)?.takeIf { it.isNotBlank() }

    /**
     * Why nothing may be written for this bot now. A chat opened without a bot waits over an open connection until its computer
     * lists the main. A message for a computer that is away waits for the main it listed last.
     */
    fun refusal(route: BotTargetRoute, profile: LiveBotProfile?): M4CResult.Failure? {
        val transport = route.transportEnvId ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        val waitsForMain = botId.isNullOrBlank() && profile == null && !route.isRemoteHub && runtime.isDirectlyConnected(transport)
        if (!waitsForMain && named(route, profile) != null) return null
        return M4CResult.Failure(M4CServiceError.ValidationFailed("Bot session thread is not ready yet."))
    }
}
