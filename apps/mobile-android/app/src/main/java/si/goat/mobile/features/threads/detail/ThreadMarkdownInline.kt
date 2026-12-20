package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.LinkInteractionListener
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import kotlin.math.min

internal const val MAX_INLINE_NESTING_DEPTH = 4

internal sealed interface InlineMarkdownToken {
    data class Text(val text: String) : InlineMarkdownToken
    data class Code(val code: String) : InlineMarkdownToken
    data class Bold(
        val text: String,
        val children: List<InlineMarkdownToken> = listOf(Text(text)),
    ) : InlineMarkdownToken

    data class Italic(
        val text: String,
        val children: List<InlineMarkdownToken> = listOf(Text(text)),
    ) : InlineMarkdownToken

    data class Strikethrough(
        val text: String,
        val children: List<InlineMarkdownToken> = listOf(Text(text)),
    ) : InlineMarkdownToken

    data class Link(
        val label: String,
        val url: String,
        val children: List<InlineMarkdownToken> = listOf(Text(label)),
    ) : InlineMarkdownToken

    data class ThreadRef(val label: String, val href: String, val threadId: String) : InlineMarkdownToken
}

internal data class ThreadRefChipSpec(
    val id: String,
    val label: String,
    val href: String,
    val threadId: String,
)

internal data class InlineMarkdownPresentation(
    val annotated: AnnotatedString,
    val threadChips: List<ThreadRefChipSpec>,
)

internal fun parseInlineMarkdownTokens(
    raw: String,
    depth: Int = 0,
    allowLinks: Boolean = true,
): List<InlineMarkdownToken> {
    if (raw.isEmpty()) return emptyList()
    val tokens = mutableListOf<InlineMarkdownToken>()
    val textBuffer = StringBuilder()

    fun flushText() {
        if (textBuffer.isNotEmpty()) {
            tokens += InlineMarkdownToken.Text(textBuffer.toString())
            textBuffer.setLength(0)
        }
    }

    var i = 0
    val len = raw.length
    var lineEnd = raw.indexOf('\n').let { if (it == -1) len else it }
    // Per-line high-water failure flags prevent quadratic rescanning on pathological unmatched delimiters.
    var noMoreBackticksOnLine = false
    var noMoreCloseAngleOnLine = false
    var noMoreLinkCloseOnLine = false
    var noMoreBoldCloseOnLine = false
    var noMoreStrikeCloseOnLine = false
    var noMoreItalicCloseOnLine = false

    while (i < len) {
        val ch = raw[i]
        if (ch == '\n') {
            textBuffer.append(ch)
            i++
            lineEnd = raw.indexOf('\n', startIndex = i).let { if (it == -1) len else it }
            noMoreBackticksOnLine = false
            noMoreCloseAngleOnLine = false
            noMoreLinkCloseOnLine = false
            noMoreBoldCloseOnLine = false
            noMoreStrikeCloseOnLine = false
            noMoreItalicCloseOnLine = false
            continue
        }

        // 1. Inline code: `code` (always highest precedence; no nested formatting)
        if (ch == '`' && !noMoreBackticksOnLine) {
            val close = indexOfCharBefore(raw, '`', start = i + 1, endExclusive = lineEnd)
            if (close == -1) {
                noMoreBackticksOnLine = true
            } else if (close > i + 1) {
                flushText()
                tokens += InlineMarkdownToken.Code(raw.substring(i + 1, close))
                i = close + 1
                continue
            }
        }

        // 2. Angle-bracket autolink: <https://...> or <goat-thread://v1/...>
        if (allowLinks && ch == '<' && !noMoreCloseAngleOnLine) {
            val closeAngle = indexOfCharBefore(raw, '>', start = i + 1, endExclusive = lineEnd)
            if (closeAngle == -1) {
                noMoreCloseAngleOnLine = true
            } else if (closeAngle > i + 1) {
                val candidate = raw.substring(i + 1, closeAngle)
                if (candidate.none { it.isWhitespace() }) {
                    val threadId = parseThreadRefId(candidate)
                    if (threadId != null) {
                        flushText()
                        tokens += InlineMarkdownToken.ThreadRef(
                            label = threadId,
                            href = candidate,
                            threadId = threadId,
                        )
                        i = closeAngle + 1
                        continue
                    } else if (SAFE_EXTERNAL_URL_REGEX.matches(candidate)) {
                        flushText()
                        tokens += InlineMarkdownToken.Link(
                            label = candidate,
                            url = candidate,
                        )
                        i = closeAngle + 1
                        continue
                    }
                }
            }
        }

        // 3. Markdown link: [label](url) or [label](<url>)
        if (allowLinks && ch == '[' && !noMoreLinkCloseOnLine) {
            val closeBracket = indexOfCharBefore(raw, ']', start = i + 1, endExclusive = lineEnd)
            if (closeBracket == -1) {
                noMoreLinkCloseOnLine = true
            } else {
                val parsedLink = tryParseMarkdownLink(raw, openBracket = i, closeBracket = closeBracket, lineEnd = lineEnd)
                if (parsedLink != null) {
                    flushText()
                    val (label, dest, nextIndex) = parsedLink
                    val threadId = parseThreadRefId(dest)
                    when {
                        threadId != null -> tokens += InlineMarkdownToken.ThreadRef(
                            label = label,
                            href = dest,
                            threadId = threadId,
                        )
                        SAFE_EXTERNAL_URL_REGEX.matches(dest) -> {
                            val children = if (depth < MAX_INLINE_NESTING_DEPTH) {
                                parseInlineMarkdownTokens(label, depth = depth + 1, allowLinks = false)
                            } else {
                                listOf(InlineMarkdownToken.Text(label))
                            }
                            tokens += InlineMarkdownToken.Link(
                                label = label,
                                url = dest,
                                children = children,
                            )
                        }
                        else -> textBuffer.append(label)
                    }
                    i = nextIndex
                    continue
                }
            }
        }

        // 4. Bold: **text** (respects inline code spans & supports nested links/italic/strike)
        if (ch == '*' && i + 1 < lineEnd && raw[i + 1] == '*' && !noMoreBoldCloseOnLine) {
            val close = findClosingDelimiter(raw, startContent = i + 2, lineEnd = lineEnd, delimiter = "**")
            if (close == -1) {
                if (raw.indexOf("**", startIndex = i + 2).let { it == -1 || it + 2 > lineEnd }) {
                    noMoreBoldCloseOnLine = true
                }
            } else {
                flushText()
                val inner = raw.substring(i + 2, close)
                val children = if (depth < MAX_INLINE_NESTING_DEPTH) {
                    parseInlineMarkdownTokens(inner, depth = depth + 1, allowLinks = allowLinks)
                } else {
                    listOf(InlineMarkdownToken.Text(inner))
                }
                tokens += InlineMarkdownToken.Bold(text = inner, children = children)
                i = close + 2
                continue
            }
        }

        // 5. Double-tilde strikethrough: ~~text~~ (single tilde stays literal per DESIGN.md §9)
        if (ch == '~' && i + 1 < lineEnd && raw[i + 1] == '~' && !noMoreStrikeCloseOnLine) {
            val close = findClosingDelimiter(raw, startContent = i + 2, lineEnd = lineEnd, delimiter = "~~")
            if (close == -1) {
                if (raw.indexOf("~~", startIndex = i + 2).let { it == -1 || it + 2 > lineEnd }) {
                    noMoreStrikeCloseOnLine = true
                }
            } else {
                flushText()
                val inner = raw.substring(i + 2, close)
                val children = if (depth < MAX_INLINE_NESTING_DEPTH) {
                    parseInlineMarkdownTokens(inner, depth = depth + 1, allowLinks = allowLinks)
                } else {
                    listOf(InlineMarkdownToken.Text(inner))
                }
                tokens += InlineMarkdownToken.Strikethrough(text = inner, children = children)
                i = close + 2
                continue
            }
        }

        // 6. Italic: *text* (non-whitespace flanking, respects inline code spans)
        if (ch == '*' && (i + 1 >= lineEnd || raw[i + 1] != '*') && !noMoreItalicCloseOnLine) {
            val close = findClosingSingleStar(raw, startContent = i + 1, lineEnd = lineEnd)
            if (close == -1) {
                if (indexOfCharBefore(raw, '*', start = i + 1, endExclusive = lineEnd) == -1) {
                    noMoreItalicCloseOnLine = true
                }
            } else {
                flushText()
                val inner = raw.substring(i + 1, close)
                val children = if (depth < MAX_INLINE_NESTING_DEPTH) {
                    parseInlineMarkdownTokens(inner, depth = depth + 1, allowLinks = allowLinks)
                } else {
                    listOf(InlineMarkdownToken.Text(inner))
                }
                tokens += InlineMarkdownToken.Italic(text = inner, children = children)
                i = close + 1
                continue
            }
        }

        // 7. Bare URL or bare goat-thread:// / t3-thread:// reference
        val precededByWord = i > 0 && raw[i - 1].isLetterOrDigit()
        if (allowLinks && !precededByWord && (ch == 'h' || ch == 'g' || ch == 't')) {
            val match = BARE_URL_OR_THREAD_REGEX.matchAt(raw, i)
            if (match != null) {
                val boundedRaw = if (match.range.last >= lineEnd) {
                    raw.substring(i, lineEnd)
                } else {
                    match.value
                }
                val (cleanUrl, _) = trimTrailingUnbalancedUrlPunctuation(boundedRaw)
                if (cleanUrl.isNotEmpty()) {
                    val threadId = parseThreadRefId(cleanUrl)
                    if (threadId != null) {
                        flushText()
                        tokens += InlineMarkdownToken.ThreadRef(
                            label = threadId,
                            href = cleanUrl,
                            threadId = threadId,
                        )
                        i += cleanUrl.length
                        continue
                    } else if (SAFE_EXTERNAL_URL_REGEX.matches(cleanUrl)) {
                        flushText()
                        tokens += InlineMarkdownToken.Link(
                            label = cleanUrl,
                            url = cleanUrl,
                        )
                        i += cleanUrl.length
                        continue
                    }
                }
            }
        }

        textBuffer.append(ch)
        i++
    }

    flushText()
    return tokens
}

internal fun findClosingDelimiter(
    raw: String,
    startContent: Int,
    lineEnd: Int,
    delimiter: String,
): Int {
    if (startContent >= lineEnd || raw[startContent].isWhitespace()) return -1
    val d0 = delimiter[0]
    val d1 = delimiter[1]
    var i = startContent
    while (i + 1 < lineEnd) {
        val c = raw[i]
        if (c == '`') {
            val closeTick = indexOfCharBefore(raw, '`', start = i + 1, endExclusive = lineEnd)
            if (closeTick > i + 1) {
                i = closeTick + 1
                continue
            }
        }
        if (c == d0 && raw[i + 1] == d1 && i > startContent && !raw[i - 1].isWhitespace()) {
            return i
        }
        i++
    }
    return -1
}

internal fun findClosingSingleStar(raw: String, startContent: Int, lineEnd: Int): Int {
    if (startContent >= lineEnd || raw[startContent].isWhitespace()) return -1
    var i = startContent
    while (i < lineEnd) {
        val c = raw[i]
        if (c == '`') {
            val closeTick = indexOfCharBefore(raw, '`', start = i + 1, endExclusive = lineEnd)
            if (closeTick > i + 1) {
                i = closeTick + 1
                continue
            }
        }
        if (c == '*') {
            val isDouble = (i + 1 < lineEnd && raw[i + 1] == '*') ||
                (i > startContent && raw[i - 1] == '*')
            if (!isDouble && i > startContent && !raw[i - 1].isWhitespace()) {
                return i
            }
        }
        i++
    }
    return -1
}

internal fun buildInlineMarkdownPresentation(
    raw: String,
    colors: GoatColorTokens,
    onOpenThreadLink: ((String) -> Unit)? = null,
): InlineMarkdownPresentation {
    val tokens = parseInlineMarkdownTokens(raw)
    val externalLinkStyles = TextLinkStyles(
        style = SpanStyle(
            color = colors.link,
            textDecoration = TextDecoration.Underline,
        ),
    )
    // INLINE-THREAD-REF-01: unified neutral monochrome pill (never chromatic blue/underline).
    val threadRefLinkStyles = TextLinkStyles(
        style = SpanStyle(
            color = colors.foreground,
            background = colors.groupedCard,
            fontWeight = FontWeight.Medium,
            textDecoration = TextDecoration.None,
        ),
    )
    val chips = mutableListOf<ThreadRefChipSpec>()

    val annotated = buildAnnotatedString {
        appendInlineTokens(
            tokens = tokens,
            colors = colors,
            externalLinkStyles = externalLinkStyles,
            threadRefLinkStyles = threadRefLinkStyles,
            onOpenThreadLink = onOpenThreadLink,
            chips = chips,
        )
    }
    return InlineMarkdownPresentation(annotated = annotated, threadChips = chips)
}

internal fun AnnotatedString.Builder.appendInlineTokens(
    tokens: List<InlineMarkdownToken>,
    colors: GoatColorTokens,
    externalLinkStyles: TextLinkStyles,
    threadRefLinkStyles: TextLinkStyles,
    onOpenThreadLink: ((String) -> Unit)?,
    chips: MutableList<ThreadRefChipSpec>,
) {
    tokens.forEach { token ->
        when (token) {
            is InlineMarkdownToken.Text -> append(token.text)
            is InlineMarkdownToken.Code -> {
                pushStyle(
                    SpanStyle(
                        fontFamily = FontFamily.Monospace,
                        background = colors.groupedCard,
                        color = colors.foreground,
                    ),
                )
                append(token.code)
                pop()
            }
            is InlineMarkdownToken.Bold -> {
                pushStyle(SpanStyle(fontWeight = FontWeight.SemiBold))
                appendInlineTokens(
                    tokens = token.children,
                    colors = colors,
                    externalLinkStyles = externalLinkStyles,
                    threadRefLinkStyles = threadRefLinkStyles,
                    onOpenThreadLink = onOpenThreadLink,
                    chips = chips,
                )
                pop()
            }
            is InlineMarkdownToken.Italic -> {
                pushStyle(SpanStyle(fontStyle = FontStyle.Italic))
                appendInlineTokens(
                    tokens = token.children,
                    colors = colors,
                    externalLinkStyles = externalLinkStyles,
                    threadRefLinkStyles = threadRefLinkStyles,
                    onOpenThreadLink = onOpenThreadLink,
                    chips = chips,
                )
                pop()
            }
            is InlineMarkdownToken.Strikethrough -> {
                pushStyle(
                    SpanStyle(
                        textDecoration = TextDecoration.LineThrough,
                        color = colors.foregroundMuted,
                    ),
                )
                appendInlineTokens(
                    tokens = token.children,
                    colors = colors,
                    externalLinkStyles = externalLinkStyles,
                    threadRefLinkStyles = threadRefLinkStyles,
                    onOpenThreadLink = onOpenThreadLink,
                    chips = chips,
                )
                pop()
            }
            is InlineMarkdownToken.Link -> {
                withLink(
                    LinkAnnotation.Url(
                        url = token.url,
                        styles = externalLinkStyles,
                    ),
                ) {
                    appendInlineTokens(
                        tokens = token.children,
                        colors = colors,
                        externalLinkStyles = externalLinkStyles,
                        threadRefLinkStyles = threadRefLinkStyles,
                        onOpenThreadLink = onOpenThreadLink,
                        chips = chips,
                    )
                }
            }
            is InlineMarkdownToken.ThreadRef -> {
                val chipId = "$THREAD_REF_CHIP_KEY_PREFIX${chips.size}"
                chips += ThreadRefChipSpec(
                    id = chipId,
                    label = token.label,
                    href = token.href,
                    threadId = token.threadId,
                )
                // Always attach a LinkInteractionListener so tapping a custom `goat-thread://`
                // URI never delegates to Android's unregistered LocalUriHandler.
                val safeListener = LinkInteractionListener {
                    onOpenThreadLink?.invoke(token.threadId)
                }
                withLink(
                    LinkAnnotation.Url(
                        url = token.href,
                        styles = threadRefLinkStyles,
                        linkInteractionListener = safeListener,
                    ),
                ) {
                    appendInlineContent(chipId, token.label)
                }
            }
        }
    }
}

internal fun buildInlineMarkdownAnnotatedString(
    raw: String,
    colors: GoatColorTokens,
    onOpenThreadLink: ((String) -> Unit)? = null,
): AnnotatedString = buildInlineMarkdownPresentation(
    raw = raw,
    colors = colors,
    onOpenThreadLink = onOpenThreadLink,
).annotated
