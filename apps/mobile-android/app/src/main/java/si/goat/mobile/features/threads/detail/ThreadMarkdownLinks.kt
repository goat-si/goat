package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.models.CodexThreadLink

// Hoisted compiled inline Markdown regexes (P0-3: never recompiled during recomposition).
// Negative lookahead prevents adjacent bare URLs (e.g. `https://a.com(https://b.com)`) from merging.
internal val BARE_URL_OR_THREAD_REGEX =
    Regex("""codex://threads/[0-9a-fA-F-]{36}(?![A-Za-z0-9_/?#-])|(?:https?://|goat-thread://v1/|t3-thread://v1/)(?:(?!https?://|goat-thread://v1/|t3-thread://v1/|codex://threads/)[^\s<>'"`])+""")
internal val THREAD_LINK_HREF_REGEX = Regex("""^(?:goat-thread|t3-thread)://v1/([A-Za-z0-9._:@%-]+)$""")
internal val SAFE_EXTERNAL_URL_REGEX = Regex("""^(?:https?://[^\s<>'"`]+|mailto:[^\s<>'"`]+)$""", RegexOption.IGNORE_CASE)
internal val ALWAYS_STRIP_TRAILING_URL_PUNCT = setOf('.', ',', ';', ':', '!', '?')

internal fun trimTrailingUnbalancedUrlPunctuation(rawUrl: String): Pair<String, String> {
    var openParens = 0
    var closeParens = 0
    var openBrackets = 0
    var closeBrackets = 0
    for (idx in 0 until rawUrl.length) {
        when (rawUrl[idx]) {
            '(' -> openParens++
            ')' -> closeParens++
            '[' -> openBrackets++
            ']' -> closeBrackets++
        }
    }
    var end = rawUrl.length
    while (end > 0) {
        when (rawUrl[end - 1]) {
            in ALWAYS_STRIP_TRAILING_URL_PUNCT -> end--
            ')' -> if (closeParens > openParens) { closeParens--; end-- } else break
            '(' -> if (openParens > closeParens) { openParens--; end-- } else break
            ']' -> if (closeBrackets > openBrackets) { closeBrackets--; end-- } else break
            '[' -> if (openBrackets > closeBrackets) { openBrackets--; end-- } else break
            else -> break
        }
    }
    return rawUrl.substring(0, end) to rawUrl.substring(end)
}

internal fun parseThreadRefId(href: String): String? =
    THREAD_LINK_HREF_REGEX.matchEntire(href)?.groupValues?.getOrNull(1) ?: CodexThreadLink.threadIdOf(href)

internal data class ParsedMarkdownLink(
    val label: String,
    val destination: String,
    val nextIndex: Int,
)

internal fun indexOfCharBefore(raw: String, target: Char, start: Int, endExclusive: Int): Int {
    for (idx in start until endExclusive) {
        if (raw[idx] == target) return idx
    }
    return -1
}

internal fun tryParseMarkdownLink(
    raw: String,
    openBracket: Int,
    closeBracket: Int,
    lineEnd: Int,
): ParsedMarkdownLink? {
    if (closeBracket <= openBracket + 1 || closeBracket + 1 >= lineEnd || raw[closeBracket + 1] != '(') {
        return null
    }
    val label = raw.substring(openBracket + 1, closeBracket)
    var pos = closeBracket + 2
    if (pos >= lineEnd) return null

    if (raw[pos] == '<') {
        val closeAngle = indexOfCharBefore(raw, '>', start = pos + 1, endExclusive = lineEnd)
        if (closeAngle <= pos + 1 || closeAngle + 1 >= lineEnd || raw[closeAngle + 1] != ')') return null
        val dest = raw.substring(pos + 1, closeAngle).trim()
        if (dest.isEmpty() || dest.any { it.isWhitespace() }) return null
        return ParsedMarkdownLink(label, dest, closeAngle + 2)
    }

    val destStart = pos
    var parenDepth = 0
    while (pos < lineEnd) {
        val c = raw[pos]
        if (c.isWhitespace()) return null
        when (c) {
            '(' -> parenDepth++
            ')' -> if (parenDepth == 0) {
                val dest = raw.substring(destStart, pos)
                return if (dest.isEmpty()) null else ParsedMarkdownLink(label, dest, pos + 1)
            } else {
                parenDepth--
            }
        }
        pos++
    }
    return null
}
