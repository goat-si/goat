package si.goat.mobile.features.richcontent.markdown

/**
 * Line and inline patterns that read untrusted reply text, written so their work is linear in the input. The regex
 * versions they replace backtracked over long runs: a fence opener on N backticks, a carriage return and one more
 * character took about N^2/2 steps, an ATX heading over a run of spaces about N^3, and unanchored patterns such as
 * <[^>]*> rescanned to the end from every '<'. Each function here returns exactly what the regex it replaces returned;
 * the old patterns live on in MarkdownLinearScannersTest, which compares both on random input.
 */

/** Possessive form of the CommonMark fence opener ^ {0,3}(\`{3,}|~{3,})([^\r\n]*)$: same matches, no backtracking. */
internal val MARKDOWN_FENCE_OPEN = Regex("^ {0,3}+(\u0060{3,}+|~{3,}+)([^\\r\\n]*+)$")

/** Possessive form of ^ {0,3}(\`{3,}|~{3,})(.*)$ (CodeBlockMarkdown). */
internal val MARKDOWN_FENCE_LINE = Regex("^ {0,3}+(\u0060{3,}+|~{3,}+)(.*+)$")

/** Possessive form of ^ {0,3}([-*+])[ \t]+(.*)$. */
internal val MARKDOWN_BULLET = Regex("^ {0,3}+([-*+])[ \\t]++(.*+)$")

/** Possessive form of ^ {0,3}(\d{1,9})[.)][ \t]+(.*)$. */
internal val MARKDOWN_ORDERED = Regex("^ {0,3}+(\\d{1,9}+)[.)][ \\t]++(.*+)$")

/** Possessive form of the GFM table divider ^ {0,3}\|?[ \t]*:?-{1,}:?[ \t]*(\|[ \t]*:?-{1,}:?[ \t]*)*\|?[ \t]*$. */
internal val MARKDOWN_TABLE_DIVIDER =
    Regex("^ {0,3}+\\|?+[ \\t]*+:?+-++:?+[ \\t]*+(?:\\|[ \\t]*+:?+-++:?+[ \\t]*+)*+\\|?+[ \\t]*+$")

/** Characters java.util.regex treats as line terminators (they end '.', and '$' may sit before a final one). */
internal fun isRegexLineTerminator(c: Char): Boolean =
    c == '\n' || c == '\r' || c == '\u0085' || c == '\u2028' || c == '\u2029'

private fun isSpaceOrTab(c: Char) = c == ' ' || c == '\t'

/** ECMAScript WhiteSpace and LineTerminator (JS \s and String.prototype.trim), as RN reads fence info strings. */
internal fun isEcmaScriptWhitespace(c: Char): Boolean = when (c) {
    '\t', '\n', '\u000B', '\u000C', '\r', ' ', '\u00A0', '\u1680', '\u2028', '\u2029', '\u202F', '\u205F', '\u3000',
    '\uFEFF',
    -> true
    else -> c in '\u2000'..'\u200A'
}

/**
 * The language of a fence info string the way RN's splitLiveVisualBlocks reads it (liveVisualBlocks.ts:173-175): JS
 * trim, up to the first JS whitespace, lower-cased with Locale.ROOT. So "genui\u00A0title=x" is a genui fence here too.
 */
internal fun fenceInfoLanguage(info: String): String {
    val trimmed = info.trim(::isEcmaScriptWhitespace)
    val end = trimmed.indexOfFirst(::isEcmaScriptWhitespace)
    return (if (end < 0) trimmed else trimmed.substring(0, end)).lowercase(java.util.Locale.ROOT)
}

/** The rest of the info string after the language, JS-trimmed (live-html, chart-json and genui meta). */
internal fun fenceInfoMeta(info: String): String {
    val trimmed = info.trim(::isEcmaScriptWhitespace)
    val end = trimmed.indexOfFirst(::isEcmaScriptWhitespace)
    return if (end < 0) "" else trimmed.substring(end + 1).trim(::isEcmaScriptWhitespace)
}

/** An ATX heading: [level] and [text] (empty when there is none), as matchEntire of the old HEADING regex gave them. */
internal class AtxHeading(val level: Int, val text: String)

/**
 * What Regex("^ {0,3}(#{1,6})(?:[ \t]+(.*?))?[ \t]*#*[ \t]*$").matchEntire(line) returned, as level = group 1 length and
 * text = group 2 ("" when absent), computed in one pass.
 */
internal fun matchAtxHeading(line: CharSequence): AtxHeading? {
    val n = line.length
    for (k in 0 until n) if (isRegexLineTerminator(line[k])) return null
    var i = 0
    while (i < n && i < 3 && line[i] == ' ') i++
    if (i >= n || line[i] != '#') return null
    var run = 0
    while (i + run < n && line[i + run] == '#') run++
    if (run > 6) {
        // Six #s, then only the closing sequence #* [ \t]* can follow.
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
    // The lazy text stops where the longest suffix matching [ \t]*#*[ \t]* begins.
    var j = n
    while (j > p && isSpaceOrTab(line[j - 1])) j--
    while (j > p && line[j - 1] == '#') j--
    while (j > p && isSpaceOrTab(line[j - 1])) j--
    return AtxHeading(run, line.subSequence(p, j).toString())
}

/** Next index >= from of [target], cached for non-decreasing queries so repeated searches stay linear. */
internal class NextIndexOf(private val text: CharSequence, private val target: String) {
    private var lastFrom = Int.MAX_VALUE
    private var lastResult = -1

    fun from(from: Int): Int {
        if (from >= lastFrom && (lastResult == -1 || lastResult >= from)) return lastResult
        val found = indexOf(text, target, from)
        lastFrom = from
        lastResult = found
        return found
    }
}

private fun indexOf(text: CharSequence, target: String, from: Int): Int {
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

private fun isAsciiLetter(c: Char) = (c in 'a'..'z') || (c in 'A'..'Z')

/**
 * Finds what Regex("<!--[\s\S]*?-->|<\/?[a-z](?:[^>\"']|\"[^\"]*\"|'[^']*')*>", IGNORE_CASE).find(text, from) found,
 * in linear time over all calls on the same text: the tag scan from a position outside quotes has one outcome, so it is
 * remembered per position, and the searches for "-->" and closing quotes move forward only.
 */
internal class HtmlTagOrCommentScanner(private val text: CharSequence) {
    private val n = text.length
    private val tagEnd = IntArray(n + 1) // 0 unknown, -1 no '>', else index of '>' + 1
    private val commentClose = NextIndexOf(text, "-->")
    private val doubleQuote = NextIndexOf(text, "\"")
    private val singleQuote = NextIndexOf(text, "'")

    /** The match as an index range, or null. */
    fun find(from: Int): IntRange? {
        var i = maxOf(from, 0)
        while (i < n) {
            if (text[i] == '<') {
                matchAt(i)?.let { return i..it }
            }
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
        val end = scanTagFrom(j + 1)
        return if (end < 0) null else end
    }

    /** Index of the closing '>' scanning from [start] outside quotes, or -1. */
    private fun scanTagFrom(start: Int): Int {
        val visited = ArrayList<Int>()
        var q = start
        var result: Int
        while (true) {
            if (q >= n) {
                result = -1
                break
            }
            val known = tagEnd[q]
            if (known != 0) {
                result = if (known < 0) -1 else known - 1
                break
            }
            visited += q
            when (text[q]) {
                '>' -> {
                    result = q
                    break
                }
                '"', '\'' -> {
                    val close = (if (text[q] == '"') doubleQuote else singleQuote).from(q + 1)
                    if (close < 0) {
                        result = -1
                        break
                    }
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

/** What Regex("<[^>]*>").replace(text, "") returned. */
internal fun stripHtmlTags(text: CharSequence): String {
    val out = StringBuilder(text.length)
    var i = 0
    val n = text.length
    while (i < n) {
        val c = text[i]
        if (c == '<') {
            var close = i + 1
            while (close < n && text[close] != '>') close++
            if (close >= n) {
                // No '>' after this '<', so none after any later '<' either.
                out.append(text, i, n)
                return out.toString()
            }
            i = close + 1
        } else {
            out.append(c)
            i++
        }
    }
    return out.toString()
}

/** One match of the old inline image regex: the whole range and its three groups ("" when absent). */
internal class MarkdownImageSpan(val range: IntRange, val alt: String, val url: String, val title: String)

private fun isRegexSpace(c: Char) = c == ' ' || c == '\t' || c == '\n' || c == '\u000B' || c == '\u000C' || c == '\r'

/**
 * Every match of Regex("!\[([^\]]*)]\(\s*(<[^>]*>|[^)\s]+)(?:\s+\"([^\"]*)\")?\s*\)").findAll(text), in one pass: the
 * next ']', '>', '"', non-space and space-or-')' after each position are precomputed, so each candidate is decided in
 * constant time.
 */
internal fun findMarkdownImageSpans(text: CharSequence): List<MarkdownImageSpan> {
    val n = text.length
    var hasStart = false
    for (k in 0 until n - 1) if (text[k] == '!' && text[k + 1] == '[') { hasStart = true; break }
    if (!hasStart) return emptyList()
    val nextBracket = IntArray(n + 1)
    val nextAngle = IntArray(n + 1)
    val nextQuote = IntArray(n + 1)
    val nextNonSpace = IntArray(n + 1)
    val nextStop = IntArray(n + 1) // space or ')'
    nextBracket[n] = -1; nextAngle[n] = -1; nextQuote[n] = -1; nextNonSpace[n] = n; nextStop[n] = n
    for (k in n - 1 downTo 0) {
        val c = text[k]
        nextBracket[k] = if (c == ']') k else nextBracket[k + 1]
        nextAngle[k] = if (c == '>') k else nextAngle[k + 1]
        nextQuote[k] = if (c == '"') k else nextQuote[k + 1]
        nextNonSpace[k] = if (!isRegexSpace(c)) k else nextNonSpace[k + 1]
        nextStop[k] = if (c == ')' || isRegexSpace(c)) k else nextStop[k + 1]
    }
    fun closeAfterUrl(q: Int): Pair<Int, String>? {
        // (?:\s+"([^"]*)")? then \s*\) ; the group is tried first.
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
        if (text[i] != '!' || text[i + 1] != '[') {
            i++
            continue
        }
        val bracket = nextBracket[i + 2]
        if (bracket < 0) break
        if (bracket + 1 >= n || text[bracket + 1] != '(') {
            i++
            continue
        }
        val p2 = nextNonSpace[bracket + 2]
        var found: MarkdownImageSpan? = null
        if (p2 < n && text[p2] == '<') {
            val g = nextAngle[p2 + 1]
            if (g >= 0) {
                closeAfterUrl(g + 1)?.let { (end, title) ->
                    found = MarkdownImageSpan(i..end, text.subSequence(i + 2, bracket).toString(), text.subSequence(p2, g + 1).toString(), title)
                }
            }
        }
        if (found == null && p2 < n && text[p2] != ')' && !isRegexSpace(text[p2])) {
            val r = nextStop[p2]
            closeAfterUrl(r)?.let { (end, title) ->
                found = MarkdownImageSpan(i..end, text.subSequence(i + 2, bracket).toString(), text.subSequence(p2, r).toString(), title)
            }
        }
        val match = found
        if (match != null) {
            spans += match
            i = match.range.last + 1
        } else {
            i++
        }
    }
    return spans
}

/** The attribute text of the first match of Regex("<svg\b([^>]*)>", IGNORE_CASE, DOT_MATCHES_ALL), or null. */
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

/** java.util.regex \b word characters: letters, digits and '_' (Pattern.Bound without UNICODE_CHARACTER_CLASS). */
private fun isJavaRegexWordChar(c: Char) = c == '_' || Character.isLetterOrDigit(c)

/** One width, height or viewBox attribute: [name] as written, [value] from the quotes. */
internal class SvgSizeAttribute(val name: String, val value: String)

/**
 * Every match of Regex("\b(width|height|viewBox)\s*=\s*(?:\"([^\"]*)\"|'([^']*)')", IGNORE_CASE).findAll(text), with
 * forward-only quote searches so unclosed quotes cannot make it quadratic.
 */
internal fun findSvgSizeAttributes(text: CharSequence): List<SvgSizeAttribute> {
    val n = text.length
    val doubleQuote = NextIndexOf(text, "\"")
    val singleQuote = NextIndexOf(text, "'")
    val out = ArrayList<SvgSizeAttribute>()
    var i = 0
    outer@ while (i < n) {
        if (i > 0 && isJavaRegexWordChar(text[i - 1])) {
            i++
            continue
        }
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

/** What Regex("[. ]+$").replace(text, "") returned (the run of dots and spaces before the end or a final line break). */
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


/**
 * Regex("^ {0,3}((?:\*[ \t]*){3,}|(?:-[ \t]*){3,}|(?:_[ \t]*){3,})$").matches(line), without the per-repetition
 * recursion that overflowed the stack on a long line of '*'.
 */
internal fun isThematicBreakLine(line: CharSequence): Boolean {
    val n = line.length
    var i = 0
    while (i < n && i < 3 && line[i] == ' ') i++
    if (i >= n) return false
    val mark = line[i]
    if (mark != '*' && mark != '-' && mark != '_') return false
    var count = 0
    for (k in i until n) {
        val c = line[k]
        if (c == mark) count++ else if (!isSpaceOrTab(c)) return false
    }
    return count >= 3
}

/** java.util.regex \b word test at [index] (Pattern.Bound): letter, digit or '_', or a non-spacing mark on one. */
private fun isRegexWordAt(text: CharSequence, index: Int): Boolean {
    val cp = Character.codePointAt(text, index)
    if (cp == '_'.code || Character.isLetterOrDigit(cp)) return true
    if (Character.getType(cp) != Character.NON_SPACING_MARK.toInt()) return false
    var k = index
    while (k > 0) {
        val before = Character.codePointBefore(text, k)
        if (Character.isLetterOrDigit(before)) return true
        if (Character.getType(before) != Character.NON_SPACING_MARK.toInt()) return false
        k -= Character.charCount(before)
    }
    return false
}

/**
 * The end (index after '>') of what Regex("^ {0,3}<details\b(?:[^>\"']|\"[^\"]*\"|'[^']*')*>", IGNORE_CASE).find(text)
 * matched, or -1; without the indent when [allowIndent] is false (^<details...). One forward pass, no recursion.
 */
internal fun openDetailsTagEnd(text: CharSequence, allowIndent: Boolean): Int {
    val n = text.length
    var i = 0
    if (allowIndent) while (i < n && i < 3 && text[i] == ' ') i++
    val name = "<details"
    if (i + name.length > n) return -1
    for (k in name.indices) if (!isAsciiFoldEquals(text[i + k], name[k])) return -1
    var q = i + name.length
    if (q < n && isRegexWordAt(text, q)) return -1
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
    Character.MODIFIER_LETTER.toInt(), Character.OTHER_LETTER.toInt(),
    Character.NON_SPACING_MARK.toInt(), Character.ENCLOSING_MARK.toInt(), Character.COMBINING_SPACING_MARK.toInt(),
    Character.DECIMAL_DIGIT_NUMBER.toInt(), Character.LETTER_NUMBER.toInt(), Character.OTHER_NUMBER.toInt(),
    -> true
    else -> false
}

private fun isPathWordChar(cp: Int, allowAt: Boolean): Boolean =
    isLetterMarkOrNumber(cp) || cp in PATH_SYMBOLS || (allowAt && cp == '@'.code)

private val PATH_SYMBOLS = setOf('.'.code, '_'.code, '$'.code, '+'.code, '('.code, ')'.code, '['.code, ']'.code, '-'.code)

/** W+( +W+)* over [from, to): words of path characters separated by runs of spaces, no space at either end. */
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

/** :\d+(?::\d+|-\d+)? over [from, end). */
private fun isPositionSuffix(text: String, from: Int): Boolean {
    val n = text.length
    if (from >= n || text[from] != ':') return false
    var k = from + 1
    val firstDigits = k
    while (k < n && text[k] in '0'..'9') k++
    if (k == firstDigits) return false
    if (k == n) return true
    if (text[k] != ':' && text[k] != '-') return false
    k++
    val secondDigits = k
    while (k < n && text[k] in '0'..'9') k++
    return k > secondDigits && k == n
}

/** MarkdownFileLinks RELATIVE_FILE_PATH.matches(path), iterative (the regex recursed per spaced word). */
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
    if (!isSpacedWords(path, start, bodyEnd, allowAt = true)) return false
    return colon < 0 || isPositionSuffix(path, colon)
}

/** MarkdownFileLinks RELATIVE_FILE_NAME.matches(path), iterative. */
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
