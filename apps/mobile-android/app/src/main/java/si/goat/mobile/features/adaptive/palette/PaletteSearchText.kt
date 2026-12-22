package si.goat.mobile.features.adaptive.palette

import java.text.Normalizer
import java.util.Locale

/**
 * Character range in UTF-16 code-unit offsets (`[start, end)`), matching JavaScript string offsets.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:28-31`.
 */
data class SearchRange(
    val start: Int,
    val end: Int,
)

/**
 * Segment produced by [splitSearchText] for rendering highlighted search matches.
 *
 * Ported from `packages/shared/src/paletteSearchText.ts:3-7`.
 */
data class SearchTextPart(
    val text: String,
    val highlighted: Boolean,
    val start: Int,
)

/**
 * Cuts [text] into plain and highlighted parts at sorted, non-overlapping [ranges].
 *
 * Ported from `packages/shared/src/paletteSearchText.ts:10-26`.
 */
fun splitSearchText(
    text: String,
    ranges: List<SearchRange>,
): List<SearchTextPart> {
    val parts = ArrayList<SearchTextPart>(ranges.size * 2 + 1)
    var cursor = 0
    for (range in ranges) {
        if (range.start > cursor) {
            parts.add(
                SearchTextPart(
                    text = text.substring(cursor, range.start),
                    highlighted = false,
                    start = cursor,
                ),
            )
        }
        parts.add(
            SearchTextPart(
                text = text.substring(range.start, range.end),
                highlighted = true,
                start = range.start,
            ),
        )
        cursor = range.end
    }
    if (cursor < text.length || parts.isEmpty()) {
        parts.add(
            SearchTextPart(
                text = text.substring(cursor),
                highlighted = false,
                start = cursor,
            ),
        )
    }
    return parts
}

/**
 * Branch prefix constants used to strip generated temporary worktree prefixes while keeping hex
 * tokens searchable.
 *
 * Ported from `packages/shared/src/git.ts:10`, `packages/contracts/src/legacyT3Names.ts:122-123`,
 * and `packages/shared/src/paletteSearchBranches.ts:8-15`.
 */
internal const val WORKTREE_BRANCH_PREFIX: String = "goat"
internal const val LEGACY_WORKTREE_BRANCH_PREFIX: String = "t3"
internal const val LEGACY_WORKTREE_LONG_BRANCH_PREFIX: String = "t3code"

private const val TEMP_BRANCH_PREFIXES: String =
    "(?:goat2|$WORKTREE_BRANCH_PREFIX|$LEGACY_WORKTREE_BRANCH_PREFIX|$LEGACY_WORKTREE_LONG_BRANCH_PREFIX)"

/**
 * Matches generated worktree branch prefixes (`goat2/`, `goat/`, `t3/`, `t3code/`, or flat 8-hex-char
 * `goat-abcd1234` forms).
 *
 * Ported from `packages/shared/src/paletteSearchBranches.ts:9-11`.
 */
val WORKTREE_BRANCH_PREFIX_PATTERN: Regex = Regex(
    "^(?:$TEMP_BRANCH_PREFIXES/(?=\\S)|$TEMP_BRANCH_PREFIXES-(?=[0-9a-f]{8}\$))",
)

/**
 * Matches flat temporary branch prefixes in space-separated queries (`goat-abcd`, `t3-abcd1234`).
 *
 * Ported from `packages/shared/src/paletteSearchBranches.ts:12-15`.
 */
val FLAT_BRANCH_QUERY_PREFIX_PATTERN: Regex = Regex(
    "(^| )$TEMP_BRANCH_PREFIXES-(?=[0-9a-f]{1,8}(?: |\$))",
)

/**
 * Case- and accent-folded search field paired with UTF-16 word-start flags.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:21-26`.
 */
internal class SearchField(
    val text: String,
    val wordStarts: BooleanArray,
)

private const val FIELD_CACHE_LIMIT: Int = 100_000

private val fieldCacheLock = Any()

// Thread titles, branches, and project names repeat across keystrokes; oldest-first FIFO eviction
// mirrors the JS Map insertion order in packages/shared/src/paletteSearch.ts:37-38, 124-135.
private val fieldCache = LinkedHashMap<String, SearchField>(1024, 0.75f, false)

// Explicit JavaScript \s character set so splitting/stripping matches JS across JDK 17 and Android API 24+.
internal const val JS_WHITESPACE_CHARS: String =
    "\\t\\n\\u000B\\f\\r \\u00A0\\u1680\\u2000-\\u200A\\u2028\\u2029\\u202F\\u205F\\u3000\\uFEFF"

private val JS_WHITESPACE_REGEX = Regex("[$JS_WHITESPACE_CHARS]+")

// Quotes around a pasted query: "fix sidebar".
// Ported from packages/shared/src/paletteSearch.ts:138.
private val WRAPPING_QUOTES_REGEX = Regex(
    "^[$JS_WHITESPACE_CHARS]*[\"'`\\u201C\\u201D\\u2018\\u2019]+|[\"'`\\u201C\\u201D\\u2018\\u2019]+[$JS_WHITESPACE_CHARS]*\$",
)

/**
 * Folded, whitespace-collapsed query; empty when there is nothing to match.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:141-146`.
 */
fun foldSearchQuery(query: String): String {
    val unwrapped = stripWrappingQuotes(query)
    val nfc = Normalizer.normalize(unwrapped, Normalizer.Form.NFC)
    return splitJsWhitespace(foldInPlace(nfc)).joinToString(" ")
}

internal fun stripWrappingQuotes(text: String): String =
    WRAPPING_QUOTES_REGEX.replace(text, "")

internal fun splitJsWhitespace(text: String): List<String> =
    text.split(JS_WHITESPACE_REGEX).filter { it.isNotEmpty() }

internal fun straightenApostrophes(text: String): String =
    text.replace('\u2018', '\'').replace('\u2019', '\'')

internal fun containsNonAscii(text: String): Boolean {
    for (index in 0 until text.length) {
        if (text[index].code >= 0x0080) return true
    }
    return false
}

internal fun stripCombiningMarks(text: String): String {
    val out = StringBuilder(text.length)
    var index = 0
    while (index < text.length) {
        val cp = Character.codePointAt(text, index)
        val count = Character.charCount(cp)
        if (!isCombiningMark(cp)) {
            out.append(text, index, index + count)
        }
        index += count
    }
    return out.toString()
}

/**
 * Folds a single BMP character via NFKD, stripping combining marks, lowercasing, normalizing Greek
 * final sigma, and straightening curly apostrophes.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:40-48`.
 */
internal fun foldCharacter(character: Char): String {
    val nfkd = Normalizer.normalize(character.toString(), Normalizer.Form.NFKD)
    val stripped = stripCombiningMarks(nfkd)
    return stripped
        .lowercase(Locale.ROOT)
        .replace('\u03C2', '\u03C3') // ς -> σ
        .replace('\u2018', '\'')
        .replace('\u2019', '\'')
}

/**
 * Folds case and accents one UTF-16 code unit at a time so offsets and word starts remain valid
 * indices into the original text. A character that folds to more or fewer than one UTF-16 unit
 * ("ß" stays 1, "ﬁ" expands to 2, standalone combining mark collapses to 0) stays as it is.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:55-62`.
 */
internal fun foldInPlace(text: String): String {
    val out = StringBuilder(text.length)
    for (index in 0 until text.length) {
        val ch = text[index]
        if (ch.code < 0x0080) {
            out.append(if (ch in 'A'..'Z') (ch.code + 32).toChar() else ch)
        } else if (Character.isSurrogate(ch)) {
            out.append(ch)
        } else {
            val folded = foldCharacter(ch)
            if (folded.length == 1) {
                out.append(folded[0])
            } else {
                out.append(ch.toString().lowercase(Locale.ROOT))
            }
        }
    }
    return out.toString()
}

internal fun isLetter(codePoint: Int): Boolean = when (Character.getType(codePoint).toByte()) {
    Character.UPPERCASE_LETTER,
    Character.LOWERCASE_LETTER,
    Character.TITLECASE_LETTER,
    Character.MODIFIER_LETTER,
    Character.OTHER_LETTER,
    -> true
    else -> false
}

internal fun isDigit(codePoint: Int): Boolean = when (Character.getType(codePoint).toByte()) {
    Character.DECIMAL_DIGIT_NUMBER,
    Character.LETTER_NUMBER,
    Character.OTHER_NUMBER,
    -> true
    else -> false
}

internal fun isAlphanumeric(codePoint: Int): Boolean = isLetter(codePoint) || isDigit(codePoint)

internal fun isLowercase(codePoint: Int): Boolean =
    Character.getType(codePoint).toByte() == Character.LOWERCASE_LETTER

internal fun isUppercase(codePoint: Int): Boolean =
    Character.getType(codePoint).toByte() == Character.UPPERCASE_LETTER

internal fun isCombiningMark(codePoint: Int): Boolean = when (Character.getType(codePoint).toByte()) {
    Character.NON_SPACING_MARK,
    Character.COMBINING_SPACING_MARK,
    Character.ENCLOSING_MARK,
    -> true
    else -> false
}

internal fun isSymbol(codePoint: Int): Boolean =
    Character.getType(codePoint).toByte() == Character.OTHER_SYMBOL

internal fun isApostrophe(codePoint: Int): Boolean =
    codePoint == '\''.code || codePoint == '\u2019'.code

internal fun containsLetter(text: String): Boolean {
    var index = 0
    while (index < text.length) {
        val cp = Character.codePointAt(text, index)
        if (isLetter(cp)) return true
        index += Character.charCount(cp)
    }
    return false
}

internal fun containsDigit(text: String): Boolean {
    var index = 0
    while (index < text.length) {
        val cp = Character.codePointAt(text, index)
        if (isDigit(cp)) return true
        index += Character.charCount(cp)
    }
    return false
}

/**
 * Chinese and Japanese text has no spaces, so each ideograph or kana starts a word.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:65-73`.
 */
internal fun isCjkCodePoint(codePoint: Int): Boolean =
    codePoint in 0x3040..0x30FF ||
        codePoint in 0x3400..0x4DBF ||
        codePoint in 0x4E00..0x9FFF ||
        codePoint in 0xF900..0xFAFF

/**
 * Two Chinese, Japanese, or Korean characters already make a common word.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:76-81`.
 */
internal fun hasCjkWord(token: String): Boolean {
    var index = 0
    while (index < token.length) {
        val cp = Character.codePointAt(token, index)
        if (isCjkCodePoint(cp) || cp in 0xAC00..0xD7AF) return true
        index += Character.charCount(cp)
    }
    return false
}

internal fun unicodeCodePointCount(text: String): Int =
    text.codePointCount(0, text.length)

/**
 * Whether [codePoint] starts a word after [previous] and [beforePrevious] (`-1` when absent):
 * after a non-alphanumeric, at a camelCase or digit boundary, or at any Chinese/Japanese
 * character.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:88-107`.
 */
internal fun isWordStart(
    beforePrevious: Int,
    previous: Int,
    codePoint: Int,
    next: Int,
): Boolean {
    val afterApostrophe =
        previous != -1 && isApostrophe(previous) &&
            beforePrevious != -1 && isAlphanumeric(beforePrevious)
    return (isAlphanumeric(codePoint) || isSymbol(codePoint)) &&
        !afterApostrophe &&
        (previous == -1 ||
            !isAlphanumeric(previous) ||
            (isLowercase(previous) && isUppercase(codePoint)) ||
            (isUppercase(previous) && isUppercase(codePoint) && next != -1 && isLowercase(next)) ||
            (isDigit(previous) != isDigit(codePoint)) ||
            isCjkCodePoint(codePoint))
}

/**
 * Builds an uncached [SearchField] with UTF-16 word-start markers and in-place folded text.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:109-122`.
 */
internal fun foldSearchField(source: String): SearchField {
    val wordStarts = BooleanArray(source.length)
    val codePoints = IntArray(source.codePointCount(0, source.length))
    val offsets = IntArray(codePoints.size)
    var pos = 0
    var index = 0
    while (index < source.length) {
        val cp = Character.codePointAt(source, index)
        codePoints[pos] = cp
        offsets[pos] = index
        pos++
        index += Character.charCount(cp)
    }
    for (i in codePoints.indices) {
        val beforePrev = if (i >= 2) codePoints[i - 2] else -1
        val prev = if (i >= 1) codePoints[i - 1] else -1
        val next = if (i + 1 < codePoints.size) codePoints[i + 1] else -1
        if (isWordStart(beforePrev, prev, codePoints[i], next)) {
            wordStarts[offsets[i]] = true
        }
    }
    return SearchField(text = foldInPlace(source), wordStarts = wordStarts)
}

/**
 * Cached [foldSearchField] lookup for repeated field scans across keystrokes.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:124-135`.
 */
internal fun prepareSearchField(source: String): SearchField {
    synchronized(fieldCacheLock) {
        fieldCache[source]?.let { return it }
    }
    val computed = foldSearchField(source)
    synchronized(fieldCacheLock) {
        fieldCache[source]?.let { return it }
        if (fieldCache.size >= FIELD_CACHE_LIMIT) {
            val iterator = fieldCache.entries.iterator()
            if (iterator.hasNext()) {
                iterator.next()
                iterator.remove()
            }
        }
        fieldCache[source] = computed
    }
    return computed
}

/**
 * Sorts ranges by start offset and merges overlapping or touching ranges.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:368-379`.
 */
internal fun mergeRanges(ranges: List<SearchRange>): List<SearchRange> {
    if (ranges.isEmpty()) return emptyList()
    val sorted = ranges.sortedBy { it.start }
    val merged = ArrayList<SearchRange>(sorted.size)
    for (range in sorted) {
        val last = merged.lastOrNull()
        if (last != null && range.start <= last.end) {
            merged[merged.lastIndex] = SearchRange(start = last.start, end = maxOf(last.end, range.end))
        } else {
            merged.add(range)
        }
    }
    return merged
}
