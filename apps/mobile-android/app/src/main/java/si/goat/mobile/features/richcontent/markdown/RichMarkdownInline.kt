package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import si.goat.mobile.designsystem.theme.GoatMarkTheme
import si.goat.mobile.features.richcontent.marks.InlineMark
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.richcontent.marks.isMarkBracket
import si.goat.mobile.features.richcontent.marks.isMarkSyntaxInFormula
import si.goat.mobile.features.richcontent.marks.withInlineMarks
import si.goat.mobile.features.richcontent.math.INLINE_MATH_ID_PREFIX
import si.goat.mobile.features.richcontent.math.isRenderableInlineMath
import si.goat.mobile.features.richcontent.math.matchInlineMath
import si.goat.mobile.navigation.GoatDeepLink

/** Colours inline Markdown uses: link, inline code ink and its background. */
data class InlineMarkdownColors(
    val link: Color,
    val code: Color,
    val codeBackground: Color,
    /** How a mark is drawn. Null reads as plain text. */
    val markLook: (InlineMark) -> GoatMarkTheme.Look? = { null },
)

/** An inline image in a paragraph (`![alt](src "title")`), with its place in the text. */
data class InlineImageMatch(val range: IntRange, val source: String, val alt: String, val title: String?)

private val ANGLE_AUTOLINK = Regex("""<(https?://[^>\s]+)>""", RegexOption.IGNORE_CASE)
private val BARE_THREAD_LINK = Regex("""(?<![\w/])(?:codex://threads/[0-9a-fA-F-]{36}(?![A-Za-z0-9_/?#-])|(?:goat-thread|t3-thread)://v1/[^\s<>()\[\]'"`\u1100-\u11FF\u3000-\u318F\u3400-\u4DBF\u4E00-\u9FFF\uAC00-\uD7AF\uF900-\uFAFF\uFF00-\uFFEF]*[^\s<>()\[\]'"`.,;:!?\u1100-\u11FF\u3000-\u318F\u3400-\u4DBF\u4E00-\u9FFF\uAC00-\uD7AF\uF900-\uFAFF\uFF00-\uFFEF])""")
private const val MAX_INLINE_DEPTH = 16

internal fun isCjkOrHangulChar(ch: Char): Boolean {
    val code = ch.code
    return code in 0x1100..0x11FF ||
        code in 0x3000..0x318F ||
        code in 0x3400..0x4DBF ||
        code in 0x4E00..0x9FFF ||
        code in 0xAC00..0xD7AF ||
        code in 0xF900..0xFAFF ||
        code in 0xFF00..0xFFEF
}

private fun isAsciiOrLatinWordChar(ch: Char): Boolean = ch.isLetterOrDigit() && !isCjkOrHangulChar(ch)

/** Every inline image of a paragraph, in order. */
fun findInlineImages(text: String): List<InlineImageMatch> = findMarkdownImageSpans(text).map { span ->
    InlineImageMatch(
        range = span.range,
        alt = span.alt,
        source = span.url.removePrefix("<").removeSuffix(">"),
        title = span.title.ifEmpty { null },
    )
}

/**
 * Inline Markdown to styled text: `**strong**`, `__strong__`, `*em*`, `_em_`, `~~strike~~`, `` `code` ``,
 * `[label](href)`, `<https://…>` and bare https links, and backslash escapes. A link carries a string
 * annotation with tag [LINK_TAG] holding its href; the renderer turns it into a clickable link.
 * When [allowFileLinks] is true (caller verified `navigator.canOpen(GoatRouteName.ThreadFile)` and a
 * conversation thread is in scope), workspace file links become clickable links too. An app link
 * (`goat2://…`) is a link only when [canOpenAppLink] says the app can open it (the navigator's
 * [canOpenLink]); without a check it stays plain text.
 */
fun inlineMarkdown(
    text: String,
    colors: InlineMarkdownColors,
    allowFileLinks: Boolean = false,
    canOpenAppLink: (GoatDeepLink) -> Boolean = { false },
    canOpenThreadLink: (threadId: String) -> Boolean = { false },
    mathEnabled: Boolean = false,
): AnnotatedString {
    RustRichMarkdownBridge.parseInlineToAnnotatedStringOrNull(
        text = text,
        colors = colors,
        allowFileLinks = allowFileLinks,
        canOpenAppLink = canOpenAppLink,
        canOpenThreadLink = canOpenThreadLink,
        mathEnabled = mathEnabled,
    )?.let { return it }
    val builder = AnnotatedString.Builder()
    appendInline(builder, InlineMarkScanner.guardingEscapes(text), colors, LinkRules(allowFileLinks, canOpenAppLink, canOpenThreadLink, mathEnabled))
    return builder.toAnnotatedString().withInlineMarks(colors.markLook)
}

const val LINK_TAG = "rich-link"

/** Annotation over an inline thread chip (`goat-thread://v1/...`) for monochrome pill rendering. */
const val THREAD_CHIP_TAG = "rich-thread-chip"
const val THREAD_CHIP_ID_PREFIX = "rich-thread-chip:"

/** Annotation over an inline formula's placeholder; its item is the TeX ([MarkdownText] sizes and draws it). */
const val INLINE_MATH_TAG = "rich-inline-math"

private data class LinkRules(
    val allowFileLinks: Boolean,
    val canOpenAppLink: (GoatDeepLink) -> Boolean,
    val canOpenThreadLink: (String) -> Boolean,
    val mathEnabled: Boolean,
    val insideLink: Boolean = false,
)

/**
 * Whether a Markdown link opens something here: a web page, an app link whose route [canOpenAppLink]
 * confirms, a thread link (`goat-thread://v1/<id>`) [canOpenThreadLink] confirms, or — only when
 * [allowFileLinks] is true — a workspace file link that opens `GoatRoute.ThreadFile`.
 */
fun isOpenableMarkdownHref(
    href: String,
    allowFileLinks: Boolean = false,
    canOpenAppLink: (GoatDeepLink) -> Boolean = { false },
    canOpenThreadLink: (String) -> Boolean = { false },
): Boolean =
    ((href.startsWith("http://", ignoreCase = true) || href.startsWith("https://", ignoreCase = true)) && !isWebLinkNeverFromAMessage(href)) ||
        parseThreadLinkHref(href)?.let(canOpenThreadLink) == true ||
        messageAppLink(href)?.let(canOpenAppLink) == true ||
        (allowFileLinks && parseMarkdownFileLink(href)?.let { resolveFileLinkPath(it.path) } != null)

private fun appendInline(
    builder: AnnotatedString.Builder,
    text: String,
    colors: InlineMarkdownColors,
    rules: LinkRules,
    depth: Int = 0,
) {
    if (depth >= MAX_INLINE_DEPTH) {
        builder.append(text)
        return
    }
    var i = 0
    val plain = StringBuilder()
    fun flush() {
        if (plain.isNotEmpty()) {
            builder.append(plain.toString())
            plain.clear()
        }
    }
    while (i < text.length) {
        val c = text[i]
        if (c == '\\' && i + 1 < text.length && text[i + 1] in ESCAPABLE) {
            plain.append(text[i + 1])
            i += 2
            continue
        }
        if (c == '`') {
            val ticks = text.countRun(i, '`')
            val close = findClosingBackticks(text, i + ticks, ticks)
            if (close >= 0) {
                flush()
                val code = text.substring(i + ticks, close).let { if (it.startsWith(' ') && it.endsWith(' ') && it.isNotBlank()) it.substring(1, it.length - 1) else it }
                val fileCandidate = if (!rules.insideLink && rules.allowFileLinks) inlineCodeFilePathCandidate(code) else null
                val parsedFile = fileCandidate?.let(::parseMarkdownFileLink)?.takeIf { resolveFileLinkPath(it.path) != null }
                if (fileCandidate != null && parsedFile != null) {
                    appendFileLinkChip(builder, fileCandidate, parsedFile, code)
                } else {
                    builder.pushStyle(SpanStyle(fontFamily = FontFamily.Monospace, color = colors.code, background = colors.codeBackground))
                    builder.append(code)
                    builder.pop()
                }
                i = close + ticks
                continue
            }
            plain.append(text, i, i + ticks)
            i += ticks
            continue
        }
        if (c == '[' && !rules.insideLink && !isMarkBracket(text, i)) {
            val link = matchLink(text, i)?.let { it.copy(label = InlineMarkScanner.strip(it.label)) }
            if (link != null) {
                flush()
                val threadId = parseThreadLinkHref(link.href)
                val artifact = parseArtifactLinkHref(link.href)
                val parsedFile = if (threadId == null && rules.allowFileLinks) {
                    parseMarkdownFileLink(link.href)?.takeIf { resolveFileLinkPath(it.path) != null }
                } else {
                    null
                }
                if (threadId != null && rules.canOpenThreadLink(threadId)) {
                    val label = AnnotatedString.Builder()
                        .apply { appendInline(this, link.label, colors, rules.copy(allowFileLinks = false, insideLink = true), depth + 1) }
                        .toAnnotatedString()
                        .text
                        .let(::threadChipItem)
                        .ifBlank { threadId }
                    builder.pushStringAnnotation(LINK_TAG, link.href)
                    builder.pushStringAnnotation(THREAD_CHIP_TAG, label)
                    builder.appendInlineContent(THREAD_CHIP_ID_PREFIX + label, label)
                    builder.pop()
                    builder.pop()
                } else if (artifact != null && isOpenableMarkdownHref(link.href, canOpenAppLink = rules.canOpenAppLink)) {
                    val label = AnnotatedString.Builder()
                        .apply { appendInline(this, link.label, colors, rules.copy(allowFileLinks = false, insideLink = true), depth + 1) }
                        .toAnnotatedString()
                        .text
                    appendArtifactChip(builder, link.href, artifact, label)
                } else if (parsedFile != null) {
                    val label = AnnotatedString.Builder()
                        .apply { appendInline(this, link.label, colors, rules.copy(allowFileLinks = false, insideLink = true), depth + 1) }
                        .toAnnotatedString()
                        .text
                    appendFileLinkChip(builder, link.href, parsedFile, label)
                } else if (isOpenableMarkdownHref(link.href, rules.allowFileLinks, rules.canOpenAppLink, rules.canOpenThreadLink)) {
                    builder.pushStringAnnotation(LINK_TAG, link.href)
                    builder.pushStyle(SpanStyle(color = colors.link))
                    appendSourceControlLinkIcon(builder, link.href)
                    appendInline(builder, link.label, colors, rules.copy(insideLink = true), depth + 1)
                    builder.pop()
                    builder.pop()
                } else {
                    // A link the app cannot open (an unopenable file path, an unknown scheme) reads as its plain label.
                    appendInline(builder, link.label, colors, rules, depth + 1)
                }
                i = link.end
                continue
            }
        }
        if (c == '<' && !rules.insideLink) {
            val angle = ANGLE_AUTOLINK.matchAt(text, i)
            if (angle != null) {
                flush()
                val href = angle.groupValues[1]
                i = angle.range.last + 1
                if (isWebLinkNeverFromAMessage(href)) {
                    builder.append(href)
                    continue
                }
                builder.pushStringAnnotation(LINK_TAG, href)
                builder.pushStyle(SpanStyle(color = colors.link))
                appendSourceControlLinkIcon(builder, href)
                builder.append(href)
                builder.pop()
                builder.pop()
                continue
            }
        }
        if ((c == 'h' || c == 'H') && !rules.insideLink) {
            val bareEnd = matchBareHttpUrlEnd(text, i)
            if (bareEnd > i) {
                flush()
                val href = text.substring(i, bareEnd)
                i = bareEnd
                if (isWebLinkNeverFromAMessage(href)) {
                    builder.append(href)
                    continue
                }
                builder.pushStringAnnotation(LINK_TAG, href)
                builder.pushStyle(SpanStyle(color = colors.link))
                appendSourceControlLinkIcon(builder, href)
                builder.append(href)
                builder.pop()
                builder.pop()
                continue
            }
        }
        if ((c == 'g' || c == 't' || c == 'c') && !rules.insideLink) {
            val bare = BARE_THREAD_LINK.matchAt(text, i)
            val threadId = bare?.value?.let(::parseThreadLinkHref)
            if (bare != null && threadId != null && rules.canOpenThreadLink(threadId)) {
                flush()
                builder.pushStringAnnotation(LINK_TAG, bare.value)
                builder.pushStringAnnotation(THREAD_CHIP_TAG, threadId)
                builder.appendInlineContent(THREAD_CHIP_ID_PREFIX + threadId, bare.value)
                builder.pop()
                builder.pop()
                i = bare.range.last + 1
                continue
            }
        }
        if (c == '$' && rules.mathEnabled) {
            // RN md4c latexMath (EnrichedMarkdownText.tsx:314-317): inline formulas when math rendering is on (N9-104).
            val span = matchInlineMath(text, i)
            if (span != null && isRenderableInlineMath(span.tex) && !isMarkSyntaxInFormula(span.tex)) {
                flush()
                builder.pushStringAnnotation(INLINE_MATH_TAG, span.tex)
                builder.appendInlineContent(INLINE_MATH_ID_PREFIX + span.tex, span.tex)
                builder.pop()
                i = span.end
                continue
            }
        }
        val delimiter = when {
            text.startsWith("**", i) -> "**"
            text.startsWith("__", i) && wordBoundaryBefore(text, i) -> "__"
            text.startsWith("~~", i) -> "~~"
            c == '*' -> "*"
            c == '_' && wordBoundaryBefore(text, i) -> "_"
            else -> null
        }
        if (delimiter != null && i + delimiter.length < text.length && !text[i + delimiter.length].isWhitespace()) {
            val close = findClose(text, i + delimiter.length, delimiter)
            if (close > i + delimiter.length) {
                flush()
                builder.pushStyle(
                    when (delimiter) {
                        "**", "__" -> SpanStyle(fontWeight = FontWeight.SemiBold)
                        "~~" -> SpanStyle(textDecoration = TextDecoration.LineThrough)
                        else -> SpanStyle(fontStyle = FontStyle.Italic)
                    },
                )
                appendInline(builder, text.substring(i + delimiter.length, close), colors, rules, depth + 1)
                builder.pop()
                i = close + delimiter.length
                continue
            }
        }
        plain.append(c)
        i++
    }
    flush()
}

private const val ESCAPABLE = "\\`*_{}[]()#+-.!|~<>\$"

private fun String.countRun(start: Int, char: Char): Int {
    var n = 0
    while (start + n < length && this[start + n] == char) n++
    return n
}

private fun wordBoundaryBefore(text: String, index: Int): Boolean =
    index == 0 || !isAsciiOrLatinWordChar(text[index - 1])

private fun matchBareHttpUrlEnd(text: String, start: Int): Int {
    if (start > 0) {
        val prev = text[start - 1]
        if (isAsciiOrLatinWordChar(prev) || prev == '_' || prev == '/') return -1
    }
    val prefixLen = when {
        text.regionMatches(start, "https://", 0, 8, ignoreCase = true) -> 8
        text.regionMatches(start, "http://", 0, 7, ignoreCase = true) -> 7
        else -> return -1
    }
    val n = text.length
    var end = start + prefixLen
    var parenDepth = 0
    while (end < n) {
        val ch = text[end]
        if (ch.isWhitespace() || isCjkOrHangulChar(ch) || ch in "<>\"'`[]") break
        if (ch == '(') {
            parenDepth++
        } else if (ch == ')') {
            if (parenDepth == 0) break
            parenDepth--
        }
        end++
    }
    while (end > start + prefixLen && text[end - 1] in ".,;:!?'\"") {
        end--
    }
    return if (end > start + prefixLen) end else -1
}

private fun findClose(text: String, from: Int, delimiter: String): Int {
    val len = text.length
    val dLen = delimiter.length
    val single = dLen == 1
    var unclosedInnerStar = false
    var index = from
    while (index + dLen <= len) {
        val ch = text[index]
        if (ch == '\\' && index + 1 < len && text[index + 1] in ESCAPABLE) {
            index += 2
            continue
        }
        // Skip inline code spans so `a**b` or `LiveGoatCoreClient` inside **bold** never breaks delimiter matching.
        if (ch == '`') {
            val ticks = text.countRun(index, '`')
            val close = findClosingBackticks(text, index + ticks, ticks)
            index = if (close >= 0) close + ticks else index + ticks
            continue
        }
        // Skip full markdown links [label](href) so underscores/asterisks inside URLs (e.g. thr_abc) never break emphasis.
        if (ch == '[') {
            val link = matchLink(text, index)
            if (link != null) {
                index = link.end
                continue
            }
        }
        if (delimiter == "**" && ch == '*' && text.getOrNull(index + 1) != '*') {
            val canOpen = index + 1 < len && !text[index + 1].isWhitespace()
            val canClose = index > from && !text[index - 1].isWhitespace()
            if (!unclosedInnerStar && canOpen) {
                unclosedInnerStar = true
            } else if (unclosedInnerStar && canClose) {
                unclosedInnerStar = false
            }
            index++
            continue
        }
        if (text.startsWith(delimiter, index)) {
            val doubled = single && (text.getOrNull(index + 1) == delimiter[0] || text.getOrNull(index - 1) == delimiter[0])
            if (index > from && !text[index - 1].isWhitespace() && !doubled &&
                (delimiter[0] != '_' || index + dLen >= len || !isAsciiOrLatinWordChar(text[index + dLen]))
            ) {
                // Only shift for ***bold italic*** or **bold *and italic*** where an inner '*' is open,
                // never for adjacent spans like **결론:***참고* or **A****B**.
                if (delimiter == "**" &&
                    unclosedInnerStar &&
                    index + 2 < len &&
                    text[index + 2] == '*' &&
                    (index + 3 >= len || text[index + 3] != '*')
                ) {
                    return index + 1
                }
                return index
            }
            index += dLen
            continue
        }
        index++
    }
    return -1
}

private data class LinkMatch(val label: String, val href: String, val end: Int)

private fun matchLink(text: String, start: Int): LinkMatch? {
    var depth = 0
    var index = start
    while (index < text.length) {
        when (text[index]) {
            '\\' -> index++
            '`' -> {
                val ticks = text.countRun(index, '`')
                val close = findClosingBackticks(text, index + ticks, ticks)
                index = if (close >= 0) close + ticks - 1 else index + ticks - 1
            }
            '[' -> depth++
            ']' -> {
                depth--
                if (depth == 0) break
            }
        }
        index++
    }
    if (index >= text.length || text.getOrNull(index + 1) != '(') return null
    val destStart = index + 2
    if (destStart >= text.length) return null
    if (text[destStart] == '<') {
        val closeAngle = text.indexOf('>', destStart + 1)
        if (closeAngle < 0 || text.getOrNull(closeAngle + 1) != ')') return null
        val href = text.substring(destStart + 1, closeAngle).trim()
        if (href.isEmpty()) return null
        return LinkMatch(text.substring(start + 1, index), href, closeAngle + 2)
    }
    var parenDepth = 0
    var pos = destStart
    while (pos < text.length) {
        when (text[pos]) {
            '\\' -> pos++
            '(' -> parenDepth++
            ')' -> {
                if (parenDepth == 0) {
                    val target = text.substring(destStart, pos).trim()
                    val href = target.substringBefore(' ').removePrefix("<").removeSuffix(">")
                    if (href.isEmpty()) return null
                    return LinkMatch(text.substring(start + 1, index), href, pos + 1)
                }
                parenDepth--
            }
            '\n' -> return null
        }
        pos++
    }
    return null
}
