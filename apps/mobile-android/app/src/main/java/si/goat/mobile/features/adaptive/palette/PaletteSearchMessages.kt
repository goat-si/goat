package si.goat.mobile.features.adaptive.palette

import java.text.Normalizer
import java.util.Locale
import java.util.regex.Pattern

// A two-letter Latin substring of a message is noise rather than a match.
// Ported from packages/shared/src/paletteSearch.ts:463.
private const val MESSAGE_TOKEN_MIN_LENGTH: Int = 3

// Words written together, as typed, rank above the same words apart, as in titles;
// words near each other rank above words far apart.
// Ported from packages/shared/src/paletteSearch.ts:513-516.
private const val MESSAGE_PHRASE_BONUS: Double = 0.25
private const val MESSAGE_NEAR_BONUS: Double = 0.1
private const val MESSAGE_NEAR_SPAN: Int = 60

// A message token shorter than this must start a word: "fts" is not in "drafts".
// Ported from packages/shared/src/paletteSearch.ts:520-521.
private const val MESSAGE_WORD_START_LENGTH: Int = 4
internal const val MESSAGE_PREFIX: Double = 0.8

// A commit SHA or UUID part: seven or more hex characters with a digit.
// Ported from packages/shared/src/paletteSearch.ts:541.
private val HEX_ID_REGEX = Regex("^(?=[a-f]*\\d)[0-9a-f]{7,}\$", RegexOption.IGNORE_CASE)

private val REGEX_META_CHARS = Regex("[.*+?^\${}()|\\[\\]\\\\]")

/**
 * Tokenized message search query split into searchable (`long`), narrowing (`short`), and
 * ordered (`words`) lists.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:470-475`.
 */
data class MessageSearchTokens(
    val long: List<String>,
    val short: List<String>,
    val words: List<String>,
)

/**
 * Splits [query] into message-search tokens while keeping accents (stripping marks breaks
 * Korean/Japanese). Every [MessageSearchTokens.long] token must match; [MessageSearchTokens.short]
 * tokens only narrow hits. Two CJK/Hangul characters count as long.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:470-493`.
 */
fun messageSearchTokens(query: String): MessageSearchTokens {
    val normalized = Normalizer.normalize(
        straightenApostrophes(stripWrappingQuotes(query)),
        Normalizer.Form.NFC,
    ).lowercase(Locale.ROOT)
    val tokens = splitJsWhitespace(normalized)
    val longTokens = ArrayList<String>(tokens.size)
    val shortTokens = ArrayList<String>()
    for (token in tokens) {
        val length = unicodeCodePointCount(token)
        val isSearchable =
            length >= MESSAGE_TOKEN_MIN_LENGTH || (length == 2 && hasCjkWord(token))
        if (isSearchable) {
            longTokens.add(token)
        } else {
            shortTokens.add(token)
        }
    }
    return MessageSearchTokens(long = longTokens, short = shortTokens, words = tokens)
}

/**
 * Matches the query's words side by side as whole words, as typed, whatever whitespace is between
 * them and ignoring Unicode case; returns `null` for a single word or empty query.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:499-509`.
 */
fun messagePhrase(query: String): Regex? {
    val words = messageSearchTokens(query).words
    if (words.size <= 1) return null
    val joined = words.joinToString("[$JS_WHITESPACE_CHARS]+") { word ->
        REGEX_META_CHARS.replace(word) { "\\${it.value}" }
    }
    val pattern = "(?<![\\p{L}\\p{N}])$joined(?![\\p{L}\\p{N}])"
    return Pattern.compile(pattern, Pattern.CASE_INSENSITIVE or Pattern.UNICODE_CASE).toRegex()
}

/**
 * Quality and snippet start offset for a message match returned by [messageMatcher].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:582-592`.
 */
data class MessageMatch(
    val quality: Double,
    val offset: Int,
)

private data class PreparedMessageToken(
    val token: String,
    val folded: String,
    val nonAscii: Boolean,
    val mustStartWord: Boolean,
    val grades: Boolean,
)

private data class FoundMessageToken(
    val at: List<Int>,
    val quality: Double,
)

private data class MessageSpan(
    val start: Int,
    val length: Int,
)

private class SpanHit(
    val index: Int,
    val word: Int,
)

private fun startsWordAt(text: String, index: Int): Boolean {
    val ch = text[index]
    val cp = ch.code
    // A token that opens with punctuation (such as ".ts") brings its own boundary.
    if (!isAlphanumeric(cp) && !isSymbol(cp)) return true
    val beforePrevious = if (index >= 2) text[index - 2].code else -1
    val previous = if (index >= 1) text[index - 1].code else -1
    val next = if (index + 1 < text.length) text[index + 1].code else -1
    return isWordStart(beforePrevious, previous, cp, next)
}

private fun endsWordAt(text: String, end: Int): Boolean =
    end >= text.length || !isAlphanumeric(text[end].code) || startsWordAt(text, end)

/**
 * Finds where [token] best sits in [folded] (a fold of [text]): whole word, else word prefix,
 * else mid-word. Hits past the start of a hex ID are skipped ("cafe" in "7cafe52bb8").
 *
 * Ported from `packages/shared/src/paletteSearch.ts:547-580`.
 */
private fun findMessageToken(
    text: String,
    folded: String,
    token: String,
    firstOnly: Boolean,
): FoundMessageToken? {
    var quality = 0.0
    var at = ArrayList<Int>()
    var runStart = 0
    var runEnd = -1
    var runHex = false
    var index = folded.indexOf(token)
    while (index != -1) {
        if (index + token.length > runEnd) {
            var start = index
            while (start > 0 && isAlphanumeric(text[start - 1].code)) start--
            var end = index + token.length
            while (end < text.length && isAlphanumeric(text[end].code)) end++
            runStart = start
            runEnd = end
            runHex = HEX_ID_REGEX.matches(text.substring(start, end))
        }
        if (!(runHex && runStart < index)) {
            val found = when {
                !startsWordAt(text, index) -> MID_WORD
                endsWordAt(text, index + token.length) -> WHOLE_WORD
                else -> MESSAGE_PREFIX
            }
            if (found > quality) {
                quality = found
                at = ArrayList<Int>(4).apply { add(index) }
                if (firstOnly && quality == WHOLE_WORD) {
                    return FoundMessageToken(at = at, quality = quality)
                }
            } else if (!firstOnly && found == quality) {
                at.add(index)
            }
        }
        index = folded.indexOf(token, index + 1)
    }
    return if (at.isEmpty()) null else FoundMessageToken(at = at, quality = quality)
}

/**
 * Shortest stretch of text holding one occurrence of each word, from each word's sorted offsets.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:662-687`.
 */
private fun shortestSpan(places: List<List<Int>>): MessageSpan {
    val hits = ArrayList<SpanHit>()
    for (word in places.indices) {
        for (index in places[word]) {
            hits.add(SpanHit(index = index, word = word))
        }
    }
    hits.sortBy { it.index }
    val counts = IntArray(places.size)
    var covered = 0
    var bestStart = hits.firstOrNull()?.index ?: 0
    var bestLength = Int.MAX_VALUE
    var left = 0
    for (hit in hits) {
        counts[hit.word]++
        if (counts[hit.word] == 1) covered++
        while (covered == places.size) {
            val first = hits[left]
            val span = hit.index - first.index
            if (span < bestLength) {
                bestStart = first.index
                bestLength = span
            }
            counts[first.word]--
            if (counts[first.word] == 0) covered--
            left++
        }
    }
    return MessageSpan(start = bestStart, length = bestLength)
}

/**
 * Prepares a matcher that grades message text against [query], returning `null` when any token is
 * missing or a short token only appears mid-word.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:600-658`.
 */
fun messageMatcher(query: String): (String) -> MessageMatch? {
    val parsed = messageSearchTokens(query)
    val longSet = parsed.long.toHashSet()
    val tokens = (parsed.long + parsed.short).map { token ->
        PreparedMessageToken(
            token = token,
            // Marks go from the folded token: lowercasing "İ" adds one.
            folded = stripCombiningMarks(foldInPlace(token)),
            nonAscii = containsNonAscii(token),
            mustStartWord = unicodeCodePointCount(token) < MESSAGE_WORD_START_LENGTH,
            grades = token in longSet,
        )
    }
    val phrase = messagePhrase(query)
    val foldedPhrase = messagePhrase(
        parsed.words.joinToString(" ") { word -> stripCombiningMarks(foldInPlace(word)) },
    )
    val queryNonAscii = containsNonAscii(query)
    return matcher@{ text ->
        val lower = text.lowercase(Locale.ROOT)
        // "İ" lowercases to two UTF-16 units, which would shift every offset after it.
        val plain = if (lower.length == text.length) lower else foldInPlace(text)
        var folded: String? = null
        var quality = 1.0
        val positions = ArrayList<List<Int>>(tokens.size)
        val firstOnly = tokens.size == 1
        for (prepared in tokens) {
            var found = findMessageToken(text, plain, prepared.token, firstOnly)
            if (
                found?.quality != WHOLE_WORD &&
                prepared.folded.isNotEmpty() &&
                (prepared.nonAscii || containsNonAscii(text))
            ) {
                val foldedText = folded ?: foldInPlace(text).also { folded = it }
                found = findMessageToken(text, foldedText, prepared.folded, firstOnly)
            }
            if (found == null) return@matcher null
            if (found.quality == MID_WORD && prepared.mustStartWord) return@matcher null
            if (prepared.grades) quality = minOf(quality, found.quality)
            positions.add(found.at)
        }
        val together = phrase?.find(straightenApostrophes(plain))
            ?: if (queryNonAscii || containsNonAscii(text)) {
                val foldedText = folded ?: foldInPlace(text).also { folded = it }
                foldedPhrase?.find(straightenApostrophes(foldedText))
            } else {
                null
            }
        if (together != null) {
            return@matcher MessageMatch(
                quality = quality + MESSAGE_PHRASE_BONUS,
                offset = together.range.first,
            )
        }
        val near = shortestSpan(positions)
        MessageMatch(
            quality = if (parsed.long.size > 1 && near.length <= MESSAGE_NEAR_SPAN) {
                quality + MESSAGE_NEAR_BONUS
            } else {
                quality
            },
            offset = near.start,
        )
    }
}

/**
 * Ranges of [text] that contain a long message search token, ignoring case and accents.
 * Shorter tokens would light up half the snippet, and a 3-char token only counts at a word start.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:695-720`.
 */
fun findSearchTokenRanges(text: String, query: String): List<SearchRange> {
    val tokens = LinkedHashMap<String, Boolean>()
    for (token in messageSearchTokens(query).long) {
        val short = unicodeCodePointCount(token) < MESSAGE_WORD_START_LENGTH
        val word = foldSearchQuery(token)
        val withoutDottedI = word.replace("i\u0307", "i")
        for (key in arrayOf(word, withoutDottedI)) {
            if (key.isNotEmpty()) {
                tokens[key] = short && (tokens[key] ?: true)
            }
        }
    }
    if (tokens.isEmpty()) return emptyList()
    val field = foldSearchField(text)
    val ranges = ArrayList<SearchRange>()
    for ((token, needsWordStart) in tokens) {
        val firstCp = Character.codePointAt(token, 0)
        val ownBoundary = !isAlphanumeric(firstCp) && !isSymbol(firstCp)
        var index = field.text.indexOf(token)
        while (index != -1) {
            if (needsWordStart && !ownBoundary && !field.wordStarts[index]) {
                index = field.text.indexOf(token, index + 1)
                continue
            }
            ranges.add(SearchRange(start = index, end = index + token.length))
            index = field.text.indexOf(token, index + token.length)
        }
    }
    return mergeRanges(ranges)
}
