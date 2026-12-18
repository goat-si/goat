package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ComposerModelOption
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.ComposerSuggestion
import si.goat.mobile.core.OutboxMessageItem
import si.goat.mobile.core.SuggestionTrigger
import si.goat.mobile.core.ThreadFeedItem

sealed interface MarkdownBlock {
    data class Heading(val text: String) : MarkdownBlock
    data class Bullet(val text: String) : MarkdownBlock
    data class CodeBlock(val language: String?, val code: String) : MarkdownBlock
    data class Paragraph(val text: String) : MarkdownBlock
}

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
    val nextAttachmentSeq: Int = 1,
    val expandedToolCallIds: Set<String> = emptySet(),
    val draftAskAnswers: Map<String, String> = emptyMap(),
) {
    val isIdleAndEmpty: Boolean
        get() = !isSending &&
            draftText.isEmpty() &&
            attachments.isEmpty() &&
            expandedToolCallIds.isEmpty() &&
            draftAskAnswers.isEmpty()
}

data class ThreadSendReservation(
    val revision: Long,
    val draftText: String,
    val attachments: List<ComposerAttachment>,
)

/**
 * Shared per-thread draft & in-flight send coordinator backed by a bounded LRU map.
 *
 * Keeping [ThreadDraftEntry.draftRevision], [ThreadDraftEntry.isSending], and
 * [ThreadDraftEntry.nextAttachmentSeq] here ensures:
 * - A suspended send cannot be duplicated across A -> B -> A thread switches.
 * - Late acknowledgements only clear the exact revision they submitted.
 * - Restored attachments never suffer ID collisions.
 */
class ThreadDraftStore(
    private val maxEntries: Int = 32,
) {
    private val lock = Any()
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
        val reservation = ThreadSendReservation(
            revision = current.draftRevision,
            draftText = current.draftText,
            attachments = current.attachments,
        )
        flow.value = current.copy(isSending = true)
        reservation
    }

    fun finishSend(
        threadId: String,
        reservation: ThreadSendReservation,
        clearDraftIfUnchanged: Boolean,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        val shouldClear = clearDraftIfUnchanged && current.draftRevision == reservation.revision
        flow.value = if (shouldClear) {
            current.copy(
                draftText = "",
                attachments = emptyList(),
                draftRevision = current.draftRevision + 1L,
                isSending = false,
            )
        } else {
            current.copy(isSending = false)
        }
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
            if (id != keepThreadId && !flow.value.isSending && flow.subscriptionCount.value == 0) {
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
    val expandedToolCallIds: Set<String> = emptySet(),
    val draftAskAnswers: Map<String, String> = emptyMap(),
    val showModelPickerSheet: Boolean = false,
    val showAttachPickerSheet: Boolean = false,
    val feedbackMessage: String? = null,
    val hasSnapshot: Boolean = false,
) {
    val canSend: Boolean
        get() = hasSnapshot && !isSending && (draftText.isNotBlank() || attachments.isNotEmpty())
}

/**
 * Pure deterministic parser splitting thread message markdown into paragraphs, headings, bullets,
 * and fenced code blocks (supporting unclosed streaming code fences cleanly).
 */
internal fun parseMarkdownBlocks(raw: String): List<MarkdownBlock> {
    if (raw.isEmpty()) return emptyList()
    val lines = raw.lines()
    val blocks = mutableListOf<MarkdownBlock>()
    var i = 0
    while (i < lines.size) {
        val line = lines[i]
        val trimmed = line.trimStart()
        when {
            trimmed.startsWith("```") -> {
                val lang = trimmed.removePrefix("```").trim().takeIf { it.isNotEmpty() }
                val codeLines = mutableListOf<String>()
                i++
                while (i < lines.size && !lines[i].trimStart().startsWith("```")) {
                    codeLines.add(lines[i])
                    i++
                }
                if (i < lines.size && lines[i].trimStart().startsWith("```")) {
                    i++
                }
                blocks.add(MarkdownBlock.CodeBlock(language = lang, code = codeLines.joinToString("\n")))
            }
            trimmed.startsWith("# ") || trimmed.startsWith("## ") || trimmed.startsWith("### ") -> {
                blocks.add(MarkdownBlock.Heading(trimmed.trimStart('#').trim()))
                i++
            }
            trimmed.startsWith("- ") || trimmed.startsWith("* ") -> {
                blocks.add(MarkdownBlock.Bullet(trimmed.drop(2).trim()))
                i++
            }
            trimmed.isEmpty() -> {
                i++
            }
            else -> {
                val paraLines = mutableListOf(line)
                i++
                while (i < lines.size) {
                    val nextTrimmed = lines[i].trimStart()
                    if (nextTrimmed.isEmpty() ||
                        nextTrimmed.startsWith("```") ||
                        nextTrimmed.startsWith("# ") ||
                        nextTrimmed.startsWith("## ") ||
                        nextTrimmed.startsWith("### ") ||
                        nextTrimmed.startsWith("- ") ||
                        nextTrimmed.startsWith("* ")
                    ) {
                        break
                    }
                    paraLines.add(lines[i])
                    i++
                }
                blocks.add(MarkdownBlock.Paragraph(paraLines.joinToString("\n")))
            }
        }
    }
    return blocks
}

/**
 * Detects an active trailing `@mention` or `/slash` token at the end of the draft text.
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
