package si.goat.mobile.features.agentawareness
/**
 * Mobile composer trigger detection.
 * composerTriggerParity.ts:351-426 and composerTrigger.ts:94-152.
 */
object ComposerTriggerDetector {
    private val skillTokenStart = Regex("^[\\p{L}_]")
    private val currencyPrefixPattern = Regex("^\\p{Sc}")
    private val currencyAmountPattern =
        Regex("^\\.?[0-9][0-9,._]*(?:[kKmMbBtT]|[eE][0-9]+)?[.,;:!?)]*$")
    private val pullRequestPattern =
        Regex("(?:^|\\p{Ps})#([\\p{L}\\p{N}][\\p{L}\\p{N}_-]*)?$")

    fun detect(text: String, cursorInput: Int): ComposerTrigger? {
        val cursor = cursorInput.coerceIn(0, text.length)
        if (cursor <= 0) return null
        if (isCursorInMarkdownCode(text, cursor)) return null

        var scan = cursor - 1
        var spacesSeen = 0
        var prevWasSpace = false
        while (scan >= 0 && cursor - scan <= 33) {
            val ch = text[scan]
            if (ch == '\n' || ch == '\r' || ch == '\t') break
            if (ch == ' ') {
                if (prevWasSpace) break
                spacesSeen += 1
                if (spacesSeen > 2) break
                prevWasSpace = true
                scan -= 1
                continue
            }
            prevWasSpace = false
            if (ch == '@' && isTriggerBoundaryBefore(text, scan)) {
                val query = text.substring(scan + 1, cursor)
                if (!query.contains("  ")) {
                    return ComposerTrigger(ComposerTriggerKind.PATH, query, scan, cursor)
                }
                break
            }
            scan -= 1
        }

        var tokenBoundary = cursor - 1
        while (tokenBoundary >= 0) {
            val ch = text[tokenBoundary]
            if (ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r' || ch == '(') break
            tokenBoundary -= 1
        }
        val tokenStart = tokenBoundary + 1
        val token = text.substring(tokenStart, cursor)
        val currency = currencyPrefixPattern.find(token)
        if (currency != null && isTriggerBoundaryBefore(text, tokenStart)) {
            val query = token.substring(currency.value.length)
            if (isCurrencyAmountQuery(query)) return null
            if (query.isNotEmpty() && !skillTokenStart.containsMatchIn(query)) return null
            return ComposerTrigger(ComposerTriggerKind.SKILL, query, tokenStart, cursor)
        }

        val fallback = detectShared(text, cursor) ?: return null
        if (fallback.kind == ComposerTriggerKind.PATH || fallback.kind == ComposerTriggerKind.SKILL) {
            return null
        }
        return fallback
    }

    /** composerTrigger.ts:103-108. */
    fun isCurrencyAmountQuery(query: String): Boolean = currencyAmountPattern.matches(query)

    /** composerTriggerParity.ts:211-340. */
    fun isCursorInMarkdownCode(text: String, cursorInput: Int): Boolean {
        val cursor = cursorInput.coerceIn(0, text.length)
        if (cursor <= 0) return false
        var fenceChar: Char? = null
        var fenceLength = 0
        var fenceQuoteDepth = 0
        var fenceListIndent = 0
        var inlineBacktickLength = 0
        var i = 0
        while (i < cursor) {
            val atLineStart = i == 0 || text[i - 1] == '\n'
            if (atLineStart) {
                val newline = text.indexOf('\n', i)
                val lineEnd = if (newline == -1) text.length else newline
                if (fenceChar == null && inlineBacktickLength > 0 && i > 0) {
                    var p = i
                    while (p < lineEnd && (text[p] == ' ' || text[p] == '\t' || text[p] == '\r')) p += 1
                    if (p == lineEnd && lineEnd < cursor) {
                        inlineBacktickLength = 0
                        i = lineEnd + 1
                        continue
                    }
                }
                if (inlineBacktickLength == 0) {
                    var stripped = stripContainerPrefixes(text, i, lineEnd, fenceChar == null, fenceListIndent)
                    if (fenceChar != null && fenceQuoteDepth > 0 && stripped.quoteDepth < fenceQuoteDepth) {
                        fenceChar = null
                        fenceLength = 0
                        fenceQuoteDepth = 0
                        fenceListIndent = 0
                        stripped = stripContainerPrefixes(text, i, lineEnd, true, 0)
                    }
                    val p = stripped.pos
                    val marker = if (p < lineEnd) text[p] else null
                    if (fenceChar != null) {
                        if (marker == fenceChar) {
                            var run = 0
                            while (p + run < lineEnd && text[p + run] == fenceChar) run += 1
                            if (run >= fenceLength) {
                                var tail = p + run
                                while (tail < lineEnd && (text[tail] == ' ' || text[tail] == '\t' || text[tail] == '\r')) {
                                    tail += 1
                                }
                                if (tail == lineEnd) {
                                    if (lineEnd >= cursor) return true
                                    fenceChar = null
                                    fenceLength = 0
                                    fenceQuoteDepth = 0
                                    fenceListIndent = 0
                                    i = lineEnd + 1
                                    continue
                                }
                            }
                        }
                        if (lineEnd >= cursor) return true
                        i = lineEnd + 1
                        continue
                    } else if (marker == '`' || marker == '~') {
                        var run = 0
                        while (p + run < lineEnd && text[p + run] == marker) run += 1
                        if (run >= 3) {
                            val info = text.substring(p + run, lineEnd)
                            val hasBacktickInInfo = marker == '`' && info.contains('`')
                            if (!hasBacktickInInfo) {
                                fenceChar = marker
                                fenceLength = run
                                fenceQuoteDepth = stripped.quoteDepth
                                fenceListIndent = stripped.listIndent
                                if (lineEnd >= cursor) return true
                                i = lineEnd + 1
                                continue
                            }
                        }
                    }
                }
            }
            val ch = text[i]
            if (inlineBacktickLength == 0) {
                if (ch == '\\' && i + 1 < cursor) {
                    i += 2
                    continue
                }
                if (ch == '`') {
                    var run = 0
                    while (i + run < cursor && text[i + run] == '`') run += 1
                    inlineBacktickLength = run
                    i += run
                    continue
                }
            } else if (ch == '`') {
                var run = 0
                while (i + run < cursor && text[i + run] == '`') run += 1
                if (run == inlineBacktickLength) inlineBacktickLength = 0
                i += run
                continue
            }
            i += 1
        }
        return fenceChar != null || inlineBacktickLength > 0
    }

    private data class ContainerPrefix(val pos: Int, val quoteDepth: Int, val listIndent: Int)

    private fun stripContainerPrefixes(
        text: String,
        lineStart: Int,
        lineEnd: Int,
        stripLists: Boolean,
        listIndent: Int,
    ): ContainerPrefix {
        var p = lineStart
        var quoteDepth = 0
        var nextListIndent = 0
        val maxLeadingSpaces = if (stripLists) 3 else listIndent + 3
        while (p < lineEnd) {
            var s = p
            var spaces = 0
            val limit = if (p == lineStart) maxLeadingSpaces else 3
            while (s < lineEnd && text[s] == ' ' && spaces < limit) {
                s += 1
                spaces += 1
            }
            if (s < lineEnd && text[s] == '>') {
                quoteDepth += 1
                p = s + 1
                if (p < lineEnd && (text[p] == ' ' || text[p] == '\t')) p += 1
                continue
            }
            if (
                stripLists &&
                s < lineEnd &&
                (text[s] == '-' || text[s] == '*' || text[s] == '+') &&
                s + 1 < lineEnd &&
                (text[s + 1] == ' ' || text[s + 1] == '\t')
            ) {
                p = s + 2
                nextListIndent = p - lineStart
                continue
            }
            if (stripLists && s < lineEnd && text[s] in '0'..'9') {
                var d = s
                while (d < lineEnd && d - s < 9 && text[d] in '0'..'9') d += 1
                if (
                    d < lineEnd &&
                    (text[d] == '.' || text[d] == ')') &&
                    d + 1 < lineEnd &&
                    (text[d + 1] == ' ' || text[d + 1] == '\t')
                ) {
                    p = d + 2
                    nextListIndent = p - lineStart
                    continue
                }
            }
            p = s
            break
        }
        return ContainerPrefix(p, quoteDepth, nextListIndent)
    }

    private fun isTriggerBoundaryBefore(text: String, index: Int): Boolean {
        if (index <= 0) return true
        val ch = text[index - 1]
        return ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r' || ch == '('
    }

    private fun detectShared(text: String, cursor: Int): ComposerTrigger? {
        var tokenIdx = cursor - 1
        while (tokenIdx >= 0 && !isSharedWhitespace(text[tokenIdx])) tokenIdx -= 1
        val tokenStart = tokenIdx + 1
        val token = text.substring(tokenStart, cursor)
        if (token.startsWith("/")) {
            if (isPathWord(text, tokenStart, cursor)) return null
            return ComposerTrigger(ComposerTriggerKind.SLASH_COMMAND, token.substring(1), tokenStart, cursor)
        }
        if (!token.startsWith("@") && !currencyPrefixPattern.containsMatchIn(token)) {
            val pull = pullRequestPattern.find(token)
            if (pull != null) {
                val query = pull.groupValues[1]
                return ComposerTrigger(
                    ComposerTriggerKind.PULL_REQUEST,
                    query,
                    cursor - query.length - 1,
                    cursor,
                )
            }
        }
        val skillPrefix = currencyPrefixPattern.find(token)
        if (skillPrefix != null && skillPrefix.range.first == 0) {
            if (isCurrencyAmountQuery(token.substring(skillPrefix.value.length))) return null
            return ComposerTrigger(
                ComposerTriggerKind.SKILL,
                token.substring(skillPrefix.value.length),
                tokenStart,
                cursor,
            )
        }
        if (!token.startsWith("@")) return null
        return ComposerTrigger(ComposerTriggerKind.PATH, token.substring(1), tokenStart, cursor)
    }

    private fun isPathWord(text: String, wordStart: Int, cursor: Int): Boolean {
        var wordEnd = cursor
        while (wordEnd < text.length && !isSharedWhitespace(text[wordEnd])) wordEnd += 1
        val slice = text.substring(wordStart + 1, wordEnd)
        return slice.contains('/') || slice.contains('\\')
    }

    private fun isSharedWhitespace(ch: Char): Boolean =
        ch == ' ' || ch == '\n' || ch == '\t' || ch == '\r'
}
