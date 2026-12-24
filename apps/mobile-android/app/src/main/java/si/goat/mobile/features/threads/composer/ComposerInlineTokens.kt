package si.goat.mobile.features.threads.composer

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import java.net.URLDecoder
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Token category for composer & user-bubble inline token highlighting.
 * Mirrors `packages/shared/src/composerInlineTokens.ts` plus leading `/command` highlights.
 */
enum class ComposerInlineTokenType {
    SKILL,
    MENTION,
    SLASH_COMMAND,
}

data class ComposerInlineToken(
    val type: ComposerInlineTokenType,
    val value: String,
    val source: String,
    val start: Int,
    val end: Int,
)

/**
 * Faithful Kotlin port of `packages/shared/src/composerInlineTokens.ts`:
 * - `SKILL_MENTION_PATTERN` & `SKILL_TOKEN_REGEX` (`\p{Sc}` currency prefix, excluding monetary amounts)
 * - `MENTION_TOKEN_REGEX` (`@path` / `@"quoted path"`, excluding scoped npm packages & decorator calls)
 * - `FILE_LINK_TOKEN_REGEX` (`[basename](path)` canonical file mentions)
 * - Leading `/command` highlighting at message start (excluding paths & multiline `/tmp` lines)
 * - TeX math & Markdown code-span/fence masking so literal tokens inside formulas or code stay plain text.
 */
object ComposerInlineTokens {
    private const val MAX_FILE_LINK_LABEL_LENGTH = 512

    /**
     * Unicode White_Space for a character class. Android's ICU engine refuses the JVM's Unicode inline flag, and the
     * JVM's own whitespace class is ASCII only without it, so the set is written out to match the same text in both.
     */
    private const val WS = """\t\n\u000B\f\r\u0085\p{Z}"""

    private const val SKILL_MENTION_SOURCE =
        """(^|[$WS])\p{Sc}(?![0-9][0-9_]*(?:[kKmMbBtT]|[eE][0-9]+)?(?:[$WS]|$))(?=[a-zA-Z0-9:_-]*[a-zA-Z])([a-zA-Z0-9][a-zA-Z0-9:_-]*)"""

    /** Matches `$skill` followed by Unicode whitespace (confirmed composer pill boundary). */
    private val SKILL_TOKEN_REGEX = Regex("""$SKILL_MENTION_SOURCE(?=[$WS])""")

    /** Matches `$skill` followed by Unicode whitespace or end of string (`SKILL_MENTION_PATTERN` in TS). */
    val SKILL_MENTION_PATTERN: Regex = Regex("""$SKILL_MENTION_SOURCE(?=[$WS]|$)""")

    /** Matches `@mention` or `@"quoted path"` followed by Unicode whitespace (`MENTION_TOKEN_REGEX` in TS). */
    val MENTION_TOKEN_REGEX: Regex = Regex("""(^|[$WS])@(?:"((?:\\.|[^"\\])*)"|([^$WS@"]+))(?=[$WS])""")

    /** Matches `@mention` or `@"quoted path"` followed by Unicode whitespace or end of string. */
    private val MENTION_HIGHLIGHT_REGEX = Regex("""(^|[$WS])@(?:"((?:\\.|[^"\\])*)"|([^$WS@"]+))(?=[$WS]|$)""")

    private val FILE_LINK_TOKEN_REGEX = Regex(
        """(^|[$WS])\[((?:\\.|&#9[13];|&(?!#9[13];)|[^\[\]\\&]){0,$MAX_FILE_LINK_LABEL_LENGTH})\]\(([^)$WS]+)\)(?=[$WS])""",
    )
    private val FILE_LINK_HIGHLIGHT_REGEX = Regex(
        """(^|[$WS])\[((?:\\.|&#9[13];|&(?!#9[13];)|[^\[\]\\&]){0,$MAX_FILE_LINK_LABEL_LENGTH})\]\(([^)$WS]+)\)(?=[$WS]|$)""",
    )

    /** Leading `/command` strictly at prompt start (never matches line 2+ paths like `/tmp` or `/usr/bin`). */
    val SLASH_COMMAND_REGEX: Regex = Regex("""^(/[a-zA-Z][a-zA-Z0-9:_-]*)(?=[$WS]|$)""")

    private val URI_SCHEME_REGEX = Regex("""^[A-Za-z][A-Za-z0-9+.-]*:""")
    private val WINDOWS_DRIVE_PATH_REGEX = Regex("""^[A-Za-z]:[\\/]""")
    private val DRIVE_OR_ROOTED_PATH_REGEX = Regex("""^(?:[A-Za-z]:[\\/]|[\\/])""")
    private val SCOPED_PACKAGE_REFERENCE_REGEX =
        Regex("""^[a-z0-9][a-z0-9._-]*/[a-z0-9][a-z0-9._-]*(?:/[^\s@"]+)*$""")
    private val DECORATOR_CALL_REFERENCE_REGEX =
        Regex("""^[\p{L}_$][\p{L}\p{N}\p{Mn}\p{Mc}_.$\u200c\u200d]*\(""")
    private val FILE_LINK_ESCAPE_REGEX = Regex("""\\(.)|&#9(1|3);""")
    private val QUOTED_UNESCAPE_REGEX = Regex("""\\(["\\])""")
    private val CONTEXT_LINK_REGEX =
        Regex("""(!?)\[[^\[\]\n]{0,512}\]\((?:goat-context|t3-context)://v1/[^\s)]{1,200}\)""")

    private val DISPLAY_BRACKET_MATH_REGEX = Regex("""(?<!\\)\\\[[\s\S]*?(?<!\\)\\\]""")
    private val INLINE_PAREN_MATH_REGEX = Regex("""(?<!\\)\\\([\s\S]*?(?<!\\)\\\)""")
    private val DOUBLE_DOLLAR_MATH_REGEX = Regex("""(?<!\\)\$\$[\s\S]*?(?<!\\)\$\$""")
    private val SINGLE_DOLLAR_MATH_REGEX = Regex("""(?<!\\)\$(?!\s)([^\n$]+?)(?<!\s)(?<!\\)\$(?![0-9])""")

    /**
     * Exact Kotlin port of `collectComposerInlineTokens(text, { preserveTrailingFrom })`.
     * Only collects confirmed `$skill` and `@mention` / `[basename](path)` tokens followed by whitespace
     * (plus any preserved trailing token from [preserveTrailingFrom]), excluding tokens inside TeX math.
     */
    fun collectComposerInlineTokens(
        text: String,
        preserveTrailingFrom: List<ComposerInlineToken> = emptyList(),
    ): List<ComposerInlineToken> = collectTokensInternal(
        text = text,
        preserveTrailingFrom = preserveTrailingFrom,
        includeTrailing = false,
        includeSlashCommands = false,
    )

    /**
     * Live inline highlight token collector for the Compose composer `VisualTransformation` and
     * user message bubbles. Highlights `$skill`, `@mention` (including at end-of-string so
     * `"Neon $cxc-loop"` highlights immediately as well as `"Neon $cxc-loop 파견해서"`), and
     * leading `/command` tokens while preserving all currency, npm package, decorator, math, and
     * code-span exclusions.
     */
    fun collectComposerHighlightTokens(
        text: String,
        includeSlashCommands: Boolean = true,
    ): List<ComposerInlineToken> = collectTokensInternal(
        text = text,
        preserveTrailingFrom = emptyList(),
        includeTrailing = true,
        includeSlashCommands = includeSlashCommands,
    )

    /**
     * Resolves a canonical composer markdown file link (`[basename](path)`), returning the decoded
     * file path or `null` if it is an external URL, protocol-relative URL, or mismatched label.
     */
    fun resolveCanonicalFileLinkPath(rawLabel: String, encodedDestination: String): String? {
        if (rawLabel.length > MAX_FILE_LINK_LABEL_LENGTH || encodedDestination.startsWith("//")) return null
        val label = FILE_LINK_ESCAPE_REGEX.replace(rawLabel) { esc ->
            esc.groupValues[1].ifEmpty { if (esc.groupValues[2] == "1") "[" else "]" }
        }
        val decoded = decodePercentSafe(encodedDestination)
        val hasExternalScheme =
            URI_SCHEME_REGEX.containsMatchIn(decoded) && !WINDOWS_DRIVE_PATH_REGEX.containsMatchIn(decoded)
        val path = composerFileLinkPath(encodedDestination, decoded)
        val separatorIndex = maxOf(path.lastIndexOf('/'), path.lastIndexOf('\\'))
        val basename = if (separatorIndex >= 0) path.substring(separatorIndex + 1) else path
        if (path.isEmpty() || hasExternalScheme || label != basename) return null
        return path
    }

    private fun collectTokensInternal(
        text: String,
        preserveTrailingFrom: List<ComposerInlineToken>,
        includeTrailing: Boolean,
        includeSlashCommands: Boolean,
    ): List<ComposerInlineToken> {
        if (text.isEmpty()) return emptyList()
        val matches = collectMentionTokens(text, includeTrailing = includeTrailing).toMutableList()

        val skillRegex = if (includeTrailing) SKILL_MENTION_PATTERN else SKILL_TOKEN_REGEX
        for (match in skillRegex.findAll(text)) {
            val fullMatch = match.value
            val prefix = match.groupValues[1]
            val value = match.groupValues[2]
            if (value.isEmpty()) continue
            val start = match.range.first + prefix.length
            val end = start + fullMatch.length - prefix.length
            matches.add(
                ComposerInlineToken(
                    type = ComposerInlineTokenType.SKILL,
                    value = value,
                    source = text.substring(start, end),
                    start = start,
                    end = end,
                ),
            )
        }

        if (includeSlashCommands) {
            val match = SLASH_COMMAND_REGEX.find(text)
            if (match != null) {
                val command = match.groupValues[1]
                if (command.length >= 2) {
                    matches.add(
                        ComposerInlineToken(
                            type = ComposerInlineTokenType.SLASH_COMMAND,
                            value = command.substring(1),
                            source = command,
                            start = 0,
                            end = command.length,
                        ),
                    )
                }
            }
        }

        for (token in preserveTrailingFrom) {
            if (
                token.end == text.length &&
                token.start >= 0 &&
                token.start <= token.end &&
                text.substring(token.start, token.end) == token.source &&
                matches.none { it.type == token.type && it.start == token.start && it.end == token.end }
            ) {
                matches.add(token)
            }
        }

        if (matches.isEmpty()) return emptyList()

        val excludedRanges = collectExcludedRanges(text, matches)
        val sorted = matches
            .filter { token -> excludedRanges.none { range -> token.start < range.second && token.end > range.first } }
            .sortedWith(compareBy<ComposerInlineToken> { it.start }.thenByDescending { it.end })

        val resolved = ArrayList<ComposerInlineToken>(sorted.size)
        var cursor = 0
        for (token in sorted) {
            if (token.start < cursor) continue
            resolved.add(token)
            cursor = token.end
        }
        return resolved
    }

    private fun collectMentionTokens(text: String, includeTrailing: Boolean): List<ComposerInlineToken> {
        val matches = mutableListOf<ComposerInlineToken>()
        val fileLinkRegex = if (includeTrailing) FILE_LINK_HIGHLIGHT_REGEX else FILE_LINK_TOKEN_REGEX

        if (text.contains("](")) {
            for (match in fileLinkRegex.findAll(text)) {
                val fullMatch = match.value
                val prefix = match.groupValues[1]
                val rawLabel = match.groupValues[2]
                val encodedPath = match.groupValues[3]
                val path = resolveCanonicalFileLinkPath(rawLabel, encodedPath) ?: continue
                val start = match.range.first + prefix.length
                val end = start + fullMatch.length - prefix.length
                matches.add(
                    ComposerInlineToken(
                        type = ComposerInlineTokenType.MENTION,
                        value = path,
                        source = text.substring(start, end),
                        start = start,
                        end = end,
                    ),
                )
            }
        }

        val mentionRegex = if (includeTrailing) MENTION_HIGHLIGHT_REGEX else MENTION_TOKEN_REGEX
        if (text.contains('@')) {
            for (match in mentionRegex.findAll(text)) {
                val fullMatch = match.value
                val prefix = match.groupValues[1]
                val quotedGroup = match.groups[2]
                val path = if (quotedGroup != null) {
                    QUOTED_UNESCAPE_REGEX.replace(quotedGroup.value, "$1")
                } else {
                    match.groupValues[3]
                }
                if (path.isEmpty()) continue
                if (
                    quotedGroup == null &&
                    (SCOPED_PACKAGE_REFERENCE_REGEX.matches(path) ||
                        DECORATOR_CALL_REFERENCE_REGEX.containsMatchIn(path))
                ) {
                    continue
                }
                val start = match.range.first + prefix.length
                val end = start + fullMatch.length - prefix.length
                matches.add(
                    ComposerInlineToken(
                        type = ComposerInlineTokenType.MENTION,
                        value = path,
                        source = text.substring(start, end),
                        start = start,
                        end = end,
                    ),
                )
            }
        }

        return matches
    }

    private fun decodePercentSafe(encoded: String): String {
        if (!encoded.contains('%')) return encoded
        return runCatching {
            URLDecoder.decode(encoded.replace("+", "%2B"), "UTF-8")
        }.getOrDefault(encoded)
    }

    /**
     * Exact Kotlin port of `composerFileLinkPath` (`packages/goat2-client/src/shared/composerTrigger.ts:59-65`):
     * drops `./` ONLY when `serializeComposerFileLink` had to add it (relative path with a URI-scheme
     * prefix or punctuation requiring `./` encoding) and the encoded tail matches. Never strips an
     * authored `./` on plain relative paths (`./src/a.ts`) or rooted/protocol-relative paths (`./%2Fscratch`).
     */
    internal fun composerFileLinkPath(encodedDestination: String, decodedPath: String): String {
        if (!encodedDestination.startsWith("./")) return decodedPath
        val bare = decodedPath.removePrefix("./")
        return if (needsDotSlashPrefix(bare) && encodeMarkdownLinkDestination(bare) == encodedDestination.removePrefix("./")) {
            bare
        } else {
            decodedPath
        }
    }

    private fun needsDotSlashPrefix(path: String): Boolean {
        if (path.isEmpty() || DRIVE_OR_ROOTED_PATH_REGEX.containsMatchIn(path)) return false
        if (URI_SCHEME_REGEX.containsMatchIn(path)) return true
        // Relative paths containing characters that markdown file-link parsers reject unless `./`-prefixed
        // (mirrors `serializeComposerFileLink` / `parseMarkdownFileLink` on punctuated filenames like `C#/Program.cs`).
        return path.any { ch -> ch == '#' || ch == '?' || ch == '&' || ch == '%' || ch == '\'' || ch == ',' || ch == '@' }
    }

    private fun encodeMarkdownLinkDestination(path: String): String {
        val sb = StringBuilder(path.length + 16)
        val utf8 = path.toByteArray(Charsets.UTF_8)
        for (byte in utf8) {
            val code = byte.toInt() and 0xFF
            val ch = code.toChar()
            // Matches JS `encodeURI(path)` with additional escapes for `(`, `)`, `&`, `#`, `?`, `\`.
            val unescaped = (code in 0x30..0x39) ||
                (code in 0x41..0x5A) ||
                (code in 0x61..0x7A) ||
                ch == '-' || ch == '_' || ch == '.' || ch == '!' || ch == '~' ||
                ch == '*' || ch == '\'' || ch == ';' || ch == '/' || ch == ':' ||
                ch == '@' || ch == '=' || ch == '+' || ch == '$' || ch == ','
            if (unescaped) {
                sb.append(ch)
            } else {
                sb.append('%')
                sb.append("0123456789ABCDEF"[code ushr 4])
                sb.append("0123456789ABCDEF"[code and 0x0F])
            }
        }
        return sb.toString()
    }

    private fun collectExcludedRanges(
        text: String,
        mentions: List<ComposerInlineToken>,
    ): List<Pair<Int, Int>> {
        val excluded = mutableListOf<Pair<Int, Int>>()
        collectCodeRanges(text, excluded)

        // Mask code spans/fences, file links (`[posts.$postId.tsx](...)`), and context references
        // (`goat-context://`) before math scanning so `$` or `\[` inside them never starts a formula.
        val masked = text.toCharArray()
        for ((start, end) in excluded) {
            for (i in start until end.coerceAtMost(masked.size)) masked[i] = 'x'
        }
        for (token in mentions) {
            if (token.type == ComposerInlineTokenType.MENTION && token.source.startsWith("[")) {
                for (i in token.start until token.end.coerceAtMost(masked.size)) masked[i] = 'x'
            }
        }
        if (text.contains("://v1/")) {
            for (ctx in CONTEXT_LINK_REGEX.findAll(text)) {
                val start = ctx.range.first
                val end = ctx.range.last + 1
                excluded.add(start to end)
                for (i in start until end.coerceAtMost(masked.size)) masked[i] = 'x'
            }
        }
        val maskedStr = String(masked)
        if (maskedStr.contains("\\[") || maskedStr.contains("\\(") || mayContainDollarMath(maskedStr)) {
            for (m in DISPLAY_BRACKET_MATH_REGEX.findAll(maskedStr)) excluded.add(m.range.first to (m.range.last + 1))
            for (m in INLINE_PAREN_MATH_REGEX.findAll(maskedStr)) excluded.add(m.range.first to (m.range.last + 1))
            for (m in DOUBLE_DOLLAR_MATH_REGEX.findAll(maskedStr)) excluded.add(m.range.first to (m.range.last + 1))
            for (m in SINGLE_DOLLAR_MATH_REGEX.findAll(maskedStr)) excluded.add(m.range.first to (m.range.last + 1))
        }
        return excluded
    }

    private fun mayContainDollarMath(text: String): Boolean {
        var opened = false
        for (i in text.indices) {
            val ch = text[i]
            if (ch == '\n' || ch == '\r') {
                opened = false
            } else if (ch == '$' && (i == 0 || text[i - 1] != '\\')) {
                val isDouble = (i > 0 && text[i - 1] == '$') || (i + 1 < text.length && text[i + 1] == '$')
                val followedByDigit = i + 1 < text.length && text[i + 1].isDigit()
                if (opened && text[i - 1] != ' ' && (isDouble || !followedByDigit)) return true
                opened = true
            }
        }
        return false
    }

    /** Code spans and fences of [text] as start and end offsets; a link in there is only an example. */
    internal fun codeRanges(text: String): List<Pair<Int, Int>> = ArrayList<Pair<Int, Int>>().also { collectCodeRanges(text, it) }

    private fun collectCodeRanges(text: String, out: MutableList<Pair<Int, Int>>) {
        if (!text.contains('`') && !text.contains("~~~")) return
        var i = 0
        val len = text.length
        while (i < len) {
            val atLineStart = i == 0 || text[i - 1] == '\n'
            val ch = text[i]
            if (atLineStart && (ch == '`' || ch == '~')) {
                var run = 0
                while (i + run < len && text[i + run] == ch) run++
                if (run >= 3) {
                    val fenceStart = i
                    val lineEnd = text.indexOf('\n', i + run).let { if (it == -1) len else it }
                    var scan = if (lineEnd < len) lineEnd + 1 else len
                    var closedEnd = -1
                    while (scan < len) {
                        val nextNl = text.indexOf('\n', scan).let { if (it == -1) len else it }
                        var p = scan
                        while (p < nextNl && (text[p] == ' ' || text[p] == '\t')) p++
                        var closeRun = 0
                        while (p + closeRun < nextNl && text[p + closeRun] == ch) closeRun++
                        var tail = p + closeRun
                        while (tail < nextNl && (text[tail] == ' ' || text[tail] == '\t' || text[tail] == '\r')) tail++
                        if (closeRun >= run && tail == nextNl) {
                            closedEnd = nextNl
                            break
                        }
                        scan = if (nextNl < len) nextNl + 1 else len
                    }
                    if (closedEnd != -1) {
                        out.add(fenceStart to closedEnd)
                        i = closedEnd
                        continue
                    }
                }
            }
            if (ch == '`') {
                var run = 0
                while (i + run < len && text[i + run] == '`') run++
                val codeStart = i
                var scan = i + run
                var closed = -1
                while (scan < len) {
                    if (text[scan] == '\n') break
                    if (text[scan] == '`') {
                        var closeRun = 0
                        while (scan + closeRun < len && text[scan + closeRun] == '`') closeRun++
                        if (closeRun == run) {
                            closed = scan + closeRun
                            break
                        }
                        scan += closeRun
                        continue
                    }
                    scan++
                }
                if (closed != -1) {
                    out.add(codeStart to closed)
                    i = closed
                    continue
                }
                i += run
                continue
            }
            i++
        }
    }
}

/**
 * WCAG AA (>= 4.5:1) verified inline token colors matching RN `composerChipPresentation.ts`
 * (`skill`: plum/violet, `mention`: teal, `slash_command`: theme focus) across Light & Dark
 * Recessed Precision surfaces (composer capsule & user bubble `groupedCard`).
 */
object ComposerInlineTokenPalette {
    val LightSkillForeground = Color(0xFF7B2D8A)
    val DarkSkillForeground = Color(0xFFE1A5EC)
    val LightMentionForeground = Color(0xFF006678)
    val DarkMentionForeground = Color(0xFF56D8EC)

    fun spanStyleFor(type: ComposerInlineTokenType, colors: GoatColorTokens): SpanStyle {
        val fg = when (type) {
            ComposerInlineTokenType.SKILL -> if (colors.isDark) DarkSkillForeground else LightSkillForeground
            ComposerInlineTokenType.MENTION -> if (colors.isDark) DarkMentionForeground else LightMentionForeground
            ComposerInlineTokenType.SLASH_COMMAND -> colors.focus
        }
        val bgAlpha = if (colors.isDark) 0.16f else 0.12f
        return SpanStyle(
            color = fg,
            background = fg.copy(alpha = bgAlpha),
            fontWeight = GoatTokens.emphasisWeight(FontWeight.Medium),
        )
    }
}

/**
 * Applies inline `$skill`, `@mention`, and `/command` highlighting onto [text] while preserving
 * exact 1:1 character length so Compose IME composition & cursor offsets remain 100% invariant.
 */
fun buildComposerInlineHighlightedAnnotatedString(
    text: String,
    colors: GoatColorTokens,
    includeSlashCommands: Boolean = true,
): AnnotatedString {
    val tokens = ComposerInlineTokens.collectComposerHighlightTokens(
        text = text,
        includeSlashCommands = includeSlashCommands,
    )
    if (tokens.isEmpty()) return AnnotatedString(text)
    return buildAnnotatedString {
        append(text)
        for (token in tokens) {
            addStyle(
                style = ComposerInlineTokenPalette.spanStyleFor(token.type, colors),
                start = token.start,
                end = token.end,
            )
        }
    }
}

/**
 * Appends [text] into an existing [AnnotatedString.Builder] with inline `$skill`, `@mention`,
 * and optional leading `/command` token styles (used by user message bubbles without altering
 * inline code, links, or text glued immediately after another inline token).
 */
fun AnnotatedString.Builder.appendComposerInlineHighlightedText(
    text: String,
    colors: GoatColorTokens,
    includeSlashCommands: Boolean = false,
    precededByBoundary: Boolean = true,
) {
    val baseOffset = length
    append(text)
    if (text.isEmpty()) return
    val scanText = if (precededByBoundary) text else "a$text"
    val shift = if (precededByBoundary) 0 else 1
    val tokens = ComposerInlineTokens.collectComposerHighlightTokens(
        text = scanText,
        includeSlashCommands = includeSlashCommands && precededByBoundary,
    )
    for (token in tokens) {
        val start = token.start - shift
        val end = token.end - shift
        if (start >= 0 && end <= text.length && start < end) {
            addStyle(
                style = ComposerInlineTokenPalette.spanStyleFor(token.type, colors),
                start = baseOffset + start,
                end = baseOffset + end,
            )
        }
    }
}

/**
 * IME-safe Compose [VisualTransformation] for the thread composer input field.
 *
 * Text without mention links keeps strict 1:1 offsets ([OffsetMapping.Identity]) so Korean Hangul jamo composition, cursor
 * placement, selection handles, and backspace never drift or glitch. A mention link shows only its label; its field passes
 * edits through [ComposerMentionLinks.keepWhole].
 */
class ComposerInlineTokenVisualTransformation(
    private val colors: GoatColorTokens,
    private val includeSlashCommands: Boolean = true,
    /** False for fields that only turn mention links into labels. */
    private val highlightsTokens: Boolean = true,
) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText {
        val raw = text.text
        val tokens = if (!highlightsTokens) emptyList() else ComposerInlineTokens.collectComposerHighlightTokens(
            text = raw,
            includeSlashCommands = includeSlashCommands,
        )
        val links = ComposerMentionLinks.find(raw)
        if (links.isNotEmpty()) return withLabels(text, links, tokens)
        if (tokens.isEmpty()) {
            return TransformedText(text, OffsetMapping.Identity)
        }
        val highlighted = buildAnnotatedString {
            append(text)
            for (token in tokens) {
                addStyle(
                    style = ComposerInlineTokenPalette.spanStyleFor(token.type, colors),
                    start = token.start,
                    end = token.end,
                )
            }
        }
        return TransformedText(highlighted, OffsetMapping.Identity)
    }

    private fun withLabels(text: AnnotatedString, links: List<ComposerMentionLink>, tokens: List<ComposerInlineToken>): TransformedText {
        val offsets = ComposerMentionOffsetMapping(links)
        val shown = buildAnnotatedString {
            var cursor = 0
            for (link in links) {
                append(text.subSequence(cursor, link.start))
                pushStyle(ComposerInlineTokenPalette.spanStyleFor(ComposerInlineTokenType.MENTION, colors))
                append(link.label)
                pop()
                cursor = link.end
            }
            append(text.subSequence(cursor, text.length))
            for (token in tokens) {
                if (links.any { token.start < it.end && token.end > it.start }) continue
                addStyle(
                    style = ComposerInlineTokenPalette.spanStyleFor(token.type, colors),
                    start = offsets.originalToTransformed(token.start),
                    end = offsets.originalToTransformed(token.end),
                )
            }
        }
        return TransformedText(shown, offsets)
    }

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is ComposerInlineTokenVisualTransformation) return false
        return colors == other.colors && includeSlashCommands == other.includeSlashCommands && highlightsTokens == other.highlightsTokens
    }

    override fun hashCode(): Int = 31 * (31 * colors.hashCode() + includeSlashCommands.hashCode()) + highlightsTokens.hashCode()
}
