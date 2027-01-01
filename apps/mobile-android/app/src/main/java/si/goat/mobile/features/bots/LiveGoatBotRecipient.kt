package si.goat.mobile.features.bots

import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

/** Which bot a chat is with. A chat opened without a bot is with the main bot of its computer, never with a member. */
internal class LiveGoatBotRecipient(private val botId: String?, private val runtime: LiveGoatCoreClientRuntime) {
    fun select(listed: Collection<LiveBotProfile>, poolMainId: String? = null): LiveBotProfile? =
        if (botId.isNullOrBlank()) listed.firstOrNull { it.entry.isMain } ?: listed.firstOrNull { it.entry.id == poolMainId }
        else listed.firstOrNull { it.entry.id == botId }

    fun named(route: BotTargetRoute, profile: LiveBotProfile?): String? =
        profile?.entry?.id?.takeIf { it.isNotBlank() }
            ?: botId?.takeIf { it.isNotBlank() }
            ?: route.hostStatus?.poolMain?.botId?.takeIf { it.isNotBlank() }

    /**
     * The computer said last that it has no main bot. Its former main can still be there as a member with the same id.
     * Before it answers in this run of the app, the list this phone saved says so.
     */
    fun hasNoMain(route: BotTargetRoute, profile: LiveBotProfile?): Boolean {
        val computer = route.transportEnvId
        if (computer == null || !botId.isNullOrBlank() || profile != null || route.isRemoteHub) return false
        return runtime.frames.botRoster.hasNoMain(computer)
            ?: BotRosterPersistence.shared.load(computer)?.entries?.none { it.isMain } ?: false
    }

    /**
     * Why nothing may be written for this bot now. Over an open connection its computer has to have listed the bot there.
     * A message for a computer that is away waits for the thread that was open.
     */
    fun refusal(route: BotTargetRoute, profile: LiveBotProfile?): M4CResult.Failure? {
        val transport = route.transportEnvId ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        if (route.isRemoteHub || profile != null) return null
        if (!runtime.isDirectlyConnected(transport) && !hasNoMain(route, profile)) return null
        return M4CResult.Failure(M4CServiceError.ValidationFailed("Bot session thread is not ready yet."))
    }
}
