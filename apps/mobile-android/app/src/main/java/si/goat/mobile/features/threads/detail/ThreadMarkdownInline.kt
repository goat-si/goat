package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.LinkInteractionListener
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatMarkTheme
import si.goat.mobile.features.richcontent.markdown.parseArtifactLinkHref
import si.goat.mobile.features.richcontent.marks.InlineMark
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.richcontent.marks.withInlineMarks
import si.goat.mobile.features.threads.composer.ComposerInlineTokenPalette
import si.goat.mobile.features.threads.composer.ComposerInlineTokenType
import si.goat.mobile.features.threads.composer.ComposerInlineTokens
import si.goat.mobile.features.threads.composer.ComposerMentionLinks
import si.goat.mobile.features.threads.composer.appendComposerInlineHighlightedText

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

    data class FileMention(val label: String, val path: String) : InlineMarkdownToken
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

    fun parseChildren(inner: String, allowNestedLinks: Boolean = allowLinks): List<InlineMarkdownToken> =
        if (depth < MAX_INLINE_NESTING_DEPTH) {
            parseInlineMarkdownTokens(inner, depth = depth + 1, allowLinks = allowNestedLinks)
        } else {
            listOf(InlineMarkdownToken.Text(inner))
        }

    var i = 0
    val len = raw.length
    var lineEnd = raw.indexOf('\n').let { if (it == -1) len else it }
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

        // 1. Inline code: `code` (highest precedence; no nested formatting)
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
                        tokens += InlineMarkdownToken.ThreadRef(label = threadId, href = candidate, threadId = threadId)
                        i = closeAngle + 1
                        continue
                    } else if (SAFE_EXTERNAL_URL_REGEX.matches(candidate)) {
                        flushText()
                        tokens += InlineMarkdownToken.Link(label = candidate, url = candidate)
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
                    val fileMentionPath = if (threadId == null && !SAFE_EXTERNAL_URL_REGEX.matches(dest)) {
                        ComposerInlineTokens.resolveCanonicalFileLinkPath(label, dest)
                    } else {
                        null
                    }
                    when {
                        threadId != null -> tokens += InlineMarkdownToken.ThreadRef(label, dest, threadId)
                        SAFE_EXTERNAL_URL_REGEX.matches(dest) ->
                            tokens += InlineMarkdownToken.Link(label, dest, parseChildren(label, allowNestedLinks = false))
                        parseArtifactLinkHref(dest) != null -> tokens += InlineMarkdownToken.Link(label, dest, parseChildren(label, allowNestedLinks = false))
                        fileMentionPath != null -> tokens += InlineMarkdownToken.FileMention(label, fileMentionPath)
                        // The address of a mention means nothing to a reader, so only its name shows.
                        ComposerMentionLinks.isMentionTarget(dest) ->
                            tokens += InlineMarkdownToken.FileMention(ComposerMentionLinks.labelFor(label, dest), dest)
                        else -> textBuffer.append(label)
                    }
                    i = nextIndex
                    continue
                }
            }
        }

        // 4. Bold (**text**) & 5. Double-tilde strikethrough (~~text~~)
        if (ch == '*' && i + 1 < lineEnd && raw[i + 1] == '*' && !noMoreBoldCloseOnLine) {
            val close = findClosingDelimiter(raw, startContent = i + 2, lineEnd = lineEnd, delimiter = "**")
            if (close == -1) {
                if (raw.indexOf("**", startIndex = i + 2).let { it == -1 || it + 2 > lineEnd }) noMoreBoldCloseOnLine = true
            } else {
                flushText()
                val inner = raw.substring(i + 2, close)
                tokens += InlineMarkdownToken.Bold(inner, parseChildren(inner))
                i = close + 2
                continue
            }
        }

        if (ch == '~' && i + 1 < lineEnd && raw[i + 1] == '~' && !noMoreStrikeCloseOnLine) {
            val close = findClosingDelimiter(raw, startContent = i + 2, lineEnd = lineEnd, delimiter = "~~")
            if (close == -1) {
                if (raw.indexOf("~~", startIndex = i + 2).let { it == -1 || it + 2 > lineEnd }) noMoreStrikeCloseOnLine = true
            } else {
                flushText()
                val inner = raw.substring(i + 2, close)
                tokens += InlineMarkdownToken.Strikethrough(inner, parseChildren(inner))
                i = close + 2
                continue
            }
        }

        // 6. Italic: *text* (non-whitespace flanking, respects inline code spans)
        if (ch == '*' && (i + 1 >= lineEnd || raw[i + 1] != '*') && !noMoreItalicCloseOnLine) {
            val close = findClosingSingleStar(raw, startContent = i + 1, lineEnd = lineEnd)
            if (close == -1) {
                if (indexOfCharBefore(raw, '*', start = i + 1, endExclusive = lineEnd) == -1) noMoreItalicCloseOnLine = true
            } else {
                flushText()
                val inner = raw.substring(i + 1, close)
                tokens += InlineMarkdownToken.Italic(inner, parseChildren(inner))
                i = close + 1
                continue
            }
        }

        // 7. Bare URL or bare goat-thread:// / t3-thread:// reference
        val precededByWord = i > 0 && raw[i - 1].isLetterOrDigit()
        if (allowLinks && !precededByWord && (ch == 'h' || ch == 'g' || ch == 't' || ch == 'c')) {
            val match = BARE_URL_OR_THREAD_REGEX.matchAt(raw, i)
            if (match != null) {
                val boundedRaw = if (match.range.last >= lineEnd) raw.substring(i, lineEnd) else match.value
                val (cleanUrl, _) = trimTrailingUnbalancedUrlPunctuation(boundedRaw)
                if (cleanUrl.isNotEmpty()) {
                    val threadId = parseThreadRefId(cleanUrl)
                    if (threadId != null) {
                        flushText()
                        tokens += InlineMarkdownToken.ThreadRef(label = threadId, href = cleanUrl, threadId = threadId)
                        i += cleanUrl.length
                        continue
                    } else if (SAFE_EXTERNAL_URL_REGEX.matches(cleanUrl)) {
                        flushText()
                        tokens += InlineMarkdownToken.Link(label = cleanUrl, url = cleanUrl)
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

internal fun findClosingDelimiter(raw: String, startContent: Int, lineEnd: Int, delimiter: String): Int {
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
        if (c == d0 && raw[i + 1] == d1 && i > startContent && !raw[i - 1].isWhitespace()) return i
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
            val isDouble = (i + 1 < lineEnd && raw[i + 1] == '*') || (i > startContent && raw[i - 1] == '*')
            if (!isDouble && i > startContent && !raw[i - 1].isWhitespace()) return i
        }
        i++
    }
    return -1
}

internal fun buildInlineMarkdownPresentation(
    raw: String,
    colors: GoatColorTokens,
    onOpenThreadLink: ((String) -> Unit)? = null,
    highlightComposerTokens: Boolean = false,
    allowLeadingSlashCommand: Boolean = false,
    /** Where a web address opens. Without it the system browser does. */
    onOpenUrl: ((String) -> Unit)? = null,
    markLook: (InlineMark) -> GoatMarkTheme.Look? = { null },
): InlineMarkdownPresentation {
    val tokens = parseInlineMarkdownTokens(InlineMarkScanner.guardingEscapes(raw))
    val externalLinkStyles = TextLinkStyles(
        style = SpanStyle(color = colors.link, textDecoration = TextDecoration.Underline),
    )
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
            highlightComposerTokens = highlightComposerTokens,
            allowLeadingSlashCommand = allowLeadingSlashCommand,
            onOpenUrl = onOpenUrl,
        )
    }
    return InlineMarkdownPresentation(annotated = annotated.withInlineMarks(markLook, drawsShapes = false), threadChips = chips)
}

internal fun AnnotatedString.Builder.appendInlineTokens(
    tokens: List<InlineMarkdownToken>,
    colors: GoatColorTokens,
    externalLinkStyles: TextLinkStyles,
    threadRefLinkStyles: TextLinkStyles,
    onOpenThreadLink: ((String) -> Unit)?,
    chips: MutableList<ThreadRefChipSpec>,
    highlightComposerTokens: Boolean = false,
    allowLeadingSlashCommand: Boolean = false,
    onOpenUrl: ((String) -> Unit)? = null,
) {
    fun appendChildren(
        children: List<InlineMarkdownToken>,
        highlight: Boolean = highlightComposerTokens,
        allowSlash: Boolean = false,
    ) = appendInlineTokens(
        tokens = children,
        colors = colors,
        externalLinkStyles = externalLinkStyles,
        threadRefLinkStyles = threadRefLinkStyles,
        onOpenThreadLink = onOpenThreadLink,
        chips = chips,
        highlightComposerTokens = highlight,
        allowLeadingSlashCommand = allowSlash,
        onOpenUrl = onOpenUrl,
    )

    fun appendStyled(style: SpanStyle, children: List<InlineMarkdownToken>) {
        pushStyle(style)
        appendChildren(children, highlight = highlightComposerTokens, allowSlash = false)
        pop()
    }

    var precededByBoundary = true
    tokens.forEachIndexed { index, token ->
        when (token) {
            is InlineMarkdownToken.Text -> {
                if (highlightComposerTokens) {
                    appendComposerInlineHighlightedText(
                        text = token.text,
                        colors = colors,
                        includeSlashCommands = allowLeadingSlashCommand && index == 0,
                        precededByBoundary = precededByBoundary,
                    )
                } else {
                    append(token.text)
                }
                if (token.text.isNotEmpty()) {
                    precededByBoundary = token.text.last().isWhitespace()
                }
            }
            is InlineMarkdownToken.Code -> {
                pushStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = colors.groupedCard, color = colors.foreground))
                append(token.code)
                pop()
                precededByBoundary = false
            }
            is InlineMarkdownToken.Bold -> {
                appendStyled(SpanStyle(fontWeight = FontWeight.SemiBold), token.children)
                precededByBoundary = false
            }
            is InlineMarkdownToken.Italic -> {
                appendStyled(SpanStyle(fontStyle = FontStyle.Italic), token.children)
                precededByBoundary = false
            }
            is InlineMarkdownToken.Strikethrough -> {
                appendStyled(
                    SpanStyle(textDecoration = TextDecoration.LineThrough, color = colors.foregroundMuted),
                    token.children,
                )
                precededByBoundary = false
            }
            is InlineMarkdownToken.Link -> {
                val listener = onOpenUrl?.let { open -> LinkInteractionListener { open(token.url) } }
                withLink(LinkAnnotation.Url(url = token.url, styles = externalLinkStyles, linkInteractionListener = listener)) {
                    // Never override link styling with composer token colors inside link labels.
                    appendChildren(token.children, highlight = false, allowSlash = false)
                }
                precededByBoundary = false
            }
            is InlineMarkdownToken.FileMention -> {
                val open = mentionOpener(token, onOpenThreadLink, onOpenUrl)
                if (open != null) {
                    withLink(LinkAnnotation.Clickable(token.label, if (highlightComposerTokens) mentionLinkStyles(colors) else externalLinkStyles) { open() }) { append(token.label) }
                } else if (highlightComposerTokens) {
                    pushStyle(ComposerInlineTokenPalette.spanStyleFor(ComposerInlineTokenType.MENTION, colors))
                    append(token.label)
                    pop()
                } else {
                    append(token.label)
                }
                precededByBoundary = false
            }
            is InlineMarkdownToken.ThreadRef -> {
                val chipId = "$THREAD_REF_CHIP_KEY_PREFIX${chips.size}"
                chips += ThreadRefChipSpec(chipId, token.label, token.href, token.threadId)
                val safeListener = LinkInteractionListener { onOpenThreadLink?.invoke(token.threadId) }
                withLink(LinkAnnotation.Url(url = token.href, styles = threadRefLinkStyles, linkInteractionListener = safeListener)) {
                    appendInlineContent(chipId, token.label)
                }
                precededByBoundary = false
            }
        }
    }
}

internal fun buildInlineMarkdownAnnotatedString(
    raw: String,
    colors: GoatColorTokens,
    onOpenThreadLink: ((String) -> Unit)? = null,
    highlightComposerTokens: Boolean = false,
    allowLeadingSlashCommand: Boolean = false,
): AnnotatedString = buildInlineMarkdownPresentation(
    raw = raw,
    colors = colors,
    onOpenThreadLink = onOpenThreadLink,
    highlightComposerTokens = highlightComposerTokens,
    allowLeadingSlashCommand = allowLeadingSlashCommand,
).annotated

private fun mentionLinkStyles(colors: GoatColorTokens) = TextLinkStyles(style = ComposerInlineTokenPalette.spanStyleFor(ComposerInlineTokenType.MENTION, colors))

/** What a tap on a mention opens: the thread or the file it names. A capability or an app has nothing to open. */
internal fun mentionOpener(token: InlineMarkdownToken.FileMention, onOpenThreadLink: ((String) -> Unit)?, onOpenUrl: ((String) -> Unit)?): (() -> Unit)? {
    val threadId = ComposerMentionLinks.threadIdOf(token.path)
    return when {
        threadId != null -> onOpenThreadLink?.let { open -> { open(threadId) } }
        ComposerMentionLinks.isMentionTarget(token.path) -> null
        else -> onOpenUrl?.let { open -> { open(token.path) } }
    }
}
