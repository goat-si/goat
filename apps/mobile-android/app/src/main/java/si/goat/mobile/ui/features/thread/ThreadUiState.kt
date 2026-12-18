package si.goat.mobile.ui.features.thread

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
    val expandedToolCallIds: Set<String> = emptySet(),
    val draftAskAnswers: Map<String, String> = emptyMap(),
)

/**
 * Bounded in-memory LRU cache retaining unsent drafts and tool-expansion state across A -> B -> A
 * thread switches within a workspace session.
 */
class ThreadDraftStore(
    private val maxEntries: Int = 32,
) {
    private val entries = object : LinkedHashMap<String, ThreadDraftEntry>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, ThreadDraftEntry>?): Boolean =
            size > maxEntries
    }

    @Synchronized
    fun get(threadId: String): ThreadDraftEntry = entries[threadId] ?: ThreadDraftEntry()

    @Synchronized
    fun put(threadId: String, entry: ThreadDraftEntry) {
        if (entry.draftText.isEmpty() &&
            entry.attachments.isEmpty() &&
            entry.expandedToolCallIds.isEmpty() &&
            entry.draftAskAnswers.isEmpty()
        ) {
            entries.remove(threadId)
        } else {
            entries[threadId] = entry
        }
    }

    @Synchronized
    fun clear() {
        entries.clear()
    }

    @Synchronized
    fun size(): Int = entries.size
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
