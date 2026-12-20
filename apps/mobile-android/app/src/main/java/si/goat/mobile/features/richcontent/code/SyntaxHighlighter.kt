package si.goat.mobile.features.richcontent.code

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Deterministic, pure-Kotlin syntax tokenizer and Compose [AnnotatedString] highlighter covering
 * every language ID in [HIGHLIGHTS_LANGUAGE_IDS] and [NATIVE_HIGHLIGHT_FENCES]. Unknown languages,
 * disabled (streaming) fences, code above [MAX_CHAT_HIGHLIGHT_CHARACTERS], and single lines longer
 * than [MAX_HIGHLIGHTED_LINE_LENGTH] remain plain text.
 *
 * Results are cached in bounded LRUs keyed by normalized `(code, languageId, isDark)` so 120Hz
 * LazyColumn recycling hits memory in O(1), and [highlightAsync] offloads cache misses off main.
 */
object SyntaxHighlighter {
    internal const val MAX_HIGHLIGHT_ENTRIES: Int = 128
    internal const val MAX_HIGHLIGHT_LINES_ENTRIES: Int = 32

    private data class HighlightCacheKey(
        val code: String,
        val languageId: Int,
        val isDark: Boolean,
    )

    private val cacheLock = Any()
    private val highlightLru = object : LinkedHashMap<HighlightCacheKey, AnnotatedString>(64, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<HighlightCacheKey, AnnotatedString>?): Boolean =
            size > MAX_HIGHLIGHT_ENTRIES
    }
    private val highlightLinesLru =
        object : LinkedHashMap<HighlightCacheKey, List<AnnotatedString>>(16, 0.75f, true) {
            override fun removeEldestEntry(
                eldest: MutableMap.MutableEntry<HighlightCacheKey, List<AnnotatedString>>?,
            ): Boolean = size > MAX_HIGHLIGHT_LINES_ENTRIES
        }

    internal var highlightComputeCount: Long = 0L
        private set

    fun clearCache() {
        synchronized(cacheLock) {
            highlightLru.clear()
            highlightLinesLru.clear()
        }
    }

    internal fun clearCacheForTests() {
        synchronized(cacheLock) {
            highlightLru.clear()
            highlightLinesLru.clear()
            highlightComputeCount = 0L
        }
    }

    internal fun cachedEntryCountForTests(): Int = synchronized(cacheLock) { highlightLru.size }

    /**
     * Returns an instant [AnnotatedString] if highlighting is unnecessary (disabled, empty, over
     * cap, or unknown language) or already present in the bounded LRU cache; returns `null` on a
     * highlightable cache miss so UI callers can offload work via [highlightAsync].
     */
    fun cachedHighlightOrNull(
        code: String,
        language: String?,
        isDark: Boolean,
        enabled: Boolean = true,
    ): AnnotatedString? {
        if (!enabled || code.isEmpty() || code.length > MAX_CHAT_HIGHLIGHT_CHARACTERS) {
            return AnnotatedString(code)
        }
        val languageId = highlightLanguageId(resolveHighlightLanguage(language = language))
        if (languageId == 0) return AnnotatedString(code)
        val key = HighlightCacheKey(code = code, languageId = languageId, isDark = isDark)
        return synchronized(cacheLock) { highlightLru[key] }
    }

    /**
     * Highlights [code] off the main thread on cache misses (defaulting to [Dispatchers.Default])
     * and populates the bounded LRU so subsequent scroll recycles resolve synchronously in O(1).
     */
    suspend fun highlightAsync(
        code: String,
        language: String?,
        isDark: Boolean,
        enabled: Boolean = true,
        dispatcher: CoroutineDispatcher = Dispatchers.Default,
    ): AnnotatedString {
        cachedHighlightOrNull(code = code, language = language, isDark = isDark, enabled = enabled)?.let {
            return it
        }
        return withContext(dispatcher) {
            highlight(code = code, language = language, isDark = isDark, enabled = enabled)
        }
    }

    fun highlight(
        code: String,
        language: String?,
        isDark: Boolean,
        enabled: Boolean = true,
    ): AnnotatedString {
        if (!enabled || code.isEmpty() || code.length > MAX_CHAT_HIGHLIGHT_CHARACTERS) {
            return AnnotatedString(code)
        }
        val languageId = highlightLanguageId(resolveHighlightLanguage(language = language))
        if (languageId == 0) return AnnotatedString(code)
        val key = HighlightCacheKey(code = code, languageId = languageId, isDark = isDark)
        synchronized(cacheLock) {
            highlightLru[key]?.let { return it }
        }
        val tokens = tokenizeForLanguageId(code, languageId)
        val styled = if (tokens.isEmpty()) {
            AnnotatedString(code)
        } else {
            val palette = SyntaxColorPalette.forTheme(isDark)
            buildAnnotatedString {
                append(code)
                for (token in tokens) {
                    addStyle(
                        style = SpanStyle(color = palette.colorFor(token.kind)),
                        start = token.start,
                        end = token.end,
                    )
                }
            }
        }
        synchronized(cacheLock) {
            highlightComputeCount += 1L
            highlightLru[key] = styled
        }
        return styled
    }

    /**
     * Tokenizes [code] once as a whole document (preserving multi-line comments and strings) and
     * slices the resulting [SpanStyle] spans into one [AnnotatedString] per line for virtualized
     * source viewers (`SourceFileSurface.tsx` / `ArtifactSourceText`).
     */
    fun highlightLines(
        code: String,
        language: String?,
        isDark: Boolean,
        enabled: Boolean = true,
    ): List<AnnotatedString> {
        if (!enabled || code.isEmpty() || code.length > MAX_CHAT_HIGHLIGHT_CHARACTERS) {
            return code.split('\n').map { AnnotatedString(it.removeSuffix("\r")) }
        }
        val languageId = highlightLanguageId(resolveHighlightLanguage(language = language))
        if (languageId == 0) {
            return code.split('\n').map { AnnotatedString(it.removeSuffix("\r")) }
        }
        val key = HighlightCacheKey(code = code, languageId = languageId, isDark = isDark)
        synchronized(cacheLock) {
            highlightLinesLru[key]?.let { return it }
        }
        val rawLines = code.split('\n')
        val cleanLines = rawLines.map { it.removeSuffix("\r") }
        val tokens = tokenizeForLanguageId(code, languageId)
        val result = if (tokens.isEmpty()) {
            cleanLines.map(::AnnotatedString)
        } else {
            val palette = SyntaxColorPalette.forTheme(isDark)
            val linesOut = ArrayList<AnnotatedString>(rawLines.size)
            var lineStart = 0
            var tokenIdx = 0
            val tokenCount = tokens.size
            for (index in rawLines.indices) {
                val rawLine = rawLines[index]
                val cleanLine = cleanLines[index]
                val cleanEnd = lineStart + cleanLine.length
                val nextLineStart = lineStart + rawLine.length + 1

                while (tokenIdx < tokenCount && tokens[tokenIdx].end <= lineStart) {
                    tokenIdx++
                }
                if (cleanLine.isEmpty() || tokenIdx >= tokenCount || tokens[tokenIdx].start >= cleanEnd) {
                    linesOut.add(AnnotatedString(cleanLine))
                } else {
                    var scan = tokenIdx
                    val styled = buildAnnotatedString {
                        append(cleanLine)
                        while (scan < tokenCount && tokens[scan].start < cleanEnd) {
                            val token = tokens[scan]
                            val spanStart = maxOf(token.start, lineStart) - lineStart
                            val spanEnd = minOf(token.end, cleanEnd) - lineStart
                            if (spanStart < spanEnd) {
                                addStyle(
                                    style = SpanStyle(color = palette.colorFor(token.kind)),
                                    start = spanStart,
                                    end = spanEnd,
                                )
                            }
                            if (token.end <= cleanEnd) {
                                scan++
                            } else {
                                break
                            }
                        }
                    }
                    tokenIdx = scan
                    linesOut.add(styled)
                }
                lineStart = nextLineStart
            }
            linesOut
        }
        synchronized(cacheLock) {
            highlightLinesLru[key] = result
        }
        return result
    }

    fun tokenize(code: String, language: String?): List<SyntaxToken> {
        if (code.isEmpty() || code.length > MAX_CHAT_HIGHLIGHT_CHARACTERS) return emptyList()
        val resolved = resolveHighlightLanguage(language = language)
        val id = highlightLanguageId(resolved)
        if (id == 0) return emptyList()
        return tokenizeForLanguageId(code, id)
    }

    private fun tokenizeForLanguageId(code: String, id: Int): List<SyntaxToken> {
        val profile = SyntaxLanguageProfiles.forLanguageId(id)

        val rawTokens = when (profile.mode) {
            LexerMode.DIFF -> tokenizeDiff(code)
            LexerMode.MARKDOWN -> tokenizeMarkdown(code)
            LexerMode.JSON -> tokenizeJson(code)
            LexerMode.MARKUP -> tokenizeMarkup(code)
            LexerMode.STYLESHEET -> tokenizeStylesheet(code)
            else -> tokenizeImperative(code, profile)
        }
        return filterOverlongLines(code, rawTokens)
    }

    private fun filterOverlongLines(code: String, tokens: List<SyntaxToken>): List<SyntaxToken> {
        if (tokens.isEmpty()) return tokens
        val longLineRanges = mutableListOf<IntRange>()
        var lineStart = 0
        var i = 0
        while (i <= code.length) {
            if (i == code.length || code[i] == '\n') {
                val lineEnd = if (i > lineStart && code[i - 1] == '\r') i - 1 else i
                if (lineEnd - lineStart > MAX_HIGHLIGHTED_LINE_LENGTH) {
                    longLineRanges.add(lineStart until i)
                }
                lineStart = i + 1
            }
            i++
        }
        if (longLineRanges.isEmpty()) return tokens
        return tokens.filter { token ->
            longLineRanges.none { range -> token.start < range.last + 1 && token.end > range.first }
        }
    }

    private fun tokenizeDiff(code: String): List<SyntaxToken> {
        val out = mutableListOf<SyntaxToken>()
        var offset = 0
        for (line in code.split('\n')) {
            val end = offset + line.length
            if (line.isNotEmpty()) {
                val kind = when {
                    line.startsWith("@@") -> SyntaxTokenKind.DIFF_HUNK
                    line.startsWith("+++") || line.startsWith("---") ||
                        line.startsWith("diff ") || line.startsWith("index ") -> SyntaxTokenKind.COMMENT
                    line.startsWith("+") -> SyntaxTokenKind.DIFF_ADD
                    line.startsWith("-") -> SyntaxTokenKind.DIFF_REMOVE
                    else -> null
                }
                if (kind != null) out.add(SyntaxToken(offset, end, kind))
            }
            offset = end + 1
        }
        return out
    }

    private fun tokenizeMarkdown(code: String): List<SyntaxToken> {
        val out = mutableListOf<SyntaxToken>()
        var offset = 0
        for (line in code.split('\n')) {
            val end = offset + line.length
            val trimmed = line.trimStart()
            when {
                trimmed.startsWith("#") -> out.add(SyntaxToken(offset, end, SyntaxTokenKind.KEYWORD))
                trimmed.startsWith(">") -> out.add(SyntaxToken(offset, end, SyntaxTokenKind.COMMENT))
                else -> scanMarkdownInline(line, offset, out)
            }
            offset = end + 1
        }
        return out
    }

    private fun scanMarkdownInline(line: String, base: Int, out: MutableList<SyntaxToken>) {
        var i = 0
        while (i < line.length) {
            when (line[i]) {
                '`' -> {
                    val close = line.indexOf('`', i + 1)
                    if (close > i) {
                        out.add(SyntaxToken(base + i, base + close + 1, SyntaxTokenKind.STRING))
                        i = close + 1
                    } else {
                        i++
                    }
                }
                '*' -> {
                    if (i + 1 < line.length && line[i + 1] == '*') {
                        val close = line.indexOf("**", i + 2)
                        if (close > i + 1) {
                            out.add(SyntaxToken(base + i, base + close + 2, SyntaxTokenKind.TYPE))
                            i = close + 2
                            continue
                        }
                    }
                    i++
                }
                '[' -> {
                    val closeBracket = line.indexOf(']', i + 1)
                    if (closeBracket > i && closeBracket + 1 < line.length && line[closeBracket + 1] == '(') {
                        val closeParen = line.indexOf(')', closeBracket + 2)
                        if (closeParen > closeBracket + 1) {
                            out.add(SyntaxToken(base + i, base + closeBracket + 1, SyntaxTokenKind.ATTRIBUTE))
                            out.add(SyntaxToken(base + closeBracket + 1, base + closeParen + 1, SyntaxTokenKind.STRING))
                            i = closeParen + 1
                            continue
                        }
                    }
                    i++
                }
                else -> i++
            }
        }
    }

    private fun tokenizeJson(code: String): List<SyntaxToken> {
        val out = mutableListOf<SyntaxToken>()
        var i = 0
        val n = code.length
        while (i < n) {
            val ch = code[i]
            when {
                ch == '/' && i + 1 < n && code[i + 1] == '/' -> {
                    val end = findLineEnd(code, i)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.COMMENT))
                    i = end
                }
                ch == '/' && i + 1 < n && code[i + 1] == '*' -> {
                    val end = findBlockCommentEnd(code, i + 2)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.COMMENT))
                    i = end
                }
                ch == '"' || ch == '\'' -> {
                    val end = scanQuoted(code, i, ch)
                    var look = end
                    while (look < n && (code[look] == ' ' || code[look] == '\t')) look++
                    val kind = if (look < n && code[look] == ':') {
                        SyntaxTokenKind.PROPERTY
                    } else {
                        SyntaxTokenKind.STRING
                    }
                    out.add(SyntaxToken(i, end, kind))
                    i = end
                }
                (ch == '-' && i + 1 < n && code[i + 1].isDigit()) || ch.isDigit() -> {
                    val end = scanNumber(code, i)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.NUMBER))
                    i = end
                }
                ch.isLetter() -> {
                    val end = scanWord(code, i)
                    val word = code.substring(i, end)
                    if (word == "true" || word == "false" || word == "null") {
                        out.add(SyntaxToken(i, end, SyntaxTokenKind.CONSTANT))
                    }
                    i = end
                }
                else -> i++
            }
        }
        return out
    }

    private fun tokenizeMarkup(code: String): List<SyntaxToken> {
        val out = mutableListOf<SyntaxToken>()
        var i = 0
        val n = code.length
        while (i < n) {
            if (code.startsWith("<!--", i)) {
                val close = code.indexOf("-->", i + 4)
                val end = if (close == -1) n else close + 3
                out.add(SyntaxToken(i, end, SyntaxTokenKind.COMMENT))
                i = end
            } else if (code[i] == '<' && i + 1 < n && (code[i + 1].isLetter() || code[i + 1] == '/' || code[i + 1] == '!')) {
                var cur = i + 1
                if (cur < n && (code[cur] == '/' || code[cur] == '!')) cur++
                val tagStart = cur
                while (cur < n && (code[cur].isLetterOrDigit() || code[cur] == '-' || code[cur] == ':' || code[cur] == '_')) {
                    cur++
                }
                if (cur > tagStart) {
                    out.add(SyntaxToken(tagStart, cur, SyntaxTokenKind.TAG))
                }
                while (cur < n && code[cur] != '>') {
                    val c = code[cur]
                    when {
                        c == '"' || c == '\'' -> {
                            val end = scanQuoted(code, cur, c)
                            out.add(SyntaxToken(cur, end, SyntaxTokenKind.STRING))
                            cur = end
                        }
                        c.isLetter() || c == '_' || c == '@' || c == ':' -> {
                            val attrStart = cur
                            while (cur < n && (code[cur].isLetterOrDigit() || code[cur] in "-_:@.")) cur++
                            out.add(SyntaxToken(attrStart, cur, SyntaxTokenKind.ATTRIBUTE))
                        }
                        else -> cur++
                    }
                }
                i = if (cur < n) cur + 1 else n
            } else {
                i++
            }
        }
        return out
    }

    private fun tokenizeStylesheet(code: String): List<SyntaxToken> {
        val out = mutableListOf<SyntaxToken>()
        var i = 0
        val n = code.length
        var inBlock = false
        while (i < n) {
            val ch = code[i]
            when {
                ch == '/' && i + 1 < n && code[i + 1] == '*' -> {
                    val end = findBlockCommentEnd(code, i + 2)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.COMMENT))
                    i = end
                }
                ch == '/' && i + 1 < n && code[i + 1] == '/' -> {
                    val end = findLineEnd(code, i)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.COMMENT))
                    i = end
                }
                ch == '{' -> {
                    inBlock = true
                    i++
                }
                ch == '}' -> {
                    inBlock = false
                    i++
                }
                ch == '"' || ch == '\'' -> {
                    val end = scanQuoted(code, i, ch)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.STRING))
                    i = end
                }
                ch == '@' -> {
                    val end = scanCssIdent(code, i + 1)
                    if (end > i + 1) out.add(SyntaxToken(i, end, SyntaxTokenKind.KEYWORD))
                    i = end
                }
                ch == '#' && i + 1 < n && code[i + 1].isHexDigit() -> {
                    var end = i + 1
                    while (end < n && code[end].isHexDigit()) end++
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.NUMBER))
                    i = end
                }
                ch.isDigit() -> {
                    var end = scanNumber(code, i)
                    while (end < n && (code[end].isLetter() || code[end] == '%')) end++
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.NUMBER))
                    i = end
                }
                ch.isLetter() || ch == '-' || ch == '_' || ch == '.' -> {
                    val end = scanCssIdent(code, i)
                    if (end > i) {
                        var look = end
                        while (look < n && (code[look] == ' ' || code[look] == '\t')) look++
                        val kind = when {
                            look < n && code[look] == '(' -> SyntaxTokenKind.FUNCTION
                            inBlock && look < n && code[look] == ':' -> SyntaxTokenKind.PROPERTY
                            !inBlock && ch == '.' -> SyntaxTokenKind.ATTRIBUTE
                            !inBlock -> SyntaxTokenKind.TAG
                            else -> null
                        }
                        if (kind != null) out.add(SyntaxToken(i, end, kind))
                        i = end
                    } else {
                        i++
                    }
                }
                else -> i++
            }
        }
        return out
    }

    private fun tokenizeImperative(code: String, profile: LanguageProfile): List<SyntaxToken> {
        val out = mutableListOf<SyntaxToken>()
        var i = 0
        val n = code.length
        while (i < n) {
            val ch = code[i]
            when {
                profile.mode == LexerMode.C_STYLE && ch == '/' && i + 1 < n && code[i + 1] == '/' -> {
                    val end = findLineEnd(code, i)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.COMMENT))
                    i = end
                }
                (profile.mode == LexerMode.C_STYLE || profile.mode == LexerMode.SQL) &&
                    ch == '/' && i + 1 < n && code[i + 1] == '*' -> {
                    val end = findBlockCommentEnd(code, i + 2)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.COMMENT))
                    i = end
                }
                (profile.mode == LexerMode.HASH_SCRIPT || profile.hashComments) && ch == '#' -> {
                    val end = findLineEnd(code, i)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.COMMENT))
                    i = end
                }
                (profile.mode == LexerMode.DASH_COMMENT || profile.mode == LexerMode.SQL) &&
                    ch == '-' && i + 1 < n && code[i + 1] == '-' -> {
                    val end = findLineEnd(code, i)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.COMMENT))
                    i = end
                }
                profile.mode == LexerMode.PERCENT_COMMENT && ch == '%' -> {
                    val end = findLineEnd(code, i)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.COMMENT))
                    i = end
                }
                profile.mode == LexerMode.SEMICOLON_COMMENT && ch == ';' -> {
                    val end = findLineEnd(code, i)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.COMMENT))
                    i = end
                }
                profile.tripleQuotes && (ch == '"' || ch == '\'') &&
                    i + 2 < n && code[i + 1] == ch && code[i + 2] == ch -> {
                    val delim = "$ch$ch$ch"
                    val close = code.indexOf(delim, i + 3)
                    val end = if (close == -1) n else close + 3
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.STRING))
                    i = end
                }
                ch == '"' || ch == '\'' || (profile.backtickStrings && ch == '`') -> {
                    val end = scanQuoted(code, i, ch)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.STRING))
                    i = end
                }
                ch == '@' && i + 1 < n && code[i + 1].isLetter() -> {
                    val end = scanWord(code, i + 1)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.ATTRIBUTE))
                    i = end
                }
                profile.dollarVariables && ch == '$' && i + 1 < n &&
                    (code[i + 1].isLetter() || code[i + 1] == '_' || code[i + 1] == '{') -> {
                    var end = i + 1
                    if (code[end] == '{') {
                        val close = code.indexOf('}', end + 1)
                        end = if (close == -1) n else close + 1
                    } else {
                        end = scanWord(code, end)
                    }
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.PROPERTY))
                    i = end
                }
                ch.isDigit() -> {
                    val end = scanNumber(code, i)
                    out.add(SyntaxToken(i, end, SyntaxTokenKind.NUMBER))
                    i = end
                }
                ch.isLetter() || ch == '_' -> {
                    val end = scanWord(code, i)
                    val word = code.substring(i, end)
                    val lookup = if (profile.caseInsensitiveKeywords) word.lowercase() else word
                    val prevNonSpace = previousNonWhitespaceChar(code, i)
                    var nextNonSpaceIdx = end
                    while (nextNonSpaceIdx < n && (code[nextNonSpaceIdx] == ' ' || code[nextNonSpaceIdx] == '\t')) {
                        nextNonSpaceIdx++
                    }
                    val nextChar = if (nextNonSpaceIdx < n) code[nextNonSpaceIdx] else '\u0000'
                    val kind = when {
                        lookup in profile.keywords -> SyntaxTokenKind.KEYWORD
                        lookup in profile.constants -> SyntaxTokenKind.CONSTANT
                        nextChar == '(' -> SyntaxTokenKind.FUNCTION
                        profile.mode == LexerMode.HASH_SCRIPT && nextChar == ':' &&
                            (i == 0 || code[i - 1] == '\n' || code[i - 1] == ' ') -> SyntaxTokenKind.PROPERTY
                        prevNonSpace == '.' -> SyntaxTokenKind.PROPERTY
                        word.length >= 2 && word[0].isUpperCase() && word.any { it.isLowerCase() } ->
                            SyntaxTokenKind.TYPE
                        word.length >= 2 && word.all { it.isUpperCase() || it == '_' || it.isDigit() } ->
                            SyntaxTokenKind.CONSTANT
                        else -> null
                    }
                    if (kind != null) out.add(SyntaxToken(i, end, kind))
                    i = end
                }
                else -> i++
            }
        }
        return out
    }

    private fun findLineEnd(code: String, start: Int): Int {
        val nl = code.indexOf('\n', start)
        return if (nl == -1) code.length else nl
    }

    private fun findBlockCommentEnd(code: String, start: Int): Int {
        val close = code.indexOf("*/", start)
        return if (close == -1) code.length else close + 2
    }

    private fun scanQuoted(code: String, start: Int, quote: Char): Int {
        var i = start + 1
        val n = code.length
        while (i < n) {
            val ch = code[i]
            if (ch == '\\' && i + 1 < n) {
                i += 2
            } else if (ch == quote) {
                return i + 1
            } else if (ch == '\n' && quote != '`') {
                return i
            } else {
                i++
            }
        }
        return n
    }

    private fun scanNumber(code: String, start: Int): Int {
        var i = start
        val n = code.length
        if (i < n && code[i] == '-') i++
        if (i + 1 < n && code[i] == '0' && code[i + 1] in "xXbBoO") {
            i += 2
            while (i < n && (code[i].isHexDigit() || code[i] == '_')) i++
            return i
        }
        while (i < n && (code[i].isDigit() || code[i] == '_')) i++
        if (i + 1 < n && code[i] == '.' && code[i + 1].isDigit()) {
            i++
            while (i < n && (code[i].isDigit() || code[i] == '_')) i++
        }
        if (i < n && (code[i] == 'e' || code[i] == 'E')) {
            i++
            if (i < n && (code[i] == '+' || code[i] == '-')) i++
            while (i < n && (code[i].isDigit() || code[i] == '_')) i++
        }
        while (i < n && code[i] in "fFdDlLuUiI") i++
        return i
    }

    private fun scanWord(code: String, start: Int): Int {
        var i = start
        while (i < code.length && (code[i].isLetterOrDigit() || code[i] == '_')) i++
        return i
    }

    private fun scanCssIdent(code: String, start: Int): Int {
        var i = start
        while (i < code.length && (code[i].isLetterOrDigit() || code[i] == '-' || code[i] == '_')) i++
        return i
    }

    private fun previousNonWhitespaceChar(code: String, index: Int): Char? {
        var i = index - 1
        while (i >= 0 && (code[i] == ' ' || code[i] == '\t')) i--
        return if (i >= 0) code[i] else null
    }

    private fun Char.isHexDigit(): Boolean =
        this in '0'..'9' || this in 'a'..'f' || this in 'A'..'F'
}
