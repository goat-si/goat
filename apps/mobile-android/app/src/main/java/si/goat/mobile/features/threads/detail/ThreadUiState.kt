package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.agents.SubagentPillSegment
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.parseRichBlocks

sealed interface MarkdownBlock {
    data class Heading(val text: String, val level: Int = 2) : MarkdownBlock
    data class Bullet(val text: String) : MarkdownBlock
    data class CodeBlock(val language: String?, val code: String) : MarkdownBlock
    data class Paragraph(val text: String) : MarkdownBlock
}

sealed interface ThreadFeedLoadState {
    data object Loading : ThreadFeedLoadState
    data object Ready : ThreadFeedLoadState
    data class Error(val message: String) : ThreadFeedLoadState
}

internal data class ThreadActionReservation(
    val actionId: String,
    val token: Long,
)

data class ActiveTriggerQuery(
    val trigger: SuggestionTrigger,
    val startIndex: Int,
    val query: String,
)

data class ThreadDraftEntry(
    val draftText: String = "",
    val attachments: List<ComposerAttachment> = emptyList(),
    val draftRevision: Long = 0L,
    val isSending: Boolean = false,
    val sendReservationToken: Long = 0L,
    val nextAttachmentSeq: Int = 1,
    val expandedToolCallIds: Set<String> = emptySet(),
    val expandedRunFoldIds: Set<String> = emptySet(),
    val expandedWorkGroupIds: Set<String> = emptySet(),
    val expandedSubagentGroupIds: Set<String> = emptySet(),
    val inFlightActionTokens: Map<String, Long> = emptyMap(),
    val actionErrors: Map<String, String> = emptyMap(),
) {
    val inFlightActionIds: Set<String>
        get() = inFlightActionTokens.keys

    val isIdleAndEmpty: Boolean
        get() = !isSending &&
            draftText.isEmpty() &&
            attachments.isEmpty() &&
            expandedToolCallIds.isEmpty() &&
            expandedRunFoldIds.isEmpty() &&
            expandedWorkGroupIds.isEmpty() &&
            expandedSubagentGroupIds.isEmpty() &&
            inFlightActionTokens.isEmpty() &&
            actionErrors.isEmpty()
}

data class ThreadSendReservation(
    val revision: Long,
    val draftText: String,
    val attachments: List<ComposerAttachment>,
    val token: Long = 0L,
)

/**
 * Shared per-thread draft & in-flight action/send coordinator backed by a bounded LRU map.
 *
 * Every reservation carries a unique monotonic token so cancellation cleanup and completion
 * handlers are strictly idempotent and can never release a newer reservation.
 */
class ThreadDraftStore(
    private val maxEntries: Int = 32,
) {
    private val lock = Any()
    private val nextReservationToken = AtomicLong(0L)
    private val flows = LinkedHashMap<String, MutableStateFlow<ThreadDraftEntry>>(16, 0.75f, true)

    fun observe(threadId: String): StateFlow<ThreadDraftEntry> = synchronized(lock) {
        getOrCreateLocked(threadId).asStateFlow()
    }

    fun get(threadId: String): ThreadDraftEntry = synchronized(lock) {
        flows[threadId]?.value ?: ThreadDraftEntry()
    }

    fun put(threadId: String, entry: ThreadDraftEntry) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        flow.value = entry
        pruneLocked(keepThreadId = threadId)
    }

    fun mutate(threadId: String, transform: (ThreadDraftEntry) -> ThreadDraftEntry): ThreadDraftEntry =
        synchronized(lock) {
            val flow = getOrCreateLocked(threadId)
            val next = transform(flow.value)
            flow.value = next
            pruneLocked(keepThreadId = threadId)
            next
        }

    fun tryReserveSend(threadId: String): ThreadSendReservation? = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (current.isSending) return null
        val token = nextReservationToken.incrementAndGet()
        val reservation = ThreadSendReservation(
            revision = current.draftRevision,
            draftText = current.draftText,
            attachments = current.attachments,
            token = token,
        )
        flow.value = current.copy(isSending = true, sendReservationToken = token)
        reservation
    }

    fun finishSend(
        threadId: String,
        reservation: ThreadSendReservation,
        clearDraftIfUnchanged: Boolean,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (!current.isSending) return@synchronized
        if (reservation.token != 0L && current.sendReservationToken != reservation.token) {
            return@synchronized
        }
        val shouldClear = clearDraftIfUnchanged && current.draftRevision == reservation.revision
        flow.value = if (shouldClear) {
            current.copy(
                draftText = "",
                attachments = emptyList(),
                draftRevision = current.draftRevision + 1L,
                isSending = false,
                sendReservationToken = 0L,
            )
        } else {
            current.copy(isSending = false, sendReservationToken = 0L)
        }
        pruneLocked(keepThreadId = threadId)
    }

    internal fun tryReserveAction(threadId: String, actionId: String): ThreadActionReservation? =
        synchronized(lock) {
            val flow = getOrCreateLocked(threadId)
            val current = flow.value
            if (actionId in current.inFlightActionTokens) return null
            val token = nextReservationToken.incrementAndGet()
            flow.value = current.copy(
                inFlightActionTokens = current.inFlightActionTokens + (actionId to token),
                actionErrors = current.actionErrors - actionId,
            )
            ThreadActionReservation(actionId = actionId, token = token)
        }

    internal fun finishAction(
        threadId: String,
        reservation: ThreadActionReservation,
        errorMessage: String? = null,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (current.inFlightActionTokens[reservation.actionId] != reservation.token) return@synchronized
        val nextErrors = if (errorMessage != null) {
            current.actionErrors + (reservation.actionId to errorMessage)
        } else {
            current.actionErrors - reservation.actionId
        }
        flow.value = current.copy(
            inFlightActionTokens = current.inFlightActionTokens - reservation.actionId,
            actionErrors = nextErrors,
        )
        pruneLocked(keepThreadId = threadId)
    }

    /**
     * Ownership-checked cancellation cleanup: releases ONLY the exact reservation identified by
     * `(actionId, token)` so a stale completion callback can never free a newer reservation.
     */
    internal fun releaseInFlightAction(
        threadId: String,
        actionId: String,
        token: Long,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (current.inFlightActionTokens[actionId] == token) {
            flow.value = current.copy(
                inFlightActionTokens = current.inFlightActionTokens - actionId,
            )
            pruneLocked(keepThreadId = threadId)
        }
    }

    fun setActionError(
        threadId: String,
        actionId: String,
        errorMessage: String?,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        val nextErrors = if (errorMessage != null) {
            current.actionErrors + (actionId to errorMessage)
        } else {
            current.actionErrors - actionId
        }
        flow.value = current.copy(actionErrors = nextErrors)
        pruneLocked(keepThreadId = threadId)
    }

    fun clear() = synchronized(lock) {
        flows.values.forEach { it.value = ThreadDraftEntry() }
        flows.clear()
    }

    fun size(): Int = synchronized(lock) {
        flows.values.count { !it.value.isIdleAndEmpty }
    }

    private fun getOrCreateLocked(threadId: String): MutableStateFlow<ThreadDraftEntry> =
        flows.getOrPut(threadId) { MutableStateFlow(ThreadDraftEntry()) }

    private fun pruneLocked(keepThreadId: String) {
        val iterator = flows.entries.iterator()
        while (flows.size > maxEntries && iterator.hasNext()) {
            val (id, flow) = iterator.next()
            val entry = flow.value
            if (id != keepThreadId &&
                !entry.isSending &&
                entry.inFlightActionTokens.isEmpty() &&
                flow.subscriptionCount.value == 0
            ) {
                iterator.remove()
            }
        }
    }
}

data class ThreadUiState(
    val threadId: String = "",
    val title: String = "Thread",
    val environmentName: String = "",
    val modelLabel: String = "",
    val isStreaming: Boolean = false,
    val isOffline: Boolean = false,
    val isSending: Boolean = false,
    val items: List<ThreadFeedItem> = emptyList(),
    val unreadBelowCount: Int = 0,
    val outbox: List<OutboxMessageItem> = emptyList(),
    val draftText: String = "",
    val attachments: List<ComposerAttachment> = emptyList(),
    val composerSelection: ComposerSelection = ComposerSelection(),
    val availableModels: List<ComposerModelOption> = emptyList(),
    val activeTrigger: ActiveTriggerQuery? = null,
    val autocompleteSuggestions: List<ComposerSuggestion> = emptyList(),
    val popoverState: ComposerPopoverState? = null,
    val expandedToolCallIds: Set<String> = emptySet(),
    val expandedRunFoldIds: Set<String> = emptySet(),
    val expandedWorkGroupIds: Set<String> = emptySet(),
    val expandedSubagentGroupIds: Set<String> = emptySet(),
    val runBoundaries: List<ThreadRunBoundary> = emptyList(),
    val presentationRows: List<ThreadFeedPresentationRow> = emptyList(),
    val subagentPill: SubagentPillSegment? = null,
    val showModelPickerSheet: Boolean = false,
    val showAttachPickerSheet: Boolean = false,
    val feedbackMessage: String? = null,
    val hasSnapshot: Boolean = false,
    val hasPendingApproval: Boolean = false,
    val localWorkspaceAvailable: Boolean = false,
    val projectName: String = "",
    val inFlightActionIds: Set<String> = emptySet(),
    val actionErrors: Map<String, String> = emptyMap(),
    val feedLoadState: ThreadFeedLoadState =
        if (hasSnapshot) ThreadFeedLoadState.Ready else ThreadFeedLoadState.Loading,
) {
    val canSend: Boolean
        get() = hasSnapshot && !isSending && (draftText.isNotBlank() || attachments.isNotEmpty())

}

/** User bubbles keep their compact typography. Use the shared fence grammar for every message (N19-408). */
internal fun parseMarkdownBlocks(raw: String): List<MarkdownBlock> {
    val blocks = parseRichBlocks(raw)
    return buildList {
        blocks.forEachIndexed { index, block ->
            when (block) {
                is RichBlock.Heading -> add(MarkdownBlock.Heading(block.text, block.level))
                is RichBlock.Paragraph -> add(MarkdownBlock.Paragraph(block.text))
                is RichBlock.ListBlock -> if (!block.ordered) {
                    block.items.forEach { add(MarkdownBlock.Bullet(it)) }
                } else {
                    block.items.forEachIndexed { i, text -> add(MarkdownBlock.Paragraph("${block.start + i}. $text")) }
                }
                is RichBlock.Fence -> add(MarkdownBlock.CodeBlock(block.info.ifBlank { null }, block.code))
                else -> {
                    val end = blocks.getOrNull(index + 1)?.sourceOffset ?: raw.length
                    val start = block.sourceOffset.coerceIn(0, raw.length)
                    val clampedEnd = end.coerceIn(start, raw.length)
                    val fallbackText = raw.substring(start, clampedEnd).trimEnd()
                    if (fallbackText.isNotEmpty()) add(MarkdownBlock.Paragraph(fallbackText))
                }
            }
        }
    }
}

/**
 * Detects an active trailing `@mention`, `/slash`, `$skill`, or `#pr` token at the end of the draft text (`S2-05`).
 */
internal fun detectActiveComposerTrigger(draftText: String): ActiveTriggerQuery? {
    if (draftText.isEmpty() || draftText.last().isWhitespace()) return null
    val lastWhitespace = draftText.lastIndexOfAny(charArrayOf(' ', '\n', '\t'))
    val tokenStart = lastWhitespace + 1
    if (tokenStart >= draftText.length) return null
    val token = draftText.substring(tokenStart)
    val trigger = when (token.firstOrNull()) {
        '@' -> SuggestionTrigger.MENTION
        '/' -> if (tokenStart == 0) SuggestionTrigger.SLASH else null
        '$' -> SuggestionTrigger.SKILL
        '#' -> SuggestionTrigger.PULL_REQUEST
        else -> null
    } ?: return null
    return ActiveTriggerQuery(
        trigger = trigger,
        startIndex = tokenStart,
        query = token.drop(1).lowercase(),
    )
}

internal fun filterComposerSuggestions(
    suggestions: List<ComposerSuggestion>,
    activeTrigger: ActiveTriggerQuery?,
): List<ComposerSuggestion> {
    if (activeTrigger == null) return emptyList()
    return suggestions.filter { item ->
        item.trigger == activeTrigger.trigger &&
            (activeTrigger.query.isEmpty() ||
                item.title.lowercase().contains(activeTrigger.query) ||
                item.subtitle.lowercase().contains(activeTrigger.query))
    }
}

/** Git controls show only once the thread is known to have a local workspace (pass 7 N8-304). */
internal fun threadLocalWorkspaceAvailable(snapshot: ThreadDetailSnapshot?): Boolean =
    snapshot?.localWorkspaceAvailable == true

/** Restoring an outbox from a previous draft store can reuse an id already assigned in this draft. */
internal fun ThreadDraftEntry.appendDraftFiles(files: List<ComposerAttachment>): ThreadDraftEntry {
    val ids = attachments.mapTo(hashSetOf()) { it.id }
    var next = nextAttachmentSeq
    val added = files.map { file ->
        if (file.id.isNotBlank() && ids.add(file.id)) file else {
            var id: String
            do { id = "att-" + next++ } while (!ids.add(id))
            file.copy(id = id)
        }
    }
    return copy(attachments = attachments + added, nextAttachmentSeq = next, draftRevision = draftRevision + 1)
}
