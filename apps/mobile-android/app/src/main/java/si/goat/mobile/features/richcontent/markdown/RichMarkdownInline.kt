package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import si.goat.mobile.features.richcontent.math.INLINE_MATH_ID_PREFIX
import si.goat.mobile.features.richcontent.math.isRenderableInlineMath
import si.goat.mobile.features.richcontent.math.matchInlineMath
import si.goat.mobile.navigation.GoatDeepLink

/** Colours inline Markdown uses: link, inline code ink and its background. */
data class InlineMarkdownColors(
    val link: Color,
    val code: Color,
    val codeBackground: Color,
)

/** An inline image in a paragraph (`![alt](src "title")`), with its place in the text. */
data class InlineImageMatch(val range: IntRange, val source: String, val alt: String, val title: String?)

private val IMAGE = Regex("""!\[([^\]]*)]\(\s*(<[^>]*>|[^)\s]+)(?:\s+"([^"]*)")?\s*\)""")
private val AUTOLINK = Regex("""<(https?://[^>\s]+)>|(?<![\w/])(https?://[^\s<>()]+[^\s<>().,;:!?'"])""")
private val BARE_THREAD_LINK = Regex("""(?<![\w/])(?:goat-thread|t3-thread)://v1/[^\s<>()\[\]'"`]*[^\s<>()\[\]'"`.,;:!?]""")

/** Every inline image of a paragraph, in order. */
fun findInlineImages(text: String): List<InlineImageMatch> = IMAGE.findAll(text).map { match ->
    InlineImageMatch(
        range = match.range,
        alt = match.groupValues[1],
        source = match.groupValues[2].removePrefix("<").removeSuffix(">"),
        title = match.groupValues[3].ifEmpty { null },
    )
}.toList()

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
    val builder = AnnotatedString.Builder()
    appendInline(builder, text, colors, LinkRules(allowFileLinks, canOpenAppLink, canOpenThreadLink, mathEnabled))
    return builder.toAnnotatedString()
}

const val LINK_TAG = "rich-link"

/** Annotation over an inline formula's placeholder; its item is the TeX ([MarkdownText] sizes and draws it). */
const val INLINE_MATH_TAG = "rich-inline-math"

private class LinkRules(
    val allowFileLinks: Boolean,
    val canOpenAppLink: (GoatDeepLink) -> Boolean,
    val canOpenThreadLink: (String) -> Boolean,
    val mathEnabled: Boolean,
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
    href.startsWith("http://", ignoreCase = true) ||
        href.startsWith("https://", ignoreCase = true) ||
        parseThreadLinkHref(href)?.let(canOpenThreadLink) == true ||
        GoatDeepLink.parse(href)?.let(canOpenAppLink) == true ||
        (allowFileLinks && parseMarkdownFileLink(href)?.let { resolveFileLinkPath(it.path) } != null)

private fun appendInline(
    builder: AnnotatedString.Builder,
    text: String,
    colors: InlineMarkdownColors,
    rules: LinkRules,
) {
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
            val close = text.indexOf("`".repeat(ticks), i + ticks)
            if (close > 0) {
                flush()
                val code = text.substring(i + ticks, close).let { if (it.startsWith(' ') && it.endsWith(' ') && it.isNotBlank()) it.substring(1, it.length - 1) else it }
                builder.pushStyle(SpanStyle(fontFamily = FontFamily.Monospace, color = colors.code, background = colors.codeBackground))
                builder.append(code)
                builder.pop()
                i = close + ticks
                continue
            }
        }
        if (c == '[') {
            val link = matchLink(text, i)
            if (link != null) {
                flush()
                if (isOpenableMarkdownHref(link.href, rules.allowFileLinks, rules.canOpenAppLink, rules.canOpenThreadLink)) {
                    builder.pushStringAnnotation(LINK_TAG, link.href)
                    builder.pushStyle(SpanStyle(color = colors.link))
                    appendInline(builder, link.label, colors, rules)
                    builder.pop()
                    builder.pop()
                } else {
                    // A link the app cannot open (an unopenable file path, an unknown scheme) reads as its plain label.
                    appendInline(builder, link.label, colors, rules)
                }
                i = link.end
                continue
            }
        }
        if (c == '<' || c == 'h') {
            val auto = AUTOLINK.matchAt(text, i)
            if (auto != null) {
                flush()
                val href = auto.groupValues[1].ifEmpty { auto.groupValues[2] }
                builder.pushStringAnnotation(LINK_TAG, href)
                builder.pushStyle(SpanStyle(color = colors.link))
                builder.append(href)
                builder.pop()
                builder.pop()
                i = auto.range.last + 1
                continue
            }
        }
        if (c == 'g' || c == 't') {
            val bare = BARE_THREAD_LINK.matchAt(text, i)
            val threadId = bare?.value?.let(::parseThreadLinkHref)
            if (bare != null && threadId != null && rules.canOpenThreadLink(threadId)) {
                flush()
                builder.pushStringAnnotation(LINK_TAG, bare.value)
                builder.pushStyle(SpanStyle(color = colors.link))
                builder.append(bare.value)
                builder.pop()
                builder.pop()
                i = bare.range.last + 1
                continue
            }
        }
        if (c == '$' && rules.mathEnabled) {
            // RN md4c latexMath (EnrichedMarkdownText.tsx:314-317): inline formulas when math rendering is on (N9-104).
            val span = matchInlineMath(text, i)
            if (span != null && isRenderableInlineMath(span.tex)) {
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
                appendInline(builder, text.substring(i + delimiter.length, close), colors, rules)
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

private fun wordBoundaryBefore(text: String, index: Int): Boolean = index == 0 || !text[index - 1].isLetterOrDigit()

private fun findClose(text: String, from: Int, delimiter: String): Int {
    var index = from
    while (true) {
        val found = text.indexOf(delimiter, index)
        if (found < 0) return -1
        val single = delimiter.length == 1
        val doubled = single && (text.getOrNull(found + 1) == delimiter[0] || text.getOrNull(found - 1) == delimiter[0])
        if (!text[found - 1].isWhitespace() && !doubled &&
            (delimiter[0] != '_' || found + delimiter.length >= text.length || !text[found + delimiter.length].isLetterOrDigit())
        ) {
            return found
        }
        index = found + delimiter.length
        if (index >= text.length) return -1
    }
}

private data class LinkMatch(val label: String, val href: String, val end: Int)

private fun matchLink(text: String, start: Int): LinkMatch? {
    var depth = 0
    var index = start
    while (index < text.length) {
        when (text[index]) {
            '\\' -> index++
            '[' -> depth++
            ']' -> {
                depth--
                if (depth == 0) break
            }
        }
        index++
    }
    if (index >= text.length || text.getOrNull(index + 1) != '(') return null
    val close = text.indexOf(')', index + 2)
    if (close < 0) return null
    val target = text.substring(index + 2, close).trim()
    val href = target.substringBefore(' ').removePrefix("<").removeSuffix(">")
    if (href.isEmpty()) return null
    return LinkMatch(text.substring(start + 1, index), href, close + 1)
}
