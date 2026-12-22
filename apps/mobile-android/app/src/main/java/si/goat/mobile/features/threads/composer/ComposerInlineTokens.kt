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
 * - Leading `/command` highlighting (excluding filesystem paths like `/usr/bin/foo`)
 * - TeX math & Markdown code-span/fence masking so literal tokens inside formulas or code stay plain text.
 */
object ComposerInlineTokens {
    private const val MAX_FILE_LINK_LABEL_LENGTH = 512

    private const val SKILL_MENTION_SOURCE =
        """(^|\s)\p{Sc}(?![0-9][0-9_]*(?:[kKmMbBtT]|[eE][0-9]+)?(?:\s|$))(?=[a-zA-Z0-9:_-]*[a-zA-Z])([a-zA-Z0-9][a-zA-Z0-9:_-]*)"""

    /** Matches `$skill` followed by whitespace (confirmed composer pill boundary). */
    private val SKILL_TOKEN_REGEX = Regex("""$SKILL_MENTION_SOURCE(?=\s)""")

    /** Matches `$skill` followed by whitespace or end of string (`SKILL_MENTION_PATTERN` in TS). */
    val SKILL_MENTION_PATTERN: Regex = Regex("""$SKILL_MENTION_SOURCE(?=\s|$)""")

    /** Matches `@mention` or `@"quoted path"` followed by whitespace (`MENTION_TOKEN_REGEX` in TS). */
    val MENTION_TOKEN_REGEX: Regex = Regex("""(^|\s)@(?:"((?:\\.|[^"\\])*)"|([^\s@"]+))(?=\s)""")

    /** Matches `@mention` or `@"quoted path"` followed by whitespace or end of string. */
    private val MENTION_HIGHLIGHT_REGEX = Regex("""(^|\s)@(?:"((?:\\.|[^"\\])*)"|([^\s@"]+))(?=\s|$)""")

    private val FILE_LINK_TOKEN_REGEX = Regex(
        """(^|\s)\[((?:\\.|&#9[13];|&(?!#9[13];)|[^\[\]\\&]){0,$MAX_FILE_LINK_LABEL_LENGTH})\]\(([^)\s]+)\)(?=\s)""",
    )
    private val FILE_LINK_HIGHLIGHT_REGEX = Regex(
        """(^|\s)\[((?:\\.|&#9[13];|&(?!#9[13];)|[^\[\]\\&]){0,$MAX_FILE_LINK_LABEL_LENGTH})\]\(([^)\s]+)\)(?=\s|$)""",
    )

    /** Leading `/command` at line start (never matches paths with a second slash like `/usr/bin`). */
    val SLASH_COMMAND_REGEX: Regex = Regex("""(^|\n)(/[a-zA-Z][a-zA-Z0-9:_-]*)(?=\s|$)""")

    private val URI_SCHEME_REGEX = Regex("""^[A-Za-z][A-Za-z0-9+.-]*:""")
    private val WINDOWS_DRIVE_PATH_REGEX = Regex("""^[A-Za-z]:[\\/]""")
    private val SCOPED_PACKAGE_REFERENCE_REGEX =
        Regex("""^[a-z0-9][a-z0-9._-]*/[a-z0-9][a-z0-9._-]*(?:/[^\s@"]+)*$""")
    private val DECORATOR_CALL_REFERENCE_REGEX =
        Regex("""^[\p{L}_$][\p{L}\p{N}\p{Mn}\p{Mc}_.$\u200c\u200d]*\(""")
    private val FILE_LINK_ESCAPE_REGEX = Regex("""\\(.)|&#9(1|3);""")
    private val QUOTED_UNESCAPE_REGEX = Regex("""\\(["\\])""")
    private val CONTEXT_LINK_REGEX =
        Regex("""(!?)\[[^\[\]\n]{0,512}\]\((?:goat-context|t3-context)://v1/[^\s)]{1,200}\)""")

    private val DISPLAY_BRACKET_MATH_REGEX = Regex("""\\\[[\s\S]*?\\\]""")
    private val INLINE_PAREN_MATH_REGEX = Regex("""\\\([\s\S]*?\\\)""")
    private val DOUBLE_DOLLAR_MATH_REGEX = Regex("""\$\$[\s\S]*?\$\$""")
    private val SINGLE_DOLLAR_MATH_REGEX = Regex("""(?<!\\)\$(?!\s)([^\n$]+?)(?<!\s)(?<!\\)\$""")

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
            for (match in SLASH_COMMAND_REGEX.findAll(text)) {
                val prefix = match.groupValues[1]
                val command = match.groupValues[2]
                if (command.length < 2) continue
                val start = match.range.first + prefix.length
                val end = start + command.length
                matches.add(
                    ComposerInlineToken(
                        type = ComposerInlineTokenType.SLASH_COMMAND,
                        value = command.substring(1),
                        source = command,
                        start = start,
                        end = end,
                    ),
                )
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
                if (encodedPath.startsWith("//")) continue
                val label = FILE_LINK_ESCAPE_REGEX.replace(rawLabel) { esc ->
                    esc.groupValues[1].ifEmpty { if (esc.groupValues[2] == "1") "[" else "]" }
                }
                val decoded = decodePercentSafe(encodedPath)
                val hasExternalScheme =
                    URI_SCHEME_REGEX.containsMatchIn(decoded) && !WINDOWS_DRIVE_PATH_REGEX.containsMatchIn(decoded)
                val path = normalizeFileLinkPath(encodedPath, decoded)
                val separatorIndex = maxOf(path.lastIndexOf('/'), path.lastIndexOf('\\'))
                val basename = if (separatorIndex >= 0) path.substring(separatorIndex + 1) else path
                if (path.isEmpty() || hasExternalScheme || label != basename) continue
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

    private fun normalizeFileLinkPath(encodedPath: String, decodedPath: String): String {
        if (!encodedPath.startsWith("./")) return decodedPath
        val stripped = decodedPath.removePrefix("./")
        val hasDisallowedScheme =
            URI_SCHEME_REGEX.containsMatchIn(stripped) && !WINDOWS_DRIVE_PATH_REGEX.containsMatchIn(stripped)
        return if (hasDisallowedScheme || stripped.startsWith("//")) stripped else decodedPath
    }

    private fun collectExcludedRanges(
        text: String,
        mentions: List<ComposerInlineToken>,
    ): List<Pair<Int, Int>> {
        val excluded = mutableListOf<Pair<Int, Int>>()
        collectCodeRanges(text, excluded)

        // Mask file links (`[posts.$postId.tsx](...)`) & context references (`goat-context://`) before math scanning.
        val masked = text.toCharArray()
        for (token in mentions) {
            if (token.type == ComposerInlineTokenType.MENTION && token.source.startsWith("[")) {
                for (i in token.start until token.end) masked[i] = 'x'
            }
        }
        if (text.contains("://v1/")) {
            for (ctx in CONTEXT_LINK_REGEX.findAll(text)) {
                val start = ctx.range.first
                val end = ctx.range.last + 1
                excluded.add(start to end)
                for (i in start until end) masked[i] = 'x'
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
            } else if (ch == '$') {
                if (opened && i > 0 && text[i - 1] != ' ') return true
                opened = true
            }
        }
        return false
    }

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
 * and `/command` token styles (used by user message bubbles without altering inline code/links).
 */
fun AnnotatedString.Builder.appendComposerInlineHighlightedText(
    text: String,
    colors: GoatColorTokens,
    includeSlashCommands: Boolean = true,
) {
    val baseOffset = length
    append(text)
    val tokens = ComposerInlineTokens.collectComposerHighlightTokens(
        text = text,
        includeSlashCommands = includeSlashCommands,
    )
    for (token in tokens) {
        addStyle(
            style = ComposerInlineTokenPalette.spanStyleFor(token.type, colors),
            start = baseOffset + token.start,
            end = baseOffset + token.end,
        )
    }
}

/**
 * IME-safe Compose [VisualTransformation] for the thread composer input field.
 *
 * Uses strict 1:1 text preservation with [OffsetMapping.Identity] so Korean Hangul jamo
 * composition, cursor placement, selection handles, and backspace never drift or glitch.
 */
class ComposerInlineTokenVisualTransformation(
    private val colors: GoatColorTokens,
    private val includeSlashCommands: Boolean = true,
) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText {
        val raw = text.text
        val tokens = ComposerInlineTokens.collectComposerHighlightTokens(
            text = raw,
            includeSlashCommands = includeSlashCommands,
        )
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

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is ComposerInlineTokenVisualTransformation) return false
        return colors == other.colors && includeSlashCommands == other.includeSlashCommands
    }

    override fun hashCode(): Int = 31 * colors.hashCode() + includeSlashCommands.hashCode()
}
