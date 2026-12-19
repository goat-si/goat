package si.goat.mobile.features.conversationfind

import java.util.Locale

data class ConversationFindEntry(
    val id: String,
    val text: String,
)

data class ConversationFindMatch(
    val entryId: String,
    val occurrence: Int,
    val offset: Int,
    val length: Int,
    val plain: String,
)

private val FENCE = Regex("^[ \\t]*(?:```|~~~)[^\\n]*(?:\\n|$)", RegexOption.MULTILINE)
private val IMAGE = Regex("!\\[([^\\]]*)\\]\\([^)]*\\)")
private val LINK = Regex("\\[([^\\]]+)\\]\\([^)]*\\)")
private val HEADING_OR_QUOTE = Regex("^[ \\t]{0,3}(?:#{1,6}[ \\t]+|>[ \\t]?)", RegexOption.MULTILINE)
private val EMPHASIS = Regex("\\*\\*|__|~~|`")
private val WHITESPACE_RUN = Regex("\\s+")

/**
 * What a reader sees of a markdown message, closely enough for find.
 * Port of apps/mobile conversationFindMatches.ts plainFindText, in that order.
 */
fun plainFindText(markdown: String): String {
    val withoutFences = FENCE.replace(markdown, "")
    val withoutImages = IMAGE.replace(withoutFences) { match -> match.groupValues[1] }
    val withoutLinks = LINK.replace(withoutImages) { match -> match.groupValues[1] }
    val withoutMarkers = HEADING_OR_QUOTE.replace(withoutLinks, "")
    return EMPHASIS.replace(withoutMarkers, "")
}

private fun foldCharacters(text: String): String {
    return text.replace("ς", "σ").replace("‘", "'").replace("’", "'")
}

/**
 * Case and apostrophe fold from packages/goat2-client threadSearch.ts.
 * Locale.ROOT matches JS toLowerCase. A length-changing lowercase is folded per
 * code point and kept only when the UTF-16 length stays the same, except Turkish
 * I-with-dot, whose combining dot is dropped. No Unicode normalization.
 */
fun foldFindText(text: String): String {
    val lowered = foldCharacters(text.lowercase(Locale.ROOT))
    if (lowered.length == text.length) return lowered
    val out = StringBuilder(text.length)
    var index = 0
    while (index < text.length) {
        val codePoint = text.codePointAt(index)
        val character = String(Character.toChars(codePoint))
        val folded = foldCharacters(character.lowercase(Locale.ROOT)).replace("i̇", "i")
        if (folded.length == character.length) {
            out.append(folded)
        } else {
            out.append(character)
        }
        index += Character.charCount(codePoint)
    }
    return out.toString()
}

private fun findFoldedOffsets(text: String, query: String): List<Int> {
    if (text.isEmpty() || query.isEmpty()) return emptyList()
    val foldedText = foldFindText(text)
    val foldedQuery = foldFindText(query)
    if (foldedQuery.isEmpty()) return emptyList()
    val offsets = ArrayList<Int>()
    var cursor = 0
    val limit = foldedText.length - foldedQuery.length
    while (cursor <= limit) {
        val offset = foldedText.indexOf(foldedQuery, cursor)
        if (offset < 0) break
        offsets.add(offset)
        cursor = offset + foldedQuery.length
    }
    return offsets
}

/** Trimmed-empty query matches nothing. Scan and stored length use the untrimmed query. */
fun findConversationMatches(
    entries: List<ConversationFindEntry>,
    query: String,
): List<ConversationFindMatch> {
    if (query.trim().isEmpty()) return emptyList()
    val matches = ArrayList<ConversationFindMatch>()
    for (entry in entries) {
        if (entry.text.isEmpty()) continue
        val plain = plainFindText(entry.text)
        val offsets = findFoldedOffsets(plain, query)
        for (occurrence in offsets.indices) {
            matches.add(
                ConversationFindMatch(
                    entryId = entry.id,
                    occurrence = occurrence,
                    offset = offsets[occurrence],
                    length = query.length,
                    plain = plain,
                ),
            )
        }
    }
    return matches
}

fun wrapFindIndex(index: Int, delta: Int, count: Int): Int {
    if (count <= 0) return 0
    val modulo = (index + delta) % count
    return if (modulo < 0) modulo + count else modulo
}

fun initialFindIndex(matches: List<ConversationFindMatch>, startEntryId: String?): Int {
    if (matches.isEmpty()) return 0
    if (startEntryId != null) {
        val start = matches.indexOfFirst { it.entryId == startEntryId }
        if (start >= 0) return start
    }
    return matches.lastIndex
}

fun findCounterText(query: String, index: Int, total: Int): String {
    if (query.trim().isEmpty()) return ""
    if (total == 0) return "0/0"
    return "${index + 1}/$total"
}

fun findAccessibilityLabel(query: String, index: Int, total: Int): String? {
    if (query.trim().isEmpty() || total <= 0) return null
    return "Match ${index + 1} of $total"
}

fun findNoResultsText(hasOlderHistory: Boolean): String {
    return if (hasOlderHistory) "No results in loaded messages" else "No results"
}

data class FindExcerpt(
    val before: String,
    val match: String,
    val after: String,
)

const val FIND_EXCERPT_RADIUS = 32

fun findExcerpt(match: ConversationFindMatch): FindExcerpt {
    val plain = match.plain
    val textLength = plain.length
    val offset = match.offset.coerceIn(0, textLength)
    val matchEnd = (offset + match.length).coerceIn(offset, textLength)
    val start = (offset - FIND_EXCERPT_RADIUS).coerceAtLeast(0)
    val end = (matchEnd + FIND_EXCERPT_RADIUS).coerceAtMost(textLength)
    fun flat(text: String): String = WHITESPACE_RUN.replace(text, " ")
    return FindExcerpt(
        before = (if (start > 0) "…" else "") + flat(plain.substring(start, offset)),
        match = flat(plain.substring(offset, matchEnd)),
        after = flat(plain.substring(matchEnd, end)) + (if (end < textLength) "…" else ""),
    )
}

const val FIND_SETTLE_MS = 120L
const val FIND_QUERY_MAX_LENGTH = 200

data class ConversationFindState(
    val query: String = "",
    val settledQuery: String = "",
    val index: Int = 0,
    val manual: Boolean = false,
    val startEntryId: String? = null,
) {
    val isSettled: Boolean
        get() = query == settledQuery

    fun withQuery(next: String): ConversationFindState {
        return copy(
            query = next.take(FIND_QUERY_MAX_LENGTH),
            startEntryId = null,
            manual = false,
        )
    }

    fun settle(matches: List<ConversationFindMatch>): ConversationFindState {
        val nextIndex = if (manual) {
            if (matches.isEmpty()) 0 else index.coerceIn(0, matches.lastIndex)
        } else {
            initialFindIndex(matches, startEntryId)
        }
        return copy(settledQuery = query, index = nextIndex)
    }

    fun step(delta: Int, total: Int): ConversationFindState {
        if (!isSettled || total == 0) return this
        return copy(index = wrapFindIndex(index, delta, total), manual = true)
    }
}
