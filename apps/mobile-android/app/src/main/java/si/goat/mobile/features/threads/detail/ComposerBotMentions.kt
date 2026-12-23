package si.goat.mobile.features.threads.detail

import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.bots.chat.KoreanAddressParticles
import si.goat.mobile.features.threads.agents.MentionKind
import si.goat.mobile.features.threads.agents.MentionQuery

/** A bot a thread's message can name. The reference points at the bot's own chat. */
internal data class ComposerBotMention(val bot: CrossThreadBot, val threadId: String, val purpose: String)

private const val MAX_BOT_ROWS = 5

/** The bots of the thread's own computer, main bot first, without the one whose chat the thread is. */
internal fun mentionableBots(workspace: WorkspaceSnapshot, environmentId: String, ownThreadId: String): List<ComposerBotMention> {
    if (environmentId.isBlank()) return emptyList()
    return workspace.bots.mapNotNull { bot ->
        val session = bot.sessionThreadId?.let { HostScopedThreadId.parse(it).threadId.trim() }.orEmpty()
        if (session.isEmpty() || session == ownThreadId || bot.rosterEnvironmentId != environmentId) return@mapNotNull null
        ComposerBotMention(CrossThreadBots.of(bot), session, bot.roleSummary.trim())
    }.sortedWith(compareByDescending<ComposerBotMention> { it.bot.entry.isMain }.thenBy { it.bot.name.lowercase(Locale.ROOT) })
}

/** The "Bots" part of the `@` menu for what is typed, or null when no bot fits. A Korean ending does not hide the bot. */
internal fun botMentionSection(query: MentionQuery, bots: List<ComposerBotMention>): ComposerPopoverSection? {
    if (bots.isEmpty() || (query.kind != null && query.kind != MentionKind.BOT)) return null
    val words = query.text.trim().lowercase(Locale.ROOT)
    fun matching(typed: String) = bots.filter {
        typed.isEmpty() || it.bot.name.lowercase(Locale.ROOT).contains(typed) || it.purpose.lowercase(Locale.ROOT).contains(typed)
    }
    val rows = matching(words).ifEmpty { KoreanAddressParticles.strip(words)?.let(::matching).orEmpty() }.take(MAX_BOT_ROWS).map { mention ->
        ComposerPopoverRow(
            id = "bot:${mention.bot.botId}",
            title = mention.bot.name,
            description = mention.purpose,
            insertText = ComposerContextWireCodec.formatBotMention(mention.bot.name, mention.threadId),
            icon = ComposerPopoverIcon.THREAD,
            bot = mention.bot,
            contextRecord = ComposerContextWireRecord.Thread(
                mentionId = ComposerContextWireCodec.safeMentionId("thr", mention.threadId),
                threadId = mention.threadId,
                title = mention.bot.name,
                botId = mention.bot.botId,
                botName = mention.bot.name,
            ),
        )
    }
    return if (rows.isEmpty()) null else ComposerPopoverSection(MentionKind.BOT.sectionLabel, rows, titleRes = R.string.b27_bots)
}
