package si.goat.mobile.features.threads.find

import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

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
private val HEADING_OR_QUOTE = Regex("^[ \\t]{0,3}(?:#{1,6}[ \\t]+|>[ \\t]?)", RegexOption.MULTILINE)
private val EMPHASIS = Regex("\\*\\*|__|~~|`")
private val WHITESPACE_RUN = Regex("\\s+")

/**
 * Linear O(N) markdown image/link stripper matching iOS `ConversationFindLinkStripper.swift`.
 * Avoids quadratic regex backtracking on pathological unmatched `[` / `![` inputs.
 */
private fun stripMarkdownLinksLinear(text: String): String {
    if ('[' !in text) return text
    val out = StringBuilder(text.length)
    var i = 0
    val n = text.length
    var noMoreCloseParen = false
    while (i < n) {
        val isImage = text[i] == '!' && i + 1 < n && text[i + 1] == '['
        if (!noMoreCloseParen && (isImage || text[i] == '[')) {
            val labelStart = if (isImage) i + 2 else i + 1
            var closeBracket = labelStart
            var foundNewBracket = false
            while (closeBracket < n && text[closeBracket] != ']') {
                if (text[closeBracket] == '[') {
                    foundNewBracket = true
                    break
                }
                closeBracket += 1
            }
            if (!foundNewBracket &&
                closeBracket < n &&
                text[closeBracket] == ']' &&
                closeBracket + 1 < n &&
                text[closeBracket + 1] == '(' &&
                (isImage || closeBracket > labelStart)
            ) {
                val closeParen = text.indexOf(')', closeBracket + 2)
                if (closeParen >= 0) {
                    out.append(text, labelStart, closeBracket)
                    i = closeParen + 1
                    continue
                } else {
                    noMoreCloseParen = true
                }
            }
        }
        out.append(text[i])
        i += 1
    }
    return out.toString()
}

/**
 * What a reader sees of a markdown message, closely enough for find.
 * Port of apps/mobile conversationFindMatches.ts plainFindText, in that order.
 */
fun plainFindText(markdown: String): String {
    val withoutFences = FENCE.replace(InlineMarkScanner.strip(markdown), "")
    val withoutLinks = stripMarkdownLinksLinear(withoutFences)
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

fun findAccessibilityLabel(query: String, index: Int, total: Int): Wave11FText? {
    if (query.trim().isEmpty() || total <= 0) return null
    return Wave11FText.Res(R.string.w11f_find_match_of, index + 1, total)
}

fun findNoResultsText(hasOlderHistory: Boolean): Wave11FText {
    return Wave11FText.Res(
        if (hasOlderHistory) R.string.w11f_find_no_results_loaded else R.string.w11f_find_no_results,
    )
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
val FIND_THREAD_PLACEHOLDER: Wave11FText = Wave11FText.Res(R.string.w11f_find_in_thread)
val FIND_CHAT_PLACEHOLDER: Wave11FText = Wave11FText.Res(R.string.w11f_find_in_chat)
val FIND_SEARCH_HISTORY_LABEL: Wave11FText = Wave11FText.Res(R.string.w11f_find_search_history)
val FIND_HISTORY_THIS_THREAD_LABEL: Wave11FText = Wave11FText.Res(R.string.w11f_find_history_scope_this_thread)
val FIND_HISTORY_THIS_CHAT_LABEL: Wave11FText = Wave11FText.Res(R.string.w11f_find_history_scope_this_chat)

enum class ConversationFindSurface {
    THREAD,
    CHAT,
}

/** Per-surface placeholder matching RN ConversationFind.tsx:73 ("Find in thread") and :180 ("Find in chat"). */
fun findPlaceholder(surface: ConversationFindSurface): Wave11FText = when (surface) {
    ConversationFindSurface.THREAD -> FIND_THREAD_PLACEHOLDER
    ConversationFindSurface.CHAT -> FIND_CHAT_PLACEHOLDER
}

/** Per-surface history scope label matching RN ConversationFind.tsx:82 ("This thread") and :190 ("This chat"). */
fun findHistoryThisLabel(surface: ConversationFindSurface): Wave11FText = when (surface) {
    ConversationFindSurface.THREAD -> FIND_HISTORY_THIS_THREAD_LABEL
    ConversationFindSurface.CHAT -> FIND_HISTORY_THIS_CHAT_LABEL
}

/** History action label matching RN ConversationFindBar.tsx:230,235 ("Search history"). */
fun findSearchHistoryLabel(): Wave11FText = FIND_SEARCH_HISTORY_LABEL

/**
 * Manual match selection keyed by `(query, entryId, occurrence)` (RN ConversationFindBar.tsx:86-90)
 * so prepending older messages or streaming new messages never shifts the selected match.
 */
data class ConversationFindSelection(
    val query: String,
    val entryId: String,
    val occurrence: Int,
)

data class ConversationFindAutoReveal(
    val state: ConversationFindState,
    val match: ConversationFindMatch?,
)

/**
 * Active match index for the current state and loaded matches (RN ConversationFindBar.tsx:91-99):
 * resolves manual selection by `(settledQuery, entryId, occurrence)` when present, otherwise picks
 * `startEntryId` when loaded or the newest match. Falls back to clamping `state.index` only when
 * `state.manual` was set without a keyed `selectedMatch`.
 */
fun resolveFindDisplayIndex(
    state: ConversationFindState,
    matches: List<ConversationFindMatch>,
): Int {
    if (matches.isEmpty()) return 0
    val selected = state.selectedMatch
    if (selected != null) {
        if (selected.query == state.settledQuery) {
            val selectedIndex = matches.indexOfFirst {
                it.entryId == selected.entryId && it.occurrence == selected.occurrence
            }
            if (selectedIndex >= 0) return selectedIndex
        }
        return initialFindIndex(matches, state.startEntryId)
    }
    return if (state.manual) {
        state.index.coerceIn(0, matches.lastIndex)
    } else {
        initialFindIndex(matches, state.startEntryId)
    }
}

data class ConversationFindState(
    val query: String = "",
    val settledQuery: String = "",
    val index: Int = 0,
    val manual: Boolean = false,
    val startEntryId: String? = null,
    val revealedQuery: String? = null,
    val selectedMatch: ConversationFindSelection? = null,
) {
    val isSettled: Boolean
        get() = query == settledQuery

    fun withQuery(next: String): ConversationFindState {
        return copy(
            query = next.take(FIND_QUERY_MAX_LENGTH),
            startEntryId = null,
            manual = false,
            selectedMatch = null,
        )
    }

    fun settle(matches: List<ConversationFindMatch>): ConversationFindState {
        val settledState = copy(settledQuery = query)
        val nextIndex = resolveFindDisplayIndex(settledState, matches)
        val nextRevealed = if (query.trim().isEmpty()) null else revealedQuery
        return settledState.copy(index = nextIndex, revealedQuery = nextRevealed)
    }

    /**
     * Steps previous (-1) or next (+1) with wrap-around, keying the manual selection on
     * `(settledQuery, entryId, occurrence)` (RN ConversationFindBar.tsx:129-135).
     */
    fun step(delta: Int, matches: List<ConversationFindMatch>): ConversationFindState {
        if (!isSettled || matches.isEmpty()) return this
        val currentIndex = resolveFindDisplayIndex(this, matches)
        val nextIndex = wrapFindIndex(currentIndex, delta, matches.size)
        val nextMatch = matches[nextIndex]
        return copy(
            index = nextIndex,
            manual = true,
            selectedMatch = ConversationFindSelection(
                query = settledQuery,
                entryId = nextMatch.entryId,
                occurrence = nextMatch.occurrence,
            ),
        )
    }

    fun step(delta: Int, total: Int): ConversationFindState {
        if (!isSettled || total == 0) return this
        return copy(index = wrapFindIndex(index, delta, total), manual = true)
    }

    /**
     * Repositions the bar onto a history hit in the same conversation (RN ConversationFind.tsx:89,199
     * and conversationFindStore.ts:40-47): sets query + `startEntryId`, clears any previous manual
     * selection, and resets `revealedQuery` so the hit's own jump moves the conversation.
     */
    fun openFromHistoryHit(query: String, startEntryId: String?): ConversationFindState {
        val clamped = query.take(FIND_QUERY_MAX_LENGTH)
        return copy(
            query = clamped,
            settledQuery = clamped,
            index = 0,
            manual = false,
            startEntryId = startEntryId,
            revealedQuery = null,
            selectedMatch = null,
        )
    }

    /**
     * Reveals once per settled query that has matches (RN ConversationFindBar.tsx:107-119):
     * fires when typing settles with matches or when Load older brings the first matches in,
     * does not re-reveal as more messages stream in, and skips when opened on a history hit
     * (`startEntryId != null`) whose own jump moves the conversation.
     */
    fun resolveAutoReveal(matches: List<ConversationFindMatch>): ConversationFindAutoReveal {
        if (!isSettled || settledQuery.trim().isEmpty()) {
            return ConversationFindAutoReveal(this, null)
        }
        if (matches.isEmpty() || revealedQuery == settledQuery) {
            return ConversationFindAutoReveal(this, null)
        }
        val resolvedIndex = resolveFindDisplayIndex(this, matches)
        val active = matches.getOrNull(resolvedIndex)
            ?: return ConversationFindAutoReveal(this, null)
        val marked = copy(index = resolvedIndex, revealedQuery = settledQuery)
        if (startEntryId != null) {
            return ConversationFindAutoReveal(marked, null)
        }
        return ConversationFindAutoReveal(marked, active)
    }
}
