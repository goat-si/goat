package si.goat.mobile.features.richcontent.markdown

/** Linear-time scans of single lines and names. Markdown itself is parsed by the Rust core. */

internal val MARKDOWN_FENCE_OPEN = Regex("^ {0,3}+(\u0060{3,}+|~{3,}+)([^\\r\\n]*+)$")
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

private fun isRegexSpace(c: Char) = c == ' ' || c == '\t' || c == '\n' || c == '\u000B' || c == '\u000C' || c == '\r'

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
