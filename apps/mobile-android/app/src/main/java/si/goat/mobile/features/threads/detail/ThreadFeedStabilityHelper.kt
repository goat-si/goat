package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

private const val USER_MESSAGE_CONTENT_TYPE = "thread-feed-user-message"

private val LOCAL_ATTACHMENT_ID_PREFIXES = arrayOf(
    "local-",
    "local:",
    "picker-",
    "att-media-",
    "att-file-",
    "att-cam-",
    "photo-",
    "unreadable-",
    "content://",
    "file://",
)

private fun isUploadedServerAttachment(attachment: ComposerAttachment): Boolean {
    if (!attachment.uriString.isNullOrBlank()) return false
    val trimmed = attachment.id.trim()
    if (trimmed.isEmpty()) return false
    val lower = trimmed.lowercase()
    return LOCAL_ATTACHMENT_ID_PREFIXES.none { lower.startsWith(it) }
}

internal fun uploadedAttachmentSignature(attachments: List<ComposerAttachment>): String? {
    if (attachments.isEmpty()) return null
    val uploadedIds = attachments.filter(::isUploadedServerAttachment).map { it.id.trim() }
    if (uploadedIds.size != attachments.size) return null
    return uploadedIds.sorted().joinToString(",")
}

/**
 * Suppresses in-flight local outbox entries (`OutboxStatus.SENDING`) whose server-echoed
 * [ThreadFeedRow.Message] already arrived in the same snapshot window, preventing transient
 * double photo bubbles and feed jumps.
 *
 * Never suppresses `OutboxStatus.FAILED` (retryable), `OutboxStatus.QUEUED`, or host-owned
 * server-queued items (`isServerQueuedInputId`). Text-only suppression requires the echoed user
 * message to sit at the chronological tail of the feed (no assistant reply/work after it) and
 * consumes the match 1-for-1 so repeated prompts in later turns never disappear.
 */
internal fun suppressEchoedOutboxItems(
    existingRows: List<ThreadFeedRow>,
    outbox: List<OutboxMessageItem>,
): List<OutboxMessageItem> {
    if (outbox.isEmpty() || existingRows.isEmpty()) return outbox
    val echoedAttachmentCounts = HashMap<String, Int>()
    for (row in existingRows) {
        if (row !is ThreadFeedRow.Message || row.message.item.kind != ThreadMessageKind.USER) continue
        val sig = uploadedAttachmentSignature(row.message.item.attachments) ?: continue
        echoedAttachmentCounts[sig] = (echoedAttachmentCounts[sig] ?: 0) + 1
    }

    val tailContentRow = existingRows.lastOrNull { row ->
        row !is ThreadFeedRow.Working && row !is ThreadFeedRow.Thinking
    }
    val tailUserText = (tailContentRow as? ThreadFeedRow.Message)
        ?.message
        ?.item
        ?.takeIf { it.kind == ThreadMessageKind.USER && it.attachments.isEmpty() }
        ?.body
        ?.trim()
        ?.takeIf { it.isNotEmpty() }
    var consumedTailTextEcho = false

    return outbox.filterNot { pending ->
        if (pending.status != OutboxStatus.SENDING || ThreadControlCoordinator.isServerQueuedInputId(pending.id)) {
            return@filterNot false
        }
        val pendingSig = uploadedAttachmentSignature(pending.attachments)
        if (pendingSig != null) {
            val remaining = echoedAttachmentCounts[pendingSig] ?: 0
            if (remaining > 0) {
                echoedAttachmentCounts[pendingSig] = remaining - 1
                return@filterNot true
            }
            return@filterNot false
        }
        if (!consumedTailTextEcho &&
            pending.attachments.isEmpty() &&
            tailUserText != null &&
            pending.text.trim() == tailUserText
        ) {
            consumedTailTextEcho = true
            return@filterNot true
        }
        false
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

internal data class ThreadPlainUserRowInput(
    val item: ThreadFeedItem,
    val footer: ThreadUserMessageFooter,
)

/**
 * Unifies [ThreadFeedRow.PendingMessage] and plain user [ThreadFeedRow.Message] rows into one
 * payload so `ThreadFeedRowView` invokes [ThreadUserMessageRow] at a single Compose positional
 * call site — keeping `MessageImageCollage` state alive in-place across optimistic -> server echo.
 */
internal fun resolvePlainUserRowInput(
    row: ThreadFeedRow,
    firstServerQueuedId: String?,
    actions: ThreadFeedActions,
): ThreadPlainUserRowInput? = when (row) {
    is ThreadFeedRow.PendingMessage -> {
        val isServerQueued = ThreadControlCoordinator.isServerQueuedInputId(row.item.id)
        ThreadPlainUserRowInput(
            item = ThreadFeedItem(
                id = row.item.id,
                kind = ThreadMessageKind.USER,
                authorLabel = "",
                body = row.item.text,
                timestampLabel = row.item.createdRelativeLabel,
                attachments = row.item.attachments,
            ),
            footer = ThreadUserMessageFooter(
                intentBadge = steerIntentBadge(row.item.intent, true),
                pending = true,
                waitReason = row.waitReason,
                onRetry = if (row.canRetry) ({ actions.onRetryPending(row.item.id) }) else null,
                onEditPending = if (row.canEdit) ({ actions.onEditPending(row.item.id) }) else null,
                onPromoteToSteer = if (isServerQueued && row.canEdit && !row.item.intent.isSteer) {
                    actions.onPromoteToSteer?.let { promote -> { promote(row.item.id) } }
                } else {
                    null
                },
                onMoveQueuedUp = if (isServerQueued && row.canEdit && firstServerQueuedId != null && row.item.id != firstServerQueuedId) {
                    actions.onMoveQueuedUp?.let { moveUp -> { moveUp(row.item.id) } }
                } else {
                    null
                },
            ),
        )
    }
    is ThreadFeedRow.Message -> {
        val item = row.message.item
        if (item.kind == ThreadMessageKind.USER && ThreadRemoteReportsParser.parse(item.body) == null) {
            ThreadPlainUserRowInput(
                item = item,
                footer = ThreadUserMessageFooter(
                    intentBadge = steerIntentBadge(row.message.intent, row.message.isUnread),
                    pending = false,
                ),
            )
        } else {
            null
        }
    }
    else -> null
}
