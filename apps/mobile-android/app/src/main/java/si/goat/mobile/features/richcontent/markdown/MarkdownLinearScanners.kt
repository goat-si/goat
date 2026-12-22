package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.core.ffi.DirectRichMarkdownUniFfi

/**
 * Linear-time markdown line and inline scanners plus direct Rust `markdown_ffi` entry seams
 * (`DirectRichMarkdownUniFfi`) with 100% deterministic headless `uniffiStub` parity.
 */

internal fun parseRichMarkdownViaRustOrNull(
    markdown: String,
    options: RustRichMarkdownOptions = RustRichMarkdownOptions(),
): RustRichMarkdownDocument? = DirectRichMarkdownUniFfi.parseRichMarkdownOrNull(markdown, options)

internal fun openRustStreamingMarkdownSessionOrNull(): RustStreamingMarkdownSession? =
    DirectRichMarkdownUniFfi.openStreamingSessionOrNull()

internal val MARKDOWN_FENCE_OPEN = Regex("^ {0,3}+(\u0060{3,}+|~{3,}+)([^\\r\\n]*+)$")
internal val MARKDOWN_FENCE_LINE = Regex("^ {0,3}+(\u0060{3,}+|~{3,}+)([^\\r\\n\u2028\u2029]*+)$")
internal val MARKDOWN_BULLET = Regex("^ {0,3}+([-*+])[ \\t]++(.*+)$")
internal val MARKDOWN_ORDERED = Regex("^ {0,3}+(\\d{1,9}+)[.)][ \\t]++(.*+)$")
internal val MARKDOWN_TABLE_DIVIDER =
    Regex("^ {0,3}+\\|?+[ \\t]*+:?+-++:?+[ \\t]*+(?:\\|[ \\t]*+:?+-++:?+[ \\t]*+)*+\\|?+[ \\t]*+$")

internal fun isRegexLineTerminator(c: Char): Boolean =
    c == '\n' || c == '\r' || c == '\u0085' || c == '\u2028' || c == '\u2029'

private fun isSpaceOrTab(c: Char) = c == ' ' || c == '\t'

internal fun isEcmaScriptWhitespace(c: Char): Boolean = when (c) {
    '\t', '\n', '\u000B', '\u000C', '\r', ' ', '\u00A0', '\u1680', '\u2028', '\u2029', '\u202F', '\u205F', '\u3000', '\uFEFF' -> true
    else -> c in '\u2000'..'\u200A'
}

internal fun fenceInfoLanguage(info: String): String {
    val trimmed = info.trim(::isEcmaScriptWhitespace)
    val end = trimmed.indexOfFirst(::isEcmaScriptWhitespace)
    return (if (end < 0) trimmed else trimmed.substring(0, end)).lowercase(java.util.Locale.ROOT)
}

internal fun fenceInfoMeta(info: String): String {
    val trimmed = info.trim(::isEcmaScriptWhitespace)
    val end = trimmed.indexOfFirst(::isEcmaScriptWhitespace)
    return if (end < 0) "" else trimmed.substring(end + 1).trim(::isEcmaScriptWhitespace)
}

internal class AtxHeading(val level: Int, val text: String)

internal fun matchAtxHeading(line: CharSequence): AtxHeading? {
    val n = line.length
    for (k in 0 until n) if (isRegexLineTerminator(line[k])) return null
    var i = 0
    while (i < n && i < 3 && line[i] == ' ') i++
    if (i >= n || line[i] != '#') return null
    var run = 0
    while (i + run < n && line[i + run] == '#') run++
    if (run > 6) {
        var j = i + 6
        while (j < n && line[j] == '#') j++
        while (j < n && isSpaceOrTab(line[j])) j++
        return if (j == n) AtxHeading(6, "") else null
    }
    val rest = i + run
    if (rest == n) return AtxHeading(run, "")
    if (!isSpaceOrTab(line[rest])) return null
    var p = rest
    while (p < n && isSpaceOrTab(line[p])) p++
    var j = n
    while (j > p && isSpaceOrTab(line[j - 1])) j--
    while (j > p && line[j - 1] == '#') j--
    while (j > p && isSpaceOrTab(line[j - 1])) j--
    return AtxHeading(run, line.subSequence(p, j).toString())
}

internal class NextIndexOf(private val text: CharSequence, private val target: String) {
    private var lastFrom = Int.MAX_VALUE
    private var lastResult = -1

    fun from(from: Int): Int {
        if (from >= lastFrom && (lastResult == -1 || lastResult >= from)) return lastResult
        val found = findSubsequence(text, target, from)
        lastFrom = from
        lastResult = found
        return found
    }
}

private fun findSubsequence(text: CharSequence, target: String, from: Int): Int {
    val n = text.length
    val m = target.length
    var i = maxOf(from, 0)
    while (i + m <= n) {
        var k = 0
        while (k < m && text[i + k] == target[k]) k++
        if (k == m) return i
        i++
    }
    return -1
}

private fun isAsciiLetter(c: Char) = c in 'a'..'z' || c in 'A'..'Z'

internal class HtmlTagOrCommentScanner(private val text: CharSequence) {
    private val n = text.length
    private val tagEnd = IntArray(n + 1)
    private val commentClose = NextIndexOf(text, "-->")
    private val doubleQuote = NextIndexOf(text, "\"")
    private val singleQuote = NextIndexOf(text, "'")

    fun find(from: Int): IntRange? {
        var i = maxOf(from, 0)
        while (i < n) {
            if (text[i] == '<') matchAt(i)?.let { return i..it }
            i++
        }
        return null
    }

    private fun matchAt(i: Int): Int? {
        if (i + 3 < n && text[i + 1] == '!' && text[i + 2] == '-' && text[i + 3] == '-') {
            val close = commentClose.from(i + 4)
            if (close >= 0) return close + 2
        }
        var j = i + 1
        if (j < n && text[j] == '/') j++
        if (j >= n || !isAsciiLetter(text[j])) return null
        return scanTagFrom(j + 1).takeIf { it >= 0 }
    }

    private fun scanTagFrom(start: Int): Int {
        val visited = ArrayList<Int>()
        var q = start
        var result: Int
        while (true) {
            if (q >= n) { result = -1; break }
            val known = tagEnd[q]
            if (known != 0) { result = if (known < 0) -1 else known - 1; break }
            visited += q
            when (text[q]) {
                '>' -> { result = q; break }
                '"', '\'' -> {
                    val close = (if (text[q] == '"') doubleQuote else singleQuote).from(q + 1)
                    if (close < 0) { result = -1; break }
                    q = close + 1
                }
                else -> q++
            }
        }
        val mark = if (result < 0) -1 else result + 1
        for (v in visited) tagEnd[v] = mark
        return result
    }
}

internal fun stripHtmlTags(text: CharSequence): String {
    val out = StringBuilder(text.length)
    var i = 0
    val n = text.length
    while (i < n) {
        if (text[i] == '<') {
            var close = i + 1
            while (close < n && text[close] != '>') close++
            if (close >= n) { out.append(text, i, n); return out.toString() }
            i = close + 1
        } else { out.append(text[i]); i++ }
    }
    return out.toString()
}

internal class MarkdownImageSpan(val range: IntRange, val alt: String, val url: String, val title: String)

private fun isRegexSpace(c: Char) = c == ' ' || c == '\t' || c == '\n' || c == '\u000B' || c == '\u000C' || c == '\r'

internal fun findMarkdownImageSpans(text: CharSequence): List<MarkdownImageSpan> {
    val n = text.length
    if ((0 until n - 1).none { text[it] == '!' && text[it + 1] == '[' }) return emptyList()
    val nextBracket = IntArray(n + 1).apply { this[n] = -1 }
    val nextAngle = IntArray(n + 1).apply { this[n] = -1 }
    val nextQuote = IntArray(n + 1).apply { this[n] = -1 }
    val nextNonSpace = IntArray(n + 1).apply { this[n] = n }
    val nextStop = IntArray(n + 1).apply { this[n] = n }
    for (k in n - 1 downTo 0) {
        val c = text[k]
        nextBracket[k] = if (c == ']') k else nextBracket[k + 1]
        nextAngle[k] = if (c == '>') k else nextAngle[k + 1]
        nextQuote[k] = if (c == '"') k else nextQuote[k + 1]
        nextNonSpace[k] = if (!isRegexSpace(c)) k else nextNonSpace[k + 1]
        nextStop[k] = if (c == ')' || isRegexSpace(c)) k else nextStop[k + 1]
    }
    fun closeAfterUrl(q: Int): Pair<Int, String>? {
        if (q < n && isRegexSpace(text[q])) {
            val q1 = nextNonSpace[q]
            if (q1 < n && text[q1] == '"') {
                val c = nextQuote[q1 + 1]
                if (c >= 0) {
                    val q3 = nextNonSpace[c + 1]
                    if (q3 < n && text[q3] == ')') return q3 to text.subSequence(q1 + 1, c).toString()
                }
            }
        }
        val q4 = nextNonSpace[q]
        return if (q4 < n && text[q4] == ')') q4 to "" else null
    }
    val spans = ArrayList<MarkdownImageSpan>()
    var i = 0
    while (i < n - 1) {
        if (text[i] != '!' || text[i + 1] != '[') { i++; continue }
        val bracket = nextBracket[i + 2]
        if (bracket < 0) break
        if (bracket + 1 >= n || text[bracket + 1] != '(') { i++; continue }
        val p2 = nextNonSpace[bracket + 2]
        var found: MarkdownImageSpan? = null
        if (p2 < n && text[p2] == '<') {
            val g = nextAngle[p2 + 1]
            if (g >= 0) closeAfterUrl(g + 1)?.let { (end, title) -> found = MarkdownImageSpan(i..end, text.subSequence(i + 2, bracket).toString(), text.subSequence(p2, g + 1).toString(), title) }
        }
        if (found == null && p2 < n && text[p2] != ')' && !isRegexSpace(text[p2])) {
            val r = nextStop[p2]
            closeAfterUrl(r)?.let { (end, title) -> found = MarkdownImageSpan(i..end, text.subSequence(i + 2, bracket).toString(), text.subSequence(p2, r).toString(), title) }
        }
        val match = found
        if (match != null) { spans += match; i = match.range.last + 1 } else i++
    }
    return spans
}

internal fun findSvgOpenTagAttributes(text: CharSequence): String? {
    val n = text.length
    var i = 0
    while (i + 4 <= n) {
        if (text[i] == '<' && isAsciiFoldEquals(text[i + 1], 's') && isAsciiFoldEquals(text[i + 2], 'v') &&
            isAsciiFoldEquals(text[i + 3], 'g') && (i + 4 == n || !isJavaRegexWordChar(text[i + 4]))
        ) {
            var close = i + 4
            while (close < n && text[close] != '>') close++
            return if (close < n) text.subSequence(i + 4, close).toString() else null
        }
        i++
    }
    return null
}

private fun isAsciiFoldEquals(a: Char, b: Char): Boolean =
    a == b || (a in 'A'..'Z' && a + 32 == b) || (a in 'a'..'z' && a - 32 == b)

private fun isJavaRegexWordChar(c: Char) = c == '_' || Character.isLetterOrDigit(c)

internal class SvgSizeAttribute(val name: String, val value: String)

internal fun findSvgSizeAttributes(text: CharSequence): List<SvgSizeAttribute> {
    val n = text.length
    val doubleQuote = NextIndexOf(text, "\"")
    val singleQuote = NextIndexOf(text, "'")
    val out = ArrayList<SvgSizeAttribute>()
    var i = 0
    outer@ while (i < n) {
        if (i > 0 && isJavaRegexWordChar(text[i - 1])) { i++; continue }
        for (name in SVG_SIZE_NAMES) {
            if (i + name.length > n) continue
            var k = 0
            while (k < name.length && isAsciiFoldEquals(text[i + k], name[k])) k++
            if (k < name.length) continue
            var q = i + name.length
            while (q < n && isRegexSpace(text[q])) q++
            if (q >= n || text[q] != '=') break
            q++
            while (q < n && isRegexSpace(text[q])) q++
            if (q >= n || (text[q] != '"' && text[q] != '\'')) break
            val close = (if (text[q] == '"') doubleQuote else singleQuote).from(q + 1)
            if (close < 0) break
            out += SvgSizeAttribute(text.subSequence(i, i + name.length).toString(), text.subSequence(q + 1, close).toString())
            i = close + 1
            continue@outer
        }
        i++
    }
    return out
}

private val SVG_SIZE_NAMES = listOf("width", "height", "viewBox")

internal fun removeTrailingDotsAndSpaces(text: String): String {
    val n = text.length
    val end = when {
        n >= 2 && text[n - 2] == '\r' && text[n - 1] == '\n' -> n - 2
        n >= 1 && isRegexLineTerminator(text[n - 1]) -> n - 1
        else -> n
    }
    var start = end
    while (start > 0 && (text[start - 1] == '.' || text[start - 1] == ' ')) start--
    return if (start == end) text else text.substring(0, start) + text.substring(end)
}

internal fun isThematicBreakLine(line: CharSequence): Boolean {
    val n = line.length
    var i = 0
    while (i < n && i < 3 && line[i] == ' ') i++
    if (i >= n) return false
    val mark = line[i]
    if (mark != '*' && mark != '-' && mark != '_') return false
    var count = 0
    for (k in i until n) if (line[k] == mark) count++ else if (!isSpaceOrTab(line[k])) return false
    return count >= 3
}

internal val DETAILS_OPEN_PREFIX = Regex("""<details\b""", RegexOption.IGNORE_CASE)

internal fun openDetailsTagEnd(text: CharSequence, allowIndent: Boolean): Int {
    val n = text.length
    var i = 0
    if (allowIndent) while (i < n && i < 3 && text[i] == ' ') i++
    if (i >= n || text[i] != '<') return -1
    val prefix = DETAILS_OPEN_PREFIX.matchAt(text, i) ?: return -1
    var q = prefix.range.last + 1
    while (q < n) {
        when (text[q]) {
            '>' -> return q + 1
            '"', '\'' -> {
                val quote = text[q]
                var close = q + 1
                while (close < n && text[close] != quote) close++
                if (close >= n) return -1
                q = close + 1
            }
            else -> q++
        }
    }
    return -1
}

private fun isLetterMarkOrNumber(cp: Int): Boolean = when (Character.getType(cp)) {
    Character.UPPERCASE_LETTER.toInt(), Character.LOWERCASE_LETTER.toInt(), Character.TITLECASE_LETTER.toInt(),
    Character.MODIFIER_LETTER.toInt(), Character.OTHER_LETTER.toInt(), Character.NON_SPACING_MARK.toInt(),
    Character.ENCLOSING_MARK.toInt(), Character.COMBINING_SPACING_MARK.toInt(), Character.DECIMAL_DIGIT_NUMBER.toInt(),
    Character.LETTER_NUMBER.toInt(), Character.OTHER_NUMBER.toInt() -> true
    else -> false
}

private val PATH_SYMBOLS = setOf('.'.code, '_'.code, '$'.code, '+'.code, '('.code, ')'.code, '['.code, ']'.code, '-'.code)

private fun isPathWordChar(cp: Int, allowAt: Boolean): Boolean =
    isLetterMarkOrNumber(cp) || cp in PATH_SYMBOLS || (allowAt && cp == '@'.code)

private fun isSpacedWords(text: String, from: Int, to: Int, allowAt: Boolean): Boolean {
    if (from >= to || text[from] == ' ' || text[to - 1] == ' ') return false
    var k = from
    while (k < to) {
        val cp = text.codePointAt(k)
        if (cp != ' '.code && !isPathWordChar(cp, allowAt)) return false
        k += Character.charCount(cp)
    }
    return true
}

private fun isPositionSuffix(text: String, from: Int): Boolean {
    val n = text.length
    if (from >= n || text[from] != ':') return false
    var k = from + 1
    val firstDigits = k
    while (k < n && text[k] in '0'..'9') k++
    if (k == firstDigits) return false
    if (k == n) return true
    if (text[k] != ':' && text[k] != '-') return false
    val secondDigits = ++k
    while (k < n && text[k] in '0'..'9') k++
    return k > secondDigits && k == n
}

internal fun looksLikeRelativeFilePath(path: String): Boolean {
    val lastSlash = path.lastIndexOf('/')
    if (lastSlash < 0) return false
    var start = 0
    while (start <= lastSlash) {
        val slash = path.indexOf('/', start)
        if (!isSpacedWords(path, start, slash, allowAt = true)) return false
        start = slash + 1
    }
    if (start == path.length) return true
    val colon = path.indexOf(':', start)
    val bodyEnd = if (colon < 0) path.length else colon
    return isSpacedWords(path, start, bodyEnd, allowAt = true) && (colon < 0 || isPositionSuffix(path, colon))
}

internal fun looksLikeRelativeFileName(path: String): Boolean {
    val colon = path.indexOf(':')
    val bodyEnd = if (colon < 0) path.length else colon
    if (colon >= 0 && !isPositionSuffix(path, colon)) return false
    val dot = path.lastIndexOf('.', bodyEnd - 1)
    if (dot < 0 || dot + 1 >= bodyEnd) return false
    var k = dot + 1
    while (k < bodyEnd) {
        val cp = path.codePointAt(k)
        if (!(isLetterMarkOrNumber(cp) || cp == '_'.code || cp == '-'.code)) return false
        k += Character.charCount(cp)
    }
    return isSpacedWords(path, 0, dot, allowAt = false)
}
