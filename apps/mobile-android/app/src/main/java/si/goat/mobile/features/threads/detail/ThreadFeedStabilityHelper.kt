package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.layout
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

/** Where [isTarget] is in the list, counted from the newest row. The list leaves some of [rows] out, so their own index does not fit. */
internal fun feedListIndexOf(rows: List<ThreadFeedRow>, isTarget: (ThreadFeedRow) -> Boolean): Int =
    filterVisibleFeedRows(rows).asReversed().indexOfFirst(isTarget)

/**
 * Decides whether `ThreadFeedList`'s `LazyColumn(reverseLayout = true)` must immediately anchor to
 * index `0` so newly opened/populated or shrunk feeds never render blank/culled rows until an IME
 * resize (composer tap) triggers a relayout.
 */
internal fun shouldRecoverFeedScrollAnchor(
    previousRowCount: Int,
    currentRowCount: Int,
    firstVisibleItemIndex: Int,
    totalItemsCount: Int,
    visibleItemsCount: Int,
    isScrollInProgress: Boolean,
    wasPinnedToBottom: Boolean = false,
    previousBottomKey: String? = null,
    currentBottomKey: String? = null,
): Boolean {
    if (currentRowCount <= 0) return false
    if (totalItemsCount > 0 && visibleItemsCount == 0) return true
    // On first mount/open (0 -> N rows), only anchor to 0 if `listState` does not already hold an
    // active in-bounds scrolled-up position (guards against re-entry yanking after composition exit).
    if (previousRowCount == 0 && !isScrollInProgress && (firstVisibleItemIndex == 0 || visibleItemsCount == 0)) {
        return true
    }
    // Compose anchors by key, so rows that arrive together move the pinned bottom up by their count;
    // never yank a user who scrolled deeper into history.
    if (
        wasPinnedToBottom &&
        !isScrollInProgress &&
        firstVisibleItemIndex <= maxOf(1, currentRowCount - previousRowCount) &&
        previousBottomKey != null &&
        currentBottomKey != null &&
        previousBottomKey != currentBottomKey
    ) {
        return true
    }
    return false
}

/** The row to bring back: the newest one for a person who is at the end, otherwise the one nearest to where the reader was. */
internal fun feedRecoveryTarget(firstVisibleItemIndex: Int, rowCount: Int, isOpening: Boolean, isPinned: Boolean): Int =
    if (isOpening || isPinned) 0 else firstVisibleItemIndex.coerceIn(0, maxOf(0, rowCount - 1))

/**
 * Keeps `ThreadFeedList`'s `LazyColumn(reverseLayout = true)` anchored so opening a thread,
 * streaming/appending tail rows while at the bottom, or shrinking/replacing rows never leaves the
 * viewport blank or culled until an IME resize (composer tap) forces relayout.
 */
@Composable
internal fun FeedScrollAnchorGuard(
    listState: LazyListState,
    rowCount: Int,
    bottomRowKey: String?,
) {
    var prevRowCount by remember(listState) { mutableIntStateOf(0) }
    var prevBottomKey by remember(listState) { mutableStateOf<String?>(null) }
    var lastSettledAtBottom by remember(listState) {
        mutableStateOf(listState.firstVisibleItemIndex == 0 && listState.firstVisibleItemScrollOffset == 0)
    }
    val currentlyEmptyViewport by remember(listState) {
        derivedStateOf {
            val info = listState.layoutInfo
            info.totalItemsCount > 0 && info.visibleItemsInfo.none { it.size > 0 }
        }
    }
    val currentlyAtBottom by remember(listState) {
        derivedStateOf {
            listState.firstVisibleItemIndex == 0 && listState.firstVisibleItemScrollOffset == 0
        }
    }
    LaunchedEffect(listState, currentlyAtBottom, listState.isScrollInProgress, bottomRowKey) {
        if (listState.isScrollInProgress && !currentlyAtBottom) {
            // Immediately release bottom-pin the moment the user begins scrolling up so a concurrent
            // streaming tail arrival on the same frame as scroll end can never yank them back.
            lastSettledAtBottom = false
        } else if (!listState.isScrollInProgress && bottomRowKey == prevBottomKey) {
            lastSettledAtBottom = currentlyAtBottom
        }
    }
    LaunchedEffect(listState, rowCount, bottomRowKey, currentlyEmptyViewport) {
        val layoutInfo = listState.layoutInfo
        val recover = shouldRecoverFeedScrollAnchor(
            previousRowCount = prevRowCount,
            currentRowCount = rowCount,
            firstVisibleItemIndex = listState.firstVisibleItemIndex,
            totalItemsCount = layoutInfo.totalItemsCount,
            // A streaming answer without words yet has no height, and nobody sees it.
            visibleItemsCount = layoutInfo.visibleItemsInfo.count { it.size > 0 },
            isScrollInProgress = listState.isScrollInProgress,
            wasPinnedToBottom = lastSettledAtBottom || currentlyAtBottom,
            previousBottomKey = prevBottomKey,
            currentBottomKey = bottomRowKey,
        )
        if (recover) {
            val target = feedRecoveryTarget(listState.firstVisibleItemIndex, rowCount, isOpening = prevRowCount == 0, isPinned = lastSettledAtBottom || currentlyAtBottom)
            listState.scrollToItem(target)
            lastSettledAtBottom = target == 0
        } else if (!listState.isScrollInProgress) {
            lastSettledAtBottom = currentlyAtBottom
        }
        prevRowCount = rowCount
        prevBottomKey = bottomRowKey
    }
}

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
 * Produces strictly unique, transition-stable `LazyColumn` keys from sending to echo: when a `PendingMessage`
 * is replaced by the computer's `USER` message of the same request, or with the same uploaded files, both share one stable key so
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

/**
 * Says when the list goes to its end for a message this person just sent here. Everything else that changes the newest message
 * leaves a reader where he is: the computer's copy of a message, one taken back from the queue, one from another device, and one that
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

/**
 * Keeps the words still under a person who scrolled up inside the newest row while it is written. The list is laid out from its end, so a
 * reply that grows would push them up, and one that is drawn shorter for a moment would pull them down. The difference goes into the
 * scroll offset before the frame is drawn. It goes on the newest row itself: the list measures its rows without its own modifiers.
 */
internal fun Modifier.keepReadingPlace(listState: LazyListState, row: FeedRowGrowth): Modifier = this then Modifier.layout { measurable, constraints ->
    val placeable = measurable.measure(constraints)
    row.measured(placeable.height)
    layout(placeable.width, placeable.height) {
        placeable.place(0, 0)
        // Not while measuring: the list writes its own offset when it is done with its rows.
        val growth = row.take()
        if (growth != 0) {
            Snapshot.withoutReadObservation {
                val offset = listState.firstVisibleItemScrollOffset
                if (listState.firstVisibleItemIndex == 0 && offset > 0 && !listState.isScrollInProgress) {
                    listState.requestScrollToItem(0, (offset + growth).coerceAtLeast(1))
                }
            }
        }
    }
}

/** How much a row grew since it was placed last. */
internal class FeedRowGrowth {
    private var height = 0
    private var growth = 0

    fun measured(next: Int) {
        if (height > 0) growth += next - height
        height = next
    }

    fun take(): Int = growth.also { growth = 0 }
}
