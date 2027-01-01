package si.goat.mobile.features.bots

/** Which of a bot's chats is shown: the one a tap on its thread asked for, else the one picked before. */
internal class LiveGoatBotChatChoice {
    @Volatile private var picked: String? = null

    /** The chat a tap asked for, until a list of the bot's chats that is newer than the tap says whether it is open. */
    @Volatile var asked: String? = null
        private set

    /** Null shows the chat the bot itself names. */
    val threadId: String? get() = asked ?: picked

    fun ask(threadId: String?) {
        asked = threadId
    }

    fun pick(threadId: String?) {
        asked = null
        picked = threadId
    }

    /** The chat picked before was with another bot. */
    fun forgetPicked() {
        picked = null
    }

    /**
     * Ends the wait for [asked] with a list of chats that is newer than it. A chat the bot has open is picked, any other leaves the
     * one picked before (web `activeBotChat`).
     */
    fun settle(asked: String?, profile: LiveBotProfile?) {
        if (asked == null || profile == null || this.asked != asked) return
        val isOpen = RustWave2BotSessionAdapter.projectOpenTabs(profile).any { it.threadId == asked }
        pick(if (isOpen) asked else picked)
    }
}
