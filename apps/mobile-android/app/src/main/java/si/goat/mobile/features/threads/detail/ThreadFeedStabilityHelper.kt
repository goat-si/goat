package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.referentialEqualityPolicy
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalScrollCaptureInProgress
import si.goat.mobile.core.rpc.Beta18NoReplySuppression
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

/**
 * Explicit reflection-free Compose `LazyColumn` slot content types for [ThreadFeedList].
 * Prevents recycling `SelectionContainer`/`RichMarkdownDocument` assistant slots into system,
 * proposed-plan, or user-message slots on scroll (which can blank/cull items until relayout).
 */
internal enum class ThreadFeedRowContentType {
    USER_MESSAGE,
    ASSISTANT_MESSAGE,
    PROPOSED_PLAN,
    SYSTEM_MESSAGE,
    SESSION_CLEARED,
    RUN_FOLD,
    MCP_APP,
    HTML_RENDER,
    WORKING,
    WORK_GROUP,
    WORK_ROW,
    SUBAGENTS,
    TURN_THREAD_CARDS,
    THINKING,
    ERROR_ROW,
}

/**
 * Strips rows that would emit zero Compose layout nodes (suppressed settled assistant replies or
 * unattached MCP app rows) BEFORE entering `LazyColumn.items(...)`, so `LazyColumn(reverseLayout = true)`
 * never measures 0-placeable ghost slots that blank or mis-anchor rows on open/scroll.
 */
internal fun filterVisibleFeedRows(
    rows: List<ThreadFeedRow>,
    hasRichScopeThreadId: Boolean = true,
): List<ThreadFeedRow> {
    if (rows.isEmpty()) return emptyList()
    return rows.filter { row ->
        when (row) {
            is ThreadFeedRow.McpApp -> hasRichScopeThreadId
            is ThreadFeedRow.Message -> {
                val item = row.message.item
                if (item.kind != ThreadMessageKind.ASSISTANT || item.isStreaming || item.attachments.isNotEmpty()) {
                    true
                } else if (isSessionClearedEntryId(item.id) || isProposedPlanFeedItem(item)) {
                    true
                } else {
                    !Beta18NoReplySuppression.isSuppressedSettledAssistant(item.body) &&
                        ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(item.body).isNotBlank()
                }
            }
            else -> true
        }
    }
}

/** Compose draws the same scroll target for every tile. Folding a command can detach that target mid-capture. */
@Composable
internal fun rememberVisibleFeedRows(
    listState: LazyListState,
    rows: List<ThreadFeedRow>,
    hasRichScopeThreadId: Boolean,
): List<ThreadFeedRow> {
    val visible = remember(rows, hasRichScopeThreadId) { filterVisibleFeedRows(rows, hasRichScopeThreadId) }
    val displayed = remember(listState, hasRichScopeThreadId) { mutableStateOf(visible, referentialEqualityPolicy()) }
    if (LocalScrollCaptureInProgress.current) return displayed.value
    SideEffect { displayed.value = visible }
    return visible
}

/** Where [isTarget] is in the list, counted from the newest row. The list leaves some of [rows] out, so their own index does not fit. */
internal fun feedListIndexOf(rows: List<ThreadFeedRow>, isTarget: (ThreadFeedRow) -> Boolean): Int =
    filterVisibleFeedRows(rows).asReversed().indexOfFirst(isTarget)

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

/** The request that sent the message in this row, or null when nobody named one. */
private fun requestOf(row: ThreadFeedRow): String? = when (row) {
    is ThreadFeedRow.PendingMessage -> row.item.clientRequestId?.trim()?.ifEmpty { null }
    is ThreadFeedRow.Message -> if (row.message.item.kind == ThreadMessageKind.USER) AcceptedRequestIds.requestOf(row.message.item.id) else null
    else -> null
}

/**
 * Takes messages out of the outbox part of the feed whose copy from the computer already shows, so nobody sees one twice.
 *
 * The request id decides, whatever came after the message. Without one the uploaded files do, and then the text of the last
 * row, each match once. A failed message ([OutboxStatus.FAILED]) stays, because it offers Retry, and so does one that waits in
 * the computer's own queue. A message that waits for another try goes only by its request id.
 */
internal fun suppressEchoedOutboxItems(
    existingRows: List<ThreadFeedRow>,
    outbox: List<OutboxMessageItem>,
): List<OutboxMessageItem> {
    if (outbox.isEmpty() || existingRows.isEmpty()) return outbox
    val shownRequests = existingRows.mapNotNullTo(HashSet(), ::requestOf)
    val echoedAttachmentCounts = HashMap<String, Int>()
    for (row in existingRows) {
        if (row !is ThreadFeedRow.Message || row.message.item.kind != ThreadMessageKind.USER) continue
        if (requestOf(row) != null) continue
        val sig = uploadedAttachmentSignature(row.message.item.attachments) ?: continue
        echoedAttachmentCounts[sig] = (echoedAttachmentCounts[sig] ?: 0) + 1
    }

    val tailContentRow = existingRows.lastOrNull { row ->
        row !is ThreadFeedRow.Working && row !is ThreadFeedRow.Thinking
    }
    val tailUserText = (tailContentRow as? ThreadFeedRow.Message)
        ?.message
        ?.item
        ?.takeIf { it.kind == ThreadMessageKind.USER && it.attachments.isEmpty() && AcceptedRequestIds.requestOf(it.id) == null }
        ?.body
        ?.trim()
        ?.takeIf { it.isNotEmpty() }
    var consumedTailTextEcho = false

    return outbox.filterNot { pending ->
        if (pending.status == OutboxStatus.FAILED || ThreadControlCoordinator.isServerQueuedInputId(pending.id)) return@filterNot false
        if (pending.clientRequestId != null && pending.clientRequestId in shownRequests) return@filterNot true
        if (pending.status != OutboxStatus.SENDING) return@filterNot false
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
    requestOf(row)?.let { return "user-req:$it" }
    val attachments = when (row) {
        is ThreadFeedRow.PendingMessage -> row.item.attachments
        is ThreadFeedRow.Message -> if (row.message.item.kind == ThreadMessageKind.USER) row.message.item.attachments else emptyList()
        else -> emptyList()
    }
    val sig = uploadedAttachmentSignature(attachments) ?: return null
    return "user-att:$sig"
}

/**
 * Gives each row of [rows] (newest first) its key in the list. A waiting message and the computer's copy of it, with the same request or
 * the same uploaded files, share one, so the row and its pictures stay as they are when the copy takes over.
 *
 * A row keeps the key it has in [previous], and rows that have the same key of their own are numbered from the oldest. The list finds a
 * reader's place by the key, so a new row must never take the key of an older one.
 */
internal fun deduplicateStableFeedRowKeys(rows: List<ThreadFeedRow>, previous: Map<String, String> = emptyMap()): List<Pair<String, ThreadFeedRow>> {
    if (rows.isEmpty()) return emptyList()
    val uses = HashMap<String, Int>(rows.size)
    rows.forEach { uses[it.key] = (uses[it.key] ?: 0) + 1 }
    val taken = HashSet<String>(rows.size)
    val keys = arrayOfNulls<String>(rows.size)
    rows.forEachIndexed { index, row ->
        if (uses[row.key] == 1) previous[row.key]?.takeIf(taken::add)?.let { keys[index] = it }
    }
    for (index in rows.indices.reversed()) {
        if (keys[index] != null) continue
        val base = stableAttachmentRowKeyOrNull(rows[index])?.takeIf { it !in taken } ?: rows[index].key
        var key = base
        var repeat = 0
        while (!taken.add(key)) key = "$base#${++repeat}"
        keys[index] = key
    }
    return rows.mapIndexed { index, row -> requireNotNull(keys[index]) to row }
}

/**
 * Maps both optimistic [ThreadFeedRow.PendingMessage] and echoed server user [ThreadFeedRow.Message]
 * rows to a single Compose `LazyColumn` `contentType` so slot recycling preserves user photo layout
 * and image state across the pending -> confirmed handoff.
 */
internal fun stableFeedRowContentType(row: ThreadFeedRow): Any = when (row) {
    is ThreadFeedRow.PendingMessage -> ThreadFeedRowContentType.USER_MESSAGE
    is ThreadFeedRow.Message -> {
        val item = row.message.item
        when {
            isSessionClearedEntryId(item.id) -> ThreadFeedRowContentType.SESSION_CLEARED
            item.kind == ThreadMessageKind.USER -> ThreadFeedRowContentType.USER_MESSAGE
            isProposedPlanFeedItem(item) -> ThreadFeedRowContentType.PROPOSED_PLAN
            item.kind == ThreadMessageKind.SYSTEM -> ThreadFeedRowContentType.SYSTEM_MESSAGE
            else -> ThreadFeedRowContentType.ASSISTANT_MESSAGE
        }
    }
    is ThreadFeedRow.RunFold -> ThreadFeedRowContentType.RUN_FOLD
    is ThreadFeedRow.McpApp -> ThreadFeedRowContentType.MCP_APP
    is ThreadFeedRow.HtmlRender -> ThreadFeedRowContentType.HTML_RENDER
    is ThreadFeedRow.Working, is ThreadFeedRow.CutOffBySteer -> ThreadFeedRowContentType.WORKING
    is ThreadFeedRow.WorkGroup -> ThreadFeedRowContentType.WORK_GROUP
    is ThreadFeedRow.WorkRow -> ThreadFeedRowContentType.WORK_ROW
    is ThreadFeedRow.Subagents -> ThreadFeedRowContentType.SUBAGENTS
    is ThreadFeedRow.TurnThreadCards -> ThreadFeedRowContentType.TURN_THREAD_CARDS
    is ThreadFeedRow.Thinking -> ThreadFeedRowContentType.THINKING
    is ThreadFeedRow.ErrorRow -> ThreadFeedRowContentType.ERROR_ROW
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
                attachments = row.item.attachments, quote = row.item.quote, hostMessageId = row.item.hostMessageId,
            ),
            footer = ThreadUserMessageFooter(
                intentBadge = steerIntentBadge(row.item.intent, true),
                pending = true,
                waitReason = row.waitReason,
                onRetry = if (row.canRetry) ({ actions.onRetryPending(row.item.id) }) else null,
                onEditPending = if (row.canEdit) ({ actions.onEditPending(row.item.id) }) else null,
                onPromoteToSteer = if (isServerQueued && row.canEdit && row.item.canSteerNow) {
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

/**
 * The message the composer is sending. The list goes to its end for that one and for nothing else, so the send says so itself: a row
 * with a message of this person can also come with a refresh, a reconnect or another branch.
 */
internal class ThreadComposerSends(private val nowMs: () -> Long = { System.nanoTime() / 1_000_000L }) {
    private var sentAt: Long? = null

    fun sending() { sentAt = nowMs() }

    /** The computer did not take the message, or the person began to read something else. */
    fun forget() { sentAt = null }

    /** True once for each send, when its row comes soon enough to belong to it. */
    fun take(): Boolean = sentAt.also { sentAt = null }?.let { nowMs() - it <= ROW_FOLLOWS_MS } == true

    private companion object {
        const val ROW_FOLLOWS_MS = 10_000L
    }
}

/**
 * Finds the rows of messages this phone just sent. Other changes of the newest message are not one: the computer's copy of a message, one taken back from the queue, one from another device, and one that
 * comes with an earlier page.
 */
internal class ThreadOwnSends(rows: List<ThreadFeedRow>) {
    private val seen = HashSet<String>()

    /** When the newest message was written that was here before. */
    private var newestAt = Long.MIN_VALUE

    init {
        hasNew(rows)
    }

    /** True once for each new message. */
    fun hasNew(rows: List<ThreadFeedRow>): Boolean {
        val before = newestAt
        rows.forEach { row -> if (row is ThreadFeedRow.Message) newestAt = maxOf(newestAt, row.message.createdAt) }
        return rows.count { row -> ownSend(row)?.let(seen::add) == true && !(row is ThreadFeedRow.Message && row.message.createdAt < before) } > 0
    }

    private fun ownSend(row: ThreadFeedRow): String? {
        val request = requestOf(row)
        return when (row) {
            is ThreadFeedRow.PendingMessage -> (request ?: row.item.id).takeUnless { ThreadControlCoordinator.isServerQueuedInputId(row.item.id) }
            // A quick answer can put the computer's copy on screen before the waiting one was drawn.
            is ThreadFeedRow.Message -> request?.takeIf(SentRequests::contains)
            else -> null
        }
    }
}
