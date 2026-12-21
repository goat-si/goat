package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadMessageKind

private const val USER_MESSAGE_CONTENT_TYPE = "thread-feed-user-message"

private fun isUploadedServerAttachmentId(id: String): Boolean {
    val trimmed = id.trim()
    if (trimmed.isEmpty()) return false
    val lower = trimmed.lowercase()
    return !lower.startsWith("local-") &&
        !lower.startsWith("local:") &&
        !lower.startsWith("picker-") &&
        !lower.startsWith("content://") &&
        !lower.startsWith("file://")
}

internal fun uploadedAttachmentSignature(attachments: List<ComposerAttachment>): String? {
    if (attachments.isEmpty()) return null
    val uploadedIds = attachments.map { it.id.trim() }.filter(::isUploadedServerAttachmentId)
    if (uploadedIds.size != attachments.size) return null
    return uploadedIds.sorted().joinToString(",")
}

/**
 * Suppresses optimistic outbox entries whose server-echoed [ThreadFeedRow.Message] already arrived
 * in the same snapshot window, preventing transient double photo bubbles and feed jumps.
 */
internal fun suppressEchoedOutboxItems(
    existingRows: List<ThreadFeedRow>,
    outbox: List<OutboxMessageItem>,
): List<OutboxMessageItem> {
    if (outbox.isEmpty() || existingRows.isEmpty()) return outbox
    val serverUserMessages = existingRows.asSequence()
        .filterIsInstance<ThreadFeedRow.Message>()
        .map { it.message.item }
        .filter { it.kind == ThreadMessageKind.USER }
        .toList()
    if (serverUserMessages.isEmpty()) return outbox

    val echoedAttachmentSigs = serverUserMessages
        .mapNotNull { uploadedAttachmentSignature(it.attachments) }
        .toHashSet()
    val latestUser = serverUserMessages.lastOrNull()

    return outbox.filterNot { pending ->
        val pendingSig = uploadedAttachmentSignature(pending.attachments)
        if (pendingSig != null && pendingSig in echoedAttachmentSigs) {
            true
        } else if (
            pending.status == OutboxStatus.SENDING &&
            pending.attachments.isEmpty() &&
            latestUser != null &&
            latestUser.attachments.isEmpty() &&
            pending.text.trim().isNotEmpty() &&
            pending.text.trim() == latestUser.body.trim()
        ) {
            true
        } else {
            false
        }
    }
}

private fun stableAttachmentRowKeyOrNull(row: ThreadFeedRow): String? {
    val attachments = when (row) {
        is ThreadFeedRow.PendingMessage -> row.item.attachments
        is ThreadFeedRow.Message -> if (row.message.item.kind == ThreadMessageKind.USER) row.message.item.attachments else emptyList()
        else -> emptyList()
    }
    val sig = uploadedAttachmentSignature(attachments) ?: return null
    return "user-att:$sig"
}

/**
 * Produces strictly unique, transition-stable `LazyColumn` keys across optimistic-to-server photo
 * replacement: when a `PendingMessage` carries server-uploaded attachment IDs and is replaced by
 * its echoed server `USER` message carrying the same attachment IDs, both share one stable key so
 * Compose reuses the `ThreadUserMessageRow` / `MessageImageCollage` subtree in-place with zero
 * teardown or blank-white flash.
 */
internal fun deduplicateStableFeedRowKeys(rows: List<ThreadFeedRow>): List<Pair<String, ThreadFeedRow>> {
    if (rows.isEmpty()) return emptyList()
    val attKeyCounts = HashMap<String, Int>(rows.size)
    for (row in rows) {
        val attKey = stableAttachmentRowKeyOrNull(row) ?: continue
        attKeyCounts[attKey] = (attKeyCounts[attKey] ?: 0) + 1
    }
    val seen = HashMap<String, Int>(rows.size)
    return rows.map { row ->
        val attKey = stableAttachmentRowKeyOrNull(row)
        val base = if (attKey != null && attKeyCounts[attKey] == 1) attKey else row.key
        val count = seen[base] ?: 0
        seen[base] = count + 1
        val uniqueKey = if (count == 0) base else "$base#$count"
        uniqueKey to row
    }
}

/**
 * Maps both optimistic [ThreadFeedRow.PendingMessage] and echoed server user [ThreadFeedRow.Message]
 * rows to a single Compose `LazyColumn` `contentType` so slot recycling preserves user photo layout
 * and image state across the pending -> confirmed handoff.
 */
internal fun stableFeedRowContentType(row: ThreadFeedRow): Any = when {
    row is ThreadFeedRow.PendingMessage -> USER_MESSAGE_CONTENT_TYPE
    row is ThreadFeedRow.Message && row.message.item.kind == ThreadMessageKind.USER -> USER_MESSAGE_CONTENT_TYPE
    else -> row::class
}
