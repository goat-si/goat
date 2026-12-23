package si.goat.mobile.features.bots.chat

import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import si.goat.mobile.R
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.detail.CrossThreadBot
import si.goat.mobile.features.threads.detail.CrossThreadBots
import si.goat.mobile.features.threads.detail.CrossThreadRow
import si.goat.mobile.features.threads.detail.MarkdownMessageBody
import si.goat.mobile.features.threads.detail.ThreadAttachmentStrip
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryKind
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryPresentation
import si.goat.mobile.features.threads.detail.classifyBotDelivery
import si.goat.mobile.features.threads.detail.crossThreadPreview

/** One message another bot wrote into this chat. */
data class GoatBotPeerUpdate(val id: String, val text: String, val attachments: List<ComposerAttachment> = emptyList())

/** What another bot wrote into this chat. Workers, reports and wakes stay out of it (`apps/web/src/bot-home/botChatRows.ts`). */
internal object GoatBotPeerMessages {
    private data class ReadKey(val itemId: String, val text: String, val sender: String, val bot: CrossThreadBot)

    /** The chat is projected again for every update, so a message that was read once is not read again. */
    private val read = object : LinkedHashMap<ReadKey, ThreadInternalDeliveryPresentation?>(32, .75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<ReadKey, ThreadInternalDeliveryPresentation?>?) = size > MAX_READ
    }
    private const val MAX_READ = 256

    private fun deliveryOf(item: ThreadFeedItem, sender: String, bot: CrossThreadBot): ThreadInternalDeliveryPresentation? {
        val key = ReadKey(item.id, item.body, sender, bot)
        synchronized(read) { if (read.containsKey(key)) return read[key] }
        val delivery = classifyBotDelivery(item, bot)
        synchronized(read) { read[key] = delivery }
        return delivery
    }

    /** [item] as another bot's message, or null when its logged sender is no other bot of this computer. */
    fun entryOf(
        item: ThreadFeedItem,
        createdAtMillis: Long,
        chatThreadId: String?,
        workspace: WorkspaceSnapshot,
        metadata: Map<String, ThreadListItemMetadata>,
        environmentId: String?,
    ): GoatBotEntry.PeerMessage? {
        if (!item.isInternalDelivery) return null
        val sender = item.recordedSenderThreadId?.takeIf { it.isNotBlank() } ?: return null
        val bot = CrossThreadBots.ofThread(sender, null, workspace, metadata, environmentId) ?: return null
        val own = CrossThreadBots.ofThread(chatThreadId, null, workspace, metadata, environmentId)
        if (bot.botId == own?.botId) return null
        val delivery = deliveryOf(item, sender, bot)?.takeIf { it.kind == ThreadInternalDeliveryKind.CROSS_THREAD && it.senderIsBot }
            ?: return null
        if (delivery.body.isBlank() && item.attachments.isEmpty()) return null
        return GoatBotEntry.PeerMessage(
            id = item.id,
            createdAtMillis = createdAtMillis,
            bot = bot,
            senderThreadId = sender,
            updates = listOf(GoatBotPeerUpdate(item.id, delivery.body, item.attachments)),
        )
    }

    /** Messages one bot sent back to back are one row. Anything between them ends the run, so nothing moves past an answer. */
    fun group(entries: List<GoatBotEntry>): List<GoatBotEntry> {
        if (entries.count { it is GoatBotEntry.PeerMessage } < 2) return entries
        val out = ArrayList<GoatBotEntry>(entries.size)
        for (entry in entries) {
            val last = out.lastOrNull()
            if (entry is GoatBotEntry.PeerMessage && last is GoatBotEntry.PeerMessage && last.canJoin(entry)) {
                out[out.lastIndex] = last.copy(updates = last.updates + entry.updates)
            } else {
                out.add(entry)
            }
        }
        return out
    }

    private fun GoatBotEntry.PeerMessage.canJoin(next: GoatBotEntry.PeerMessage): Boolean =
        senderThreadId == next.senderThreadId && (updates + next.updates).none { it.attachments.isNotEmpty() }
}

/** Opens another bot's chat from this one. */
internal val LocalOpenPeerBot = compositionLocalOf<((bot: CrossThreadBot) -> Unit)?> { null }

@Composable
internal fun GoatBotPeerMessageRow(entry: GoatBotEntry.PeerMessage, isFound: Boolean = false) {
    val clipboard = LocalClipboardManager.current
    val open = LocalOpenPeerBot.current
    val files = entry.updates.sumOf { it.attachments.size }
    CrossThreadRow(
        key = entry.id,
        bot = entry.bot,
        preview = crossThreadPreview(entry.updates.last().text),
        status = when {
            entry.updates.size > 1 -> stringResource(R.string.b27_cross_thread_updates, entry.updates.size)
            files > 0 -> stringResource(R.string.b27_cross_thread_attachments, files)
            else -> null
        },
        onOpen = open?.let { { it(entry.bot) } },
        isFound = isFound,
    ) {
        for (update in entry.updates) {
            if (update.text.isNotBlank()) {
                MarkdownMessageBody(update.text, onCopyCode = { clipboard.setText(AnnotatedString(it)) }, inCardContainer = true)
            }
            if (update.attachments.isNotEmpty()) ThreadAttachmentStrip(update.attachments)
        }
    }
}
