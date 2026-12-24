package si.goat.mobile.features.threads.detail

import java.util.Locale
import si.goat.mobile.core.ffi.DirectCrossThreadUniFfi
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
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
    val rows = bots.filter { mention ->
        words.isEmpty() || mention.bot.name.lowercase(Locale.ROOT).contains(words) || mention.purpose.lowercase(Locale.ROOT).contains(words) ||
            DirectCrossThreadUniFfi.botMentionAliases(words, mention.bot.name, mention.bot.botId).any { it.lowercase(Locale.ROOT).contains(words) }
    }.take(MAX_BOT_ROWS).map { mention ->
        val record = DirectCrossThreadUniFfi.botChatContextRecord(mention.bot.botId, mention.bot.name, mention.threadId)
        ComposerPopoverRow(
            id = "bot:${mention.bot.botId}",
            title = mention.bot.name,
            description = mention.purpose,
            insertText = ComposerContextWireCodec.formatBotMention(mention.bot.name, mention.threadId),
            icon = ComposerPopoverIcon.THREAD,
            bot = mention.bot,
            contextRecord = ComposerContextWireRecord.Thread(
                mentionId = ComposerContextWireCodec.safeMentionId("thr", record.primaryId),
                threadId = record.primaryId,
                title = record.label,
                botId = record.botId,
                botName = record.botName,
            ),
        )
    }
    return if (rows.isEmpty()) null else ComposerPopoverSection(MentionKind.BOT.sectionLabel, rows)
}
