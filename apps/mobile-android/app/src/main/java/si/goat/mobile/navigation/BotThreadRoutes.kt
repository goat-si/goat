package si.goat.mobile.navigation

import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId

/** A bot's chat to open. [threadId] is the chat of the bot that was asked for, as its computer names it. */
data class BotChatTarget(
    val botId: String,
    val environmentId: String?,
    val threadId: String? = null,
    val isMain: Boolean = false,
)

/** What a bot's chat screen still has to do for the tap that opened it. [prompt] is the text of a thread link. */
data class BotChatRequest(val target: BotChatTarget, val prompt: String? = null)

/** The id this phone uses for a computer that another one may name by its node id. An unknown id stays as it is. */
internal fun WorkspaceSnapshot.environmentIdOf(machine: String): String = hosts.firstOrNull { it.isMachine(machine) }?.id ?: machine

/** The bot of [bots] that has the thread open as its session or as one of its further chats. */
internal fun botWithChat(bots: List<BotSummary>, rawThreadId: String): BotSummary? = bots.firstOrNull { bot ->
    bot.sessionThreadId?.let { HostScopedThreadId.parse(it).threadId.trim() } == rawThreadId || rawThreadId in bot.chatThreadIds
}

/**
 * The bot that shows [ref] as one of its open chats, or null for any other thread (web Workspace.tsx `onOpenThread`). A thread a
 * bot only started is not its chat, though its card can carry the bot's id, and neither is a side chat. A channel's conversation
 * and a closed chat are the bot's own, but Bot Chat cannot show them, so they stay readable as threads. Every computer has a bot
 * called "main", so a bot counts only on the computer the thread is on.
 */
internal fun botChatOf(
    ref: GoatThreadRef,
    workspace: WorkspaceSnapshot,
    metadata: Map<String, ThreadListItemMetadata> = emptyMap(),
): BotChatTarget? {
    val held = HostScopedThreadId.parse(ref.threadId)
    val place = placeThread(HostScopedThreadId.format(ref.environmentId.ifBlank { held.environmentId }, held.threadId), workspace) ?: return null
    if (place.environmentId.isBlank()) return null
    val key = HostScopedThreadId.format(place.environmentId, place.threadId)
    val facts = metadata[key]
    if (facts?.isSideChat == true) return null
    fun chatOf(bot: BotSummary) = BotChatTarget(bot.id, place.environmentId, place.threadId, bot.isMain)
    val bots = workspace.bots.filter { it.rosterEnvironmentId?.trim() == place.environmentId }
    botWithChat(bots, place.threadId)?.let { return chatOf(it) }
    if (bots.any { place.threadId in it.closedChatThreadIds }) return null
    // A chat the bot's list does not have yet: only its card says whose it is.
    val card = workspace.threads.firstOrNull { it.id == key } ?: return null
    val botId = card.botId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    if (card.parentThreadId != null || !(facts?.isBotSession ?: card.isOwnedByMe)) return null
    bots.firstOrNull { it.id == botId }?.let { return chatOf(it) }
    // A computer that is away took its list of bots along. What it said about the thread still holds.
    val isAway = bots.isEmpty() && workspace.hosts.none { it.id == place.environmentId && it.isOnline }
    return if (isAway && facts?.isBotSession == true) BotChatTarget(botId, place.environmentId, place.threadId) else null
}

/**
 * Where a thread id that may not name its computer belongs. The computer of the page that names it comes first
 * ([nearEnvironmentId]), then the only one that has the thread. Null when several have it, because opening one of them would be
 * a guess.
 */
internal fun placeThread(threadId: String, workspace: WorkspaceSnapshot?, nearEnvironmentId: String? = null): GoatThreadRef? {
    val scoped = HostScopedThreadId.parse(threadId)
    val remote = decodeRemoteMachineThreadId(scoped.threadId)
    val rawId = remote?.threadId ?: scoped.threadId
    val named = remote?.nodeId ?: scoped.environmentId.takeIf { it.isNotBlank() }
    if (named != null) return GoatThreadRef(workspace?.environmentIdOf(named) ?: named, rawId)
    val holders = LinkedHashSet<String>()
    workspace?.threads?.forEach { card ->
        val held = HostScopedThreadId.parse(card.id, card.environmentId)
        if (held.threadId == rawId && held.environmentId.isNotBlank()) holders += held.environmentId
    }
    workspace?.bots?.forEach { bot ->
        val home = bot.rosterEnvironmentId?.trim()
        if (!home.isNullOrEmpty() && botWithChat(listOf(bot), rawId) != null) holders += home
    }
    val near = nearEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }?.let { workspace?.environmentIdOf(it) ?: it }
    val environmentId = when {
        near != null && near in holders -> near
        holders.size > 1 -> return null
        holders.size == 1 -> holders.single()
        else -> near
            ?: (workspace?.connectionState as? CoreConnectionState.Connected)?.environmentId?.takeIf { it.isNotBlank() }
            ?: workspace?.hosts?.firstOrNull { it.isActive }?.id
            ?: ""
    }
    return GoatThreadRef(environmentId, rawId)
}
